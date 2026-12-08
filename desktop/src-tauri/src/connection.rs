use std::{
    fmt, fs,
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use url::Url;

use crate::{
    Result,
    config::{Options, valid_id},
};

const MAX_RECORD: u64 = 65_536;

fn percent_encode_query(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            encoded.push('%');
            encoded.push(char::from(HEX[(byte >> 4) as usize]));
            encoded.push(char::from(HEX[(byte & 0x0f) as usize]));
        }
    }
    encoded
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallationMatch {
    Current,
    Different,
    Unverified,
}

#[derive(Debug, Default, Deserialize)]
struct BuildCapabilities {
    #[serde(default)]
    desktop_cors: bool,
}

#[derive(Deserialize)]
struct BuildIdentity {
    service_id: String,
    schema_version: u32,
    backend_version: String,
    #[serde(default)]
    capabilities: BuildCapabilities,
}

#[derive(Clone)]
pub struct Connection {
    url: Url,
    token: String,
    pub service_id: String,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("service_id", &self.service_id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Deserialize)]
struct Ready {
    url: String,
    service_id: String,
    project_id: String,
    workspace: PathBuf,
}

#[derive(Debug, Deserialize)]
struct Anchor {
    schema_version: u32,
    service_id: String,
    project_id: String,
    workspace: PathBuf,
    ready_file: PathBuf,
}

#[derive(Debug, Deserialize)]
pub struct Status {
    pub service_id: String,
    pub project_id: String,
    pub workspace: PathBuf,
    pub version: String,
    pub phase: String,
    pub projects: Vec<Value>,
    pub shutdown: Option<Value>,
}

pub fn same_path(left: &Path, right: &Path) -> bool {
    fn normalized(path: &Path) -> Option<String> {
        if !path.is_absolute()
            || path
                .components()
                .any(|v| matches!(v, Component::ParentDir | Component::CurDir))
        {
            return None;
        }
        let text = path.to_str()?;
        #[cfg(windows)]
        let text = if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            text.strip_prefix(r"\\?\").unwrap_or(text).to_owned()
        }
        .replace('/', "\\")
        .to_lowercase();
        #[cfg(windows)]
        let trimmed = text.trim_end_matches(['/', '\\']).to_owned();
        #[cfg(not(windows))]
        let trimmed = text.trim_end_matches('/').to_owned();
        Some(trimmed)
    }
    matches!((normalized(left), normalized(right)), (Some(left), Some(right)) if left == right)
}

pub(crate) fn is_symlink_or_reparse(metadata: &fs::Metadata) -> bool {
    if metadata.is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(crate) fn open_regular_file_nofollow(path: &Path) -> std::io::Result<fs::File> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || is_symlink_or_reparse(&metadata) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "not a supported regular file",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(all(
        unix,
        any(
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        )
    ))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
        const NOFOLLOW_NONBLOCK_FLAGS: i32 = 0x0000_8000 | 0x0000_0800;
        #[cfg(all(
            target_os = "linux",
            not(any(target_arch = "aarch64", target_arch = "arm"))
        ))]
        const NOFOLLOW_NONBLOCK_FLAGS: i32 = 0x0002_0000 | 0x0000_0800;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        const NOFOLLOW_NONBLOCK_FLAGS: i32 = 0x0000_0100 | 0x0000_0004;
        options.custom_flags(NOFOLLOW_NONBLOCK_FLAGS);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || is_symlink_or_reparse(&opened) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "not a supported regular file",
        ));
    }
    Ok(file)
}

