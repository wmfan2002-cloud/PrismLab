//! Managed isolated headless Chromium/Edge child process lifecycle.
//!
//! Launches with an isolated `--user-data-dir`, deletes any stale
//! `DevToolsActivePort` before spawn, polls up to 15s verifying mtime freshness,
//! uses the policy-enforcing local proxy, and explicitly kills
//! and reaps the child in `shutdown()` and `Drop`.

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

use tokio::time::sleep;

use super::discovery::BrowserExecutable;

const ACTIVE_PORT_FILENAME: &str = "DevToolsActivePort";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Small filesystem timestamp quantization slack (NTFS coarse tick is ~15.6ms).
const MTIME_CLOCK_SLACK: Duration = Duration::from_millis(50);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug)]
pub(crate) enum ProcessError {
    ProfileDirectory(io::Error),
    StalePortCleanup(io::Error),
    SpawnFailed { path: PathBuf, source: io::Error },
    ExitedEarly { status: String },
    StartupTimeout,
}

impl fmt::Display for ProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProfileDirectory(err) => {
                write!(
                    f,
                    "failed to prepare isolated browser profile directory: {err}"
                )
            }
            Self::StalePortCleanup(err) => {
                write!(f, "failed to remove stale DevToolsActivePort file: {err}")
            }
            Self::SpawnFailed { path, source } => {
                write!(
                    f,
                    "failed to launch browser executable '{}': {source}",
                    path.display()
                )
            }
            Self::ExitedEarly { status } => {
                write!(
                    f,
                    "browser exited before DevToolsActivePort became ready ({status})"
                )
            }
            Self::StartupTimeout => {
                f.write_str("timed out waiting 15s for browser DevToolsActivePort file")
            }
        }
    }
}

impl std::error::Error for ProcessError {}

pub(crate) struct ManagedBrowser {
    child: Option<Child>,
    pid: u32,
    port: u16,
    ws_path: String,
    executable: BrowserExecutable,
    active_port_path: PathBuf,
}

impl fmt::Debug for ManagedBrowser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManagedBrowser")
            .field("pid", &self.pid)
            .field("port", &self.port)
            .field("executable", &self.executable.id)
            .finish_non_exhaustive()
    }
}

impl ManagedBrowser {
    /// Launches an isolated Chromium-family browser process and waits up to 15s
    /// for a freshly written `DevToolsActivePort` file.
    pub(crate) async fn launch(
        executable: BrowserExecutable,
        profile_dir: &Path,
        proxy_port: u16,
    ) -> Result<Self, ProcessError> {
        prepare_profile(profile_dir).map_err(ProcessError::ProfileDirectory)?;
        let active_port_path = profile_dir.join(ACTIVE_PORT_FILENAME);

        match fs::remove_file(&active_port_path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(ProcessError::StalePortCleanup(err)),
        }

        let launched_at = SystemTime::now();
        let mut cmd = build_command(&executable.path, profile_dir, proxy_port);
        let mut child = cmd.spawn().map_err(|source| ProcessError::SpawnFailed {
            path: executable.path.clone(),
            source,
        })?;
        let pid = child.id();

        let deadline = Instant::now() + STARTUP_TIMEOUT;
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                let _ = fs::remove_file(&active_port_path);
                return Err(ProcessError::ExitedEarly {
                    status: status.to_string(),
                });
            }

            if let Some((port, ws_path)) = try_read_active_port(&active_port_path, launched_at) {
                return Ok(Self {
                    child: Some(child),
                    pid,
                    port,
                    ws_path,
                    executable,
                    active_port_path,
                });
            }

            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&active_port_path);
                return Err(ProcessError::StartupTimeout);
            }

            sleep(POLL_INTERVAL).await;
        }
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn ws_path(&self) -> &str {
        &self.ws_path
    }

    pub(crate) fn executable(&self) -> &BrowserExecutable {
        &self.executable
    }

    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) fn is_alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Waits briefly for the browser to exit cleanly (e.g. after CDP
    /// `Browser.close`), then terminates and reaps it if still alive.
    pub(crate) async fn shutdown_graceful(&mut self, grace: Duration) {
        if let Some(mut child) = self.child.take() {
            let deadline = Instant::now() + grace;
            while Instant::now() < deadline {
                if !matches!(child.try_wait(), Ok(None)) {
                    let _ = fs::remove_file(&self.active_port_path);
                    return;
                }
                sleep(Duration::from_millis(25)).await;
            }
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        let _ = fs::remove_file(&self.active_port_path);
    }

    /// Explicitly terminates and reaps the Chromium child process.
    pub(crate) fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        let _ = fs::remove_file(&self.active_port_path);
    }
}

impl Drop for ManagedBrowser {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn build_command(executable_path: &Path, profile_dir: &Path, proxy_port: u16) -> Command {
    let mut cmd = Command::new(executable_path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    cmd.arg("--headless=new")
        .arg("--remote-debugging-port=0")
        .arg("--remote-debugging-address=127.0.0.1")
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-background-timer-throttling")
        .arg("--disable-backgrounding-occluded-windows")
        .arg("--disable-renderer-backgrounding")
        .arg("--disable-features=CalculateNativeWinOcclusion,Translate")
        .arg("--window-size=1280,800")
        .arg("--disable-sync")
        .arg("--disable-extensions")
        .arg("--disable-default-apps")
        .arg("--mute-audio")
        .arg("--password-store=basic")
        .arg("--use-mock-keychain")
        .arg(format!("--proxy-server=http://127.0.0.1:{proxy_port}"))
        .arg("--proxy-bypass-list=<-loopback>")
        .arg("--disable-quic")
        .arg("--force-webrtc-ip-handling-policy=disable_non_proxied_udp");

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd
}

fn ordinary(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x0400 != 0 {
            return false;
        }
    }
    true
}

fn prepare_profile(profile: &Path) -> io::Result<()> {
    if !profile.is_absolute() {
        return Err(io::Error::other("browser profile must be absolute"));
    }
    let mut chain = profile.ancestors().collect::<Vec<_>>();
    chain.reverse();
    for path in chain {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() && ordinary(&metadata) => {}
            Ok(_) => {
                return Err(io::Error::other(
                    "browser profile has a link or reparse point",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(path)?;
                let metadata = fs::symlink_metadata(path)?;
                if !metadata.is_dir() || !ordinary(&metadata) {
                    return Err(io::Error::other("unsafe browser profile"));
                }
            }
            Err(error) => return Err(error),
        }
    }
    prismlab_host::agent_config::SystemAclBackend
        .secure_private_directory_only(profile)
        .map_err(|_| io::Error::other("cannot secure browser profile"))
}

fn try_read_active_port(path: &Path, launched_at: SystemTime) -> Option<(u16, String)> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file()
        || !ordinary(&metadata)
        || metadata.len() > 4096
        || !crate::server::single_link(path)
    {
        return None;
    }
    let modified = metadata.modified().ok()?;
    let adjusted = modified.checked_add(MTIME_CLOCK_SLACK).unwrap_or(modified);
    if adjusted < launched_at {
        return None;
    }

    let content = fs::read_to_string(path).ok()?;
    let mut lines = content.lines();
    let port_line = lines.next()?.trim();
    let ws_line = lines.next()?.trim();
    if port_line.is_empty() || ws_line.is_empty() || !ws_line.starts_with('/') {
        return None;
    }
    let port: u16 = port_line.parse().ok()?;
    if port == 0 {
        return None;
    }
    Some((port, ws_line.to_owned()))
}

#[cfg(test)]
mod security_tests {
    use super::*;
    #[test]
    fn browser_keeps_sandbox_and_cdp_has_no_origin_exception() {
        let command = build_command(Path::new("browser"), Path::new("profile"), 8123);
        let arguments = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            arguments
                .iter()
                .any(|arg| arg == "--remote-debugging-address=127.0.0.1")
        );
        assert!(
            arguments
                .iter()
                .any(|arg| arg == "--proxy-bypass-list=<-loopback>")
        );
        assert!(
            arguments
                .iter()
                .any(|arg| arg == "--proxy-server=http://127.0.0.1:8123")
        );
        assert!(
            !arguments
                .iter()
                .any(|arg| arg.starts_with("--remote-allow-origins")
                    || arg == "--disable-gpu-sandbox"
                    || arg == "--no-sandbox")
        );
    }
}