fn read_record<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let file = match open_regular_file_nofollow(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
            return Err("本地服务记录不是受支持的常规文件。".into());
        }
        Err(_) => return Err("无法读取本地服务记录。".into()),
    };
    let metadata = file
        .metadata()
        .map_err(|_| "无法读取本地服务记录。".to_owned())?;
    if metadata.len() > MAX_RECORD {
        return Err("本地服务记录不是受支持的常规文件。".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_RECORD + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取本地服务记录。")?;
    if bytes.len() as u64 > MAX_RECORD {
        return Err("本地服务记录过大。".into());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| "本地服务记录不完整或格式无效。".into())
}

impl Connection {
    pub fn read(path: &Path, options: &Options, service: Option<&str>) -> Result<Option<Self>> {
        let private_parent = path.parent().and_then(|v| fs::canonicalize(v).ok());
        if !path.is_absolute()
            || path
                .components()
                .any(|v| matches!(v, Component::ParentDir | Component::CurDir))
            || !private_parent
                .is_some_and(|v| v.ancestors().any(|p| same_path(p, &options.private_state)))
        {
            return Err("连接文件不在本工作区的私有目录中。".into());
        }
        let Some(record): Option<Ready> = read_record(path)? else {
            return Ok(None);
        };
        if !valid_id(&record.service_id, 128)
            || record.project_id != options.project
            || !same_path(&record.workspace, &options.workspace)
            || service.is_some_and(|v| v != record.service_id)
        {
            return Err("连接文件与本次服务、Project 或工作区不匹配。".into());
        }
        let url = Url::parse(&record.url).map_err(|_| "服务返回了无效的本地地址。")?;
        let token = url
            .fragment()
            .and_then(|v| v.strip_prefix("token="))
            .filter(|v| {
                v.len() == 64
                    && v.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .ok_or("服务返回了无效的访问凭据。")?
            .to_owned();
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port_or_known_default() == Some(0)
            || url.path() != "/"
            || url.query().is_some()
        {
            return Err("服务地址必须是本机 IPv4 回环地址。".into());
        }
        Ok(Some(Self {
            url,
            token,
            service_id: record.service_id,
        }))
    }

    pub fn launch_url(&self) -> Url {
        self.url.clone()
    }

    pub fn origin(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn supports_desktop_cors(&self, timeout: Duration) -> bool {
        let Ok(mut response) = Self::client(timeout)
            .get(format!("{}/api/v1/service/build", self.origin()))
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
        else {
            return false;
        };
        if response.status() != 200 {
            return false;
        }
        let Ok(build) = response
            .body_mut()
            .with_config()
            .limit(MAX_RECORD)
            .read_json::<BuildIdentity>()
        else {
            return false;
        };
        build.service_id == self.service_id
            && build.schema_version == 1
            && build.capabilities.desktop_cors
    }

    fn client(timeout: Duration) -> ureq::Agent {
        ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(timeout))
            .build()
            .into()
    }

    pub fn status(&self, options: &Options, timeout: Duration) -> Result<Option<Status>> {
        let response = Self::client(timeout)
            .get(format!("{}/api/v1/service", self.origin()))
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
        let Ok(mut response) = response else {
            return Ok(None);
        };
        let status: Status = response
            .body_mut()
            .with_config()
            .limit(MAX_RECORD)
            .read_json()
            .map_err(|_| "本地服务返回了无效的身份信息。")?;
        if status.service_id != self.service_id
            || status.project_id != options.project
            || !same_path(&status.workspace, &options.workspace)
        {
            return Err("本地端点属于其他服务或工作区，已拒绝连接。".into());
        }
        if ![
            "running",
            "stopping",
            "ready_to_exit",
            "needs_attention",
            "exiting",
        ]
        .contains(&status.phase.as_str())
        {
            return Err("本地服务返回了未知生命周期状态。".into());
        }
        Ok(Some(status))
    }

    /// Lightweight attached-mode heartbeat using the lock-free `/api/v1/service/build`
    /// endpoint. Falls back to `/api/v1/service` only when the endpoint is unsupported
    /// (404/405/501) on legacy backends.
    pub fn is_alive(&self, options: &Options, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        let response = Self::client(timeout)
            .get(format!("{}/api/v1/service/build", self.origin()))
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
        let mut response = match response {
            Ok(response) => response,
            Err(ureq::Error::StatusCode(404 | 405 | 501)) => {
                let Some(remaining) = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|value| !value.is_zero())
                else {
                    return Ok(false);
                };
                return Ok(self.status(options, remaining)?.is_some());
            }
            Err(_) => return Ok(false),
        };
        if response.status() != 200 {
            return Ok(false);
        }
        let build: BuildIdentity = response
            .body_mut()
            .with_config()
            .limit(MAX_RECORD)
            .read_json()
            .map_err(|_| "本地服务返回了无效的身份信息。")?;
        if build.service_id != self.service_id {
            return Err("本地端点属于其他服务或工作区，已拒绝连接。".into());
        }
        Ok(true)
    }

    /// Compare both the immutable backend package version and the actual served
    /// entry page. A matching HTML file alone does not prove a running backend was upgraded.
    /// Legacy, unavailable and oversized responses remain unverified, never silently current.
    pub fn installation_match(&self, index: &Path, timeout: Duration) -> Result<InstallationMatch> {
        let deadline = Instant::now() + timeout;
        let local = (|| {
            let file = open_regular_file_nofollow(index).ok()?;
            let metadata = file.metadata().ok()?;
            if metadata.len() == 0 || metadata.len() > MAX_RECORD {
                return None;
            }
            let mut bytes = Vec::new();
            file.take(MAX_RECORD + 1).read_to_end(&mut bytes).ok()?;
            (bytes.len() as u64 <= MAX_RECORD && std::str::from_utf8(&bytes).is_ok())
                .then_some(bytes)
        })();
        let Some(local) = local else {
            return Ok(InstallationMatch::Unverified);
        };
        let remaining = || {
            deadline
                .checked_duration_since(Instant::now())
                .filter(|value| !value.is_zero())
        };
        let Some(timeout) = remaining() else {
            return Ok(InstallationMatch::Unverified);
        };
        let identity = Self::client(timeout)
            .get(format!("{}/api/v1/service/build", self.origin()))
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
        let Ok(mut response) = identity else {
            return Ok(InstallationMatch::Unverified);
        };
        let Ok(build) = response
            .body_mut()
            .with_config()
            .limit(MAX_RECORD)
            .read_json::<BuildIdentity>()
        else {
            return Ok(InstallationMatch::Unverified);
        };
        if build.service_id != self.service_id {
            return Err("后台身份在版本核对期间发生变化，未继续连接。".into());
        }
        if build.schema_version != 1 {
            return Ok(InstallationMatch::Unverified);
        }
        if build.backend_version != env!("CARGO_PKG_VERSION") {
            return Ok(InstallationMatch::Different);
        }
        let Some(timeout) = remaining() else {
            return Ok(InstallationMatch::Unverified);
        };
        let page = Self::client(timeout)
            .get(format!("{}/", self.origin()))
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
        let Ok(mut response) = page else {
            return Ok(InstallationMatch::Unverified);
        };
        if !response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/html"))
            })
        {
            return Ok(InstallationMatch::Unverified);
        }
        let Ok(remote) = response
            .body_mut()
            .with_config()
            .limit(MAX_RECORD)
            .read_to_vec()
        else {
            return Ok(InstallationMatch::Unverified);
        };
        if remote.is_empty() || std::str::from_utf8(&remote).is_err() {
            return Ok(InstallationMatch::Unverified);
        }
        Ok(if remote == local {
            InstallationMatch::Current
        } else {
            InstallationMatch::Different
        })
    }

    pub fn post(&self, path: &str, body: Value, timeout: Duration) -> Result<()> {
        Self::client(timeout)
            .post(format!("{}{}", self.origin(), path))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_json(body)
            .map(|_| ())
            .map_err(|_| "服务尚未确认退出请求。".into())
    }

    pub fn upload_attachment(
        &self,
        project_id: &str,
        name: &str,
        bytes: &[u8],
        timeout: Duration,
    ) -> Result<String> {
        const MAX_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;
        if !valid_id(project_id, 128) {
            return Err("无效的 Project 标识。".into());
        }
        if bytes.is_empty() {
            return Err("不支持上传空文件。".into());
        }
        if bytes.len() > MAX_ATTACHMENT_BYTES {
            return Err("文件超过 25 MiB 大小限制。".into());
        }
        let encoded_name = percent_encode_query(name);
        let endpoint = format!(
            "{}/api/v1/projects/{project_id}/attachments?name={encoded_name}",
            self.origin()
        );
        let mut response = Self::client(timeout)
            .post(&endpoint)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", "application/octet-stream")
            .send(bytes)
            .map_err(|_| "附件上传失败，请确认本地服务连接正常。".to_owned())?;
        #[derive(Deserialize)]
        struct UploadReply {
            path: String,
        }
        let reply: UploadReply = response
            .body_mut()
            .with_config()
            .limit(MAX_RECORD)
            .read_json()
            .map_err(|_| "附件上传返回了无效的响应。".to_owned())?;
        if reply.path.is_empty() {
            return Err("附件上传未返回有效路径。".into());
        }
        Ok(reply.path)
    }

    pub fn begin_shutdown(&self, status: &Status, command: &str, timeout: Duration) -> Result<()> {
        let mut projects: Vec<&str> = status
            .projects
            .iter()
            .map(|p| {
                p["project_id"]
                    .as_str()
                    .ok_or_else(|| "服务缺少项目范围，未发送退出请求。".to_owned())
            })
            .collect::<Result<_>>()?;
        projects.sort();
        projects.dedup();
        self.post(
            "/api/v1/service/shutdown",
            json!({
                "command_id": command, "service_id": self.service_id,
                "expected_version": status.version, "project_ids": projects,
            }),
            timeout,
        )
    }
}

pub fn existing(options: &Options) -> Result<Option<Connection>> {
    if options.smoke {
        return Ok(None);
    }
    let Some(anchor): Option<Anchor> =
        read_record(&options.private_state.join("web-service.json"))?
    else {
        return Ok(None);
    };
    if anchor.schema_version != 1
        || anchor.project_id != options.project
        || !same_path(&anchor.workspace, &options.workspace)
    {
        return Err("私有目录中的启动记录属于其他 Project 或工作区。".into());
    }
    let connection = Connection::read(&anchor.ready_file, options, Some(&anchor.service_id))?;
    match connection {
        Some(connection)
            if connection
                .status(options, Duration::from_secs(2))?
                .is_some() =>
        {
            Ok(Some(connection))
        }
        _ => Ok(None),
    }
}

fn lifecycle_tail(options: &Options) -> Option<String> {
    let path = options.private_state.join("web-lifecycle.jsonl");
    let mut file = open_regular_file_nofollow(&path).ok()?;
    let metadata = file.metadata().ok()?;
    let start = metadata.len().saturating_sub(MAX_RECORD);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return None;
    }
    let mut tail = String::new();
    if file.take(MAX_RECORD).read_to_string(&mut tail).is_err() {
        return None;
    }
    Some(tail)
}

pub fn normal_exit_recorded(options: &Options, service: &str) -> bool {
    let Some(tail) = lifecycle_tail(options) else {
        return false;
    };
    tail.lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .is_some_and(|record| {
            record["service_id"] == service && record["event"] == "listener_closed"
        })
}

pub fn explicit_exit_recorded(options: &Options, service: &str) -> bool {
    let Some(tail) = lifecycle_tail(options) else {
        return false;
    };
    tail.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|record| record["service_id"] == service && record["event"] == "finish_accepted")
}

#[cfg(all(test, unix))]
mod unix_tests {
    use std::{fs, io::Read, os::unix::fs::symlink, path::Path};

    use super::{open_regular_file_nofollow, same_path};

    #[test]
    fn open_regular_file_nofollow_rejects_symlinks_on_unix() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.json");
        let link = dir.path().join("link.json");
        fs::write(&target, b"{\"ok\":true}").unwrap();
        symlink(&target, &link).unwrap();

        let mut content = String::new();
        open_regular_file_nofollow(&target)
            .unwrap()
            .read_to_string(&mut content)
            .unwrap();
        assert_eq!(content, "{\"ok\":true}");

        let err = open_regular_file_nofollow(&link).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn same_path_preserves_trailing_backslash_on_unix() {
        assert!(same_path(Path::new("/tmp/prism/"), Path::new("/tmp/prism")));
        assert!(!same_path(
            Path::new("/tmp/prism\\"),
            Path::new("/tmp/prism")
        ));
    }
}
