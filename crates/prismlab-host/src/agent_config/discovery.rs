//! Read-only catalog discovery: no process, native settings, or implicit home.
//! Only the separate, explicitly invoked version probe may execute a program.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::Duration,
};

use prismlab_runtime::process::{ProcessSpec, StartupClosureId, capture_output};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AgentConfigError, AgentEntry, CatalogPlatform, PathRule};

/// Trusted environment snapshot. Default is empty and never reads the process
/// environment. Roots/variables must be absolute normalized directory paths.
#[derive(Debug, Clone)]
pub struct DiscoveryEnvironment {
    pub platform: CatalogPlatform,
    pub path: Vec<PathBuf>,
    pub home: Option<PathBuf>,
    pub appdata: Option<PathBuf>,
    pub localappdata: Option<PathBuf>,
    pub variables: BTreeMap<String, PathBuf>,
}

impl Default for DiscoveryEnvironment {
    fn default() -> Self {
        Self {
            platform: if cfg!(windows) {
                CatalogPlatform::Windows
            } else if cfg!(target_os = "macos") {
                CatalogPlatform::Macos
            } else {
                CatalogPlatform::Linux
            },
            path: Vec::new(),
            home: None,
            appdata: None,
            localappdata: None,
            variables: BTreeMap::new(),
        }
    }
}

/// Internal key for a validated, user-selected executable path. This lives in
/// the trusted environment snapshot, not in the process environment or HTTP.
pub fn manual_executable_path_key(agent_id: &str) -> String {
    format!("prismlab.manual_executable.{agent_id}")
}

fn manual_executable_path<'a>(
    entry: &AgentEntry,
    env: &'a DiscoveryEnvironment,
) -> Option<&'a PathBuf> {
    env.variables.get(&manual_executable_path_key(&entry.id))
}

/// Filesystem facts, independent of capability and integration status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryStatus {
    ExecutableFound,
    TracesOnly,
    NotFound,
    Unknown,
}

/// A canonical entry, not launch permission. Package version is metadata only.
/// Multiple shims to one canonical entry appear once, in discovery order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiscoveredExecutable {
    pub discovered_path: PathBuf,
    pub executable: PathBuf,
    pub node_executable: Option<PathBuf>,
    pub package_name: Option<String>,
    pub package_version: Option<String>,
}

/// Fixed diagnostic codes; no settings, shim text, or OS error messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryDiagnostic {
    FilesystemUnavailable,
    UnsupportedEntry,
    IdentityUnverified,
    NodeMissing,
    InvalidMetadata,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentDiscovery {
    pub agent_id: String,
    pub status: DiscoveryStatus,
    pub executables: Vec<DiscoveredExecutable>,
    pub traces: Vec<PathBuf>,
    pub diagnostics: Vec<DiscoveryDiagnostic>,
    /// Absolute directories actually searched, in precedence order.
    pub searched_locations: Vec<PathBuf>,
}

/// Roster-scan metadata kept beside the public discovery facts. The legacy
/// PowerShell-only hint avoids repeating candidate probes in the web adapter.
#[derive(Debug, Clone)]
pub struct AgentDiscoveryBatchResult {
    pub discovery: AgentDiscovery,
    pub powershell_shim_only: bool,
}

impl std::ops::Deref for AgentDiscoveryBatchResult {
    type Target = AgentDiscovery;

    fn deref(&self) -> &Self::Target {
        &self.discovery
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryFileKind {
    File,
    Directory,
    Other,
}

/// Read-only seam for deterministic permission-error tests. Implementations
/// gain neither process environment access nor launch authority.
pub trait DiscoveryFileSystem {
    fn file_kind(&self, path: &Path) -> io::Result<Option<DiscoveryFileKind>>;
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;
    fn is_executable_file(&self, path: &Path, _platform: CatalogPlatform) -> io::Result<bool> {
        Ok(self.file_kind(path)? == Some(DiscoveryFileKind::File))
    }
    fn read_package(&self, path: &Path) -> Result<Option<Vec<u8>>, ExecutableSearchError>;
    /// One bounded directory level for runtime-manager version roots. File names
    /// only; discovery never executes a manager to ask it for its global root.
    fn child_directories(&self, _path: &Path) -> io::Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }
    /// Optional, per-scan candidate-name index. Implementations that provide it
    /// let the batch scanner skip a metadata probe for every absent executable
    /// name in a directory.
    fn directory_file_names(
        &self,
        _path: &Path,
        _platform: CatalogPlatform,
    ) -> io::Result<Option<Arc<HashSet<String>>>> {
        Ok(None)
    }
    fn read_metadata(
        &self,
        path: &Path,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, ExecutableSearchError> {
        let bytes = self.read_package(path)?;
        if bytes.as_ref().is_some_and(|bytes| bytes.len() > limit) {
            return Err(ExecutableSearchError::MetadataTooLarge);
        }
        Ok(bytes)
    }
    /// At most 128 bytes of a verified executable entry, never a native config.
    fn read_program_header(&self, _path: &Path) -> Result<Vec<u8>, ExecutableSearchError> {
        Err(ExecutableSearchError::UnsupportedExecutable)
    }
}

#[derive(Debug, Default)]
pub struct LocalDiscoveryFileSystem;

impl DiscoveryFileSystem for LocalDiscoveryFileSystem {
    fn file_kind(&self, path: &Path) -> io::Result<Option<DiscoveryFileKind>> {
        match fs::metadata(path) {
            Ok(metadata) => Ok(Some(if metadata.is_file() {
                DiscoveryFileKind::File
            } else if metadata.is_dir() {
                DiscoveryFileKind::Directory
            } else {
                DiscoveryFileKind::Other
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        fs::canonicalize(path)
    }

    fn is_executable_file(&self, path: &Path, platform: CatalogPlatform) -> io::Result<bool> {
        let metadata = match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        if platform == CatalogPlatform::Windows {
            return Ok(super::pe_version::is_pe_executable(path));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            Ok(metadata.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        {
            let _ = metadata;
            Ok(true)
        }
    }

    fn child_directories(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        let mut directories = fs::read_dir(path)?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                entry
                    .file_type()
                    .ok()
                    .filter(|kind| kind.is_dir())
                    .map(|_| entry.path())
            })
            .take(64)
            .collect::<Vec<_>>();
        directories.sort();
        Ok(directories)
    }

    fn read_package(&self, path: &Path) -> Result<Option<Vec<u8>>, ExecutableSearchError> {
        // P1's bounded, no-link reader; only npm package.json is passed here.
        super::io::read(path).map_err(|error| match error {
            AgentConfigError::UnsafePath => ExecutableSearchError::UnsafeMetadata,
            AgentConfigError::InvalidNativeConfiguration => ExecutableSearchError::MetadataTooLarge,
            _ => ExecutableSearchError::Io(io::ErrorKind::Other),
        })
    }

    fn read_program_header(&self, path: &Path) -> Result<Vec<u8>, ExecutableSearchError> {
        let file = fs::File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(ExecutableSearchError::UnsupportedExecutable);
        }
        let mut prefix = Vec::new();
        file.take(128).read_to_end(&mut prefix)?;
        Ok(prefix)
    }

    fn read_metadata(
        &self,
        path: &Path,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, ExecutableSearchError> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(ExecutableSearchError::UnsafeMetadata);
        }
        if metadata.len() > limit as u64 {
            return Err(ExecutableSearchError::MetadataTooLarge);
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err(ExecutableSearchError::MetadataTooLarge);
        }
        Ok(Some(bytes))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutableSearchError {
    AbsolutePathRequired,
    ExecutableMissing,
    UnsupportedExecutable,
    NodeMissing,
    InvalidMetadata,
    MetadataTooLarge,
    UnsafeMetadata,
    VersionProbeFailed,
    StartupClosureUnconfirmed(StartupClosureId),
    Io(io::ErrorKind),
}

impl fmt::Display for ExecutableSearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AbsolutePathRequired => "发现路径必须是规范的绝对路径。",
            Self::ExecutableMissing => "可执行入口不存在。",
            Self::UnsupportedExecutable => "未能核实可执行入口；不会执行 shell 垫片。",
            Self::NodeMissing => "此 npm 入口缺少原生 Node.js 程序。",
            Self::InvalidMetadata | Self::MetadataTooLarge | Self::UnsafeMetadata => {
                "包元数据无法安全核实。"
            }
            Self::VersionProbeFailed => "版本探测未返回有界、成功且可识别的响应。",
            Self::StartupClosureUnconfirmed(_) => {
                "探测进程的关闭尚待核对，完成核对后才能继续启动。"
            }
            Self::Io(_) => "发现路径暂不可访问。",
        })
    }
}

impl std::error::Error for ExecutableSearchError {}

impl From<io::Error> for ExecutableSearchError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

fn absolute(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|part| part == Component::ParentDir)
}

/// First resolvable alternative, not first existing directory: environment
/// overrides retain their meaning even when the directory is not yet created.
pub fn resolve_catalog_path(rule: &PathRule, env: &DiscoveryEnvironment) -> Option<PathBuf> {
    rule.validate().ok()?;
    if rule.platform != CatalogPlatform::Any && rule.platform != env.platform {
        return None;
    }
    rule.alternatives.iter().find_map(|template| {
        let (token, suffix) = template.strip_prefix('{')?.split_once('}')?;
        let root = match token {
            "home" => env.home.as_ref(),
            "appdata" => env.appdata.as_ref(),
            "localappdata" => env.localappdata.as_ref(),
            token => env.variables.get(token.strip_prefix("env:")?),
        }?;
        if !absolute(root) {
            return None;
        }
        let mut path = root.clone();
        for component in suffix.split('/').filter(|part| !part.is_empty()) {
            path.push(component);
        }
        Some(path)
    })
}

fn environment_directory(env: &DiscoveryEnvironment, name: &str) -> Option<PathBuf> {
    env.variables
        .get(name)
        .or_else(|| {
            env.variables
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value)
        })
        .filter(|path| absolute(path))
        .cloned()
}

fn add_directory(directories: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, path: PathBuf) {
    if absolute(&path) && seen.insert(path_key(&path)) {
        directories.push(path);
    }
}

fn npm_prefix_from_config(
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
) -> Option<PathBuf> {
    let home = env.home.as_deref().filter(|path| absolute(path))?;
    let bytes = filesystem
        .read_metadata(&home.join(".npmrc"), 64 * 1024)
        .ok()??;
    let text = std::str::from_utf8(&bytes).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("prefix") {
            continue;
        }
        let value = value.trim().trim_matches(['"', '\'']);
        let path = if value == "~" {
            home.to_path_buf()
        } else if let Some(relative) = value
            .strip_prefix("~/")
            .or_else(|| value.strip_prefix("~\\"))
        {
            home.join(relative)
        } else {
            PathBuf::from(value)
        };
        if path.is_absolute() {
            return Some(path);
        }
    }
    None
}

fn add_versioned_manager_bins(
    directories: &mut Vec<PathBuf>,
    seen: &mut HashSet<PathBuf>,
    root: &Path,
    platform: CatalogPlatform,
    filesystem: &dyn DiscoveryFileSystem,
    layout: &[&str],
) {
    let Ok(versions) = filesystem.child_directories(root) else {
        return;
    };
    for version in versions.into_iter().take(64) {
        for suffix in layout {
            let mut path = version.clone();
            for component in suffix.split('/').filter(|component| !component.is_empty()) {
                path.push(component);
            }
            add_directory(directories, seen, path);
        }
    }
    let _ = platform;
}

/// Common global bins plus the real executable directories under Node version
/// managers. These are filesystem-only lookups: npm/pnpm/yarn/bun are never
/// invoked to discover their own roots.
fn manager_search_directories(
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
) -> Vec<PathBuf> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let Some(home) = env.home.as_deref().filter(|path| absolute(path)) else {
        return result;
    };

    for relative in [
        ".local/bin",
        ".cargo/bin",
        ".bun/bin",
        ".volta/bin",
        ".yarn/bin",
    ] {
        add_directory(&mut result, &mut seen, home.join(relative));
    }
    if let Some(prefix) = &env.appdata {
        add_directory(&mut result, &mut seen, prefix.join("npm"));
        add_directory(&mut result, &mut seen, prefix.join("Yarn/bin"));
        add_directory(&mut result, &mut seen, prefix.join("Python/Scripts"));
        add_directory(&mut result, &mut seen, prefix.join("uv/bin"));
    }
    if let Some(prefix) = npm_prefix_from_config(env, filesystem) {
        if env.platform == CatalogPlatform::Windows {
            add_directory(&mut result, &mut seen, prefix);
        } else {
            add_directory(&mut result, &mut seen, prefix.join("bin"));
        }
    }
    if let Some(local) = &env.localappdata {
        for relative in ["Volta/bin", "pnpm", "Yarn/bin", "fnm_multishells"] {
            add_directory(&mut result, &mut seen, local.join(relative));
        }
        let python = local.join("Programs/Python");
        if let Ok(versions) = filesystem.child_directories(&python) {
            for version in versions.into_iter().take(32) {
                add_directory(&mut result, &mut seen, version.join("Scripts"));
            }
        }
    }
    if env.platform == CatalogPlatform::Windows {
        let scoop = environment_directory(env, "SCOOP").unwrap_or_else(|| home.join("scoop"));
        add_directory(&mut result, &mut seen, scoop.join("shims"));
        let chocolatey = environment_directory(env, "ChocolateyInstall")
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData\chocolatey"));
        add_directory(&mut result, &mut seen, chocolatey.join("bin"));
        let fnm = environment_directory(env, "FNM_DIR")
            .or_else(|| env.appdata.as_ref().map(|path| path.join("fnm")));
        if let Some(fnm) = fnm {
            add_versioned_manager_bins(
                &mut result,
                &mut seen,
                &fnm.join("node-versions"),
                env.platform,
                filesystem,
                &["installation"],
            );
        }
        let nvm = environment_directory(env, "NVM_HOME")
            .or_else(|| env.appdata.as_ref().map(|path| path.join("nvm")));
        if let Some(nvm) = nvm {
            add_versioned_manager_bins(
                &mut result,
                &mut seen,
                &nvm,
                env.platform,
                filesystem,
                &[""],
            );
        }
    } else {
        add_directory(&mut result, &mut seen, home.join(".linuxbrew/bin"));
        for path in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/home/linuxbrew/.linuxbrew/bin",
        ] {
            add_directory(&mut result, &mut seen, PathBuf::from(path));
        }
        let nvm = environment_directory(env, "NVM_DIR").unwrap_or_else(|| home.join(".nvm"));
        add_versioned_manager_bins(
            &mut result,
            &mut seen,
            &nvm.join("versions/node"),
            env.platform,
            filesystem,
            &["bin"],
        );
        let mut fnm_roots = vec![
            environment_directory(env, "FNM_DIR").map(|path| path.join("node-versions")),
            Some(home.join(".local/share/fnm/node-versions")),
        ];
        if env.platform == CatalogPlatform::Macos {
            fnm_roots.push(Some(
                home.join("Library/Application Support/fnm/node-versions"),
            ));
        }
        for root in fnm_roots.into_iter().flatten() {
            add_versioned_manager_bins(
                &mut result,
                &mut seen,
                &root,
                env.platform,
                filesystem,
                &["installation/bin"],
            );
        }
    }
    if let Some(path) = environment_directory(env, "PNPM_HOME") {
        add_directory(&mut result, &mut seen, path);
    }
    if let Some(path) = environment_directory(env, "NPM_CONFIG_PREFIX") {
        if env.platform == CatalogPlatform::Windows {
            add_directory(&mut result, &mut seen, path);
        } else {
            add_directory(&mut result, &mut seen, path.join("bin"));
        }
    }
    if let Some(path) = environment_directory(env, "UV_TOOL_BIN_DIR") {
        add_directory(&mut result, &mut seen, path);
    }
    if let Some(path) = environment_directory(env, "PIPX_BIN_DIR") {
        add_directory(&mut result, &mut seen, path);
    }
    if let Some(path) = environment_directory(env, "YARN_GLOBAL_FOLDER") {
        add_directory(
            &mut result,
            &mut seen,
            path.join("global/node_modules/.bin"),
        );
        add_directory(&mut result, &mut seen, path.join("bin"));
    }
    if let Some(path) = environment_directory(env, "CARGO_HOME") {
        add_directory(&mut result, &mut seen, path.join("bin"));
    }
    if let Some(path) = environment_directory(env, "BUN_INSTALL") {
        add_directory(&mut result, &mut seen, path.join("bin"));
    }
    if let Some(path) = environment_directory(env, "VOLTA_HOME") {
        add_directory(&mut result, &mut seen, path.join("bin"));
    }
    let scoop_apps = environment_directory(env, "SCOOP")
        .unwrap_or_else(|| home.join("scoop"))
        .join("apps");
    for app in filesystem
        .child_directories(&scoop_apps)
        .unwrap_or_default()
        .into_iter()
        .take(64)
    {
        add_directory(&mut result, &mut seen, app.join("current"));
    }
    result
}

fn same_directory(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| {
        let text = path
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        text.strip_prefix("//?/")
            .unwrap_or(&text)
            .trim_end_matches('/')
            .to_owned()
    };
    normalize(left) == normalize(right)
}

fn extend_package_roots_for_shim(
    roots: &mut Vec<PathBuf>,
    shim_directory: &Path,
    binary_directory: &Path,
    package_roots: impl IntoIterator<Item = PathBuf>,
) {
    if same_directory(shim_directory, binary_directory) {
        roots.extend(package_roots);
    }
}

/// Read only package roots associated with this shim's own installation
/// directory. A same-named package elsewhere cannot lend the shim its identity.
fn manager_package_roots(
    shim_directory: &Path,
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
) -> Vec<PathBuf> {
    let mut roots = vec![shim_directory.join("node_modules")];
    if let Some(home) = env.home.as_deref() {
        let npm_global = home.join(".npm-global");
        let npm_bin = if env.platform == CatalogPlatform::Windows {
            npm_global.clone()
        } else {
            npm_global.join("bin")
        };
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &npm_bin,
            [npm_global.join("node_modules")],
        );

        let bun = environment_directory(env, "BUN_INSTALL").unwrap_or_else(|| home.join(".bun"));
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &bun.join("bin"),
            [bun.join("install/global/node_modules")],
        );

        let yarn_bin = home.join(".yarn/bin");
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &yarn_bin,
            [
                home.join(".config/yarn/global/node_modules"),
                home.join(".yarn/global/node_modules"),
            ],
        );

        let pnpm = home.join(".local/share/pnpm");
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &pnpm,
            [pnpm.join("global/5/node_modules")],
        );

        if let Some(prefix) = environment_directory(env, "NPM_CONFIG_PREFIX")
            .or_else(|| npm_prefix_from_config(env, filesystem))
        {
            let npm_bin = if env.platform == CatalogPlatform::Windows {
                prefix.clone()
            } else {
                prefix.join("bin")
            };
            extend_package_roots_for_shim(
                &mut roots,
                shim_directory,
                &npm_bin,
                [prefix.join("node_modules"), prefix.join("lib/node_modules")],
            );
        }
    }
    if let Some(appdata) = &env.appdata {
        let npm_bin = appdata.join("npm");
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &npm_bin,
            [npm_bin.join("node_modules")],
        );

        let yarn_bin = appdata.join("Yarn/bin");
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &yarn_bin,
            [appdata.join("Yarn/Data/global/node_modules")],
        );
    }
    if let Some(local) = &env.localappdata {
        let pnpm = local.join("pnpm");
        let mut pnpm_roots = vec![pnpm.join("global/5/node_modules")];
        pnpm_roots.extend(
            filesystem
                .child_directories(&pnpm.join("global"))
                .unwrap_or_default()
                .into_iter()
                .take(16)
                .map(|version| version.join("node_modules")),
        );
        extend_package_roots_for_shim(&mut roots, shim_directory, &pnpm, pnpm_roots);

        let yarn_bin = local.join("Yarn/bin");
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &yarn_bin,
            [local.join("Yarn/Data/global/node_modules")],
        );

        let bun = local.join(".bun");
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &bun.join("bin"),
            [bun.join("install/global/node_modules")],
        );
    }

    if let Some(prefix) = environment_directory(env, "NPM_CONFIG_PREFIX") {
        let npm_bin = if env.platform == CatalogPlatform::Windows {
            prefix.clone()
        } else {
            prefix.join("bin")
        };
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &npm_bin,
            [prefix.join("node_modules"), prefix.join("lib/node_modules")],
        );
    }

    if let Some(pnpm) = environment_directory(env, "PNPM_HOME") {
        let mut pnpm_roots = vec![pnpm.join("global/5/node_modules")];
        pnpm_roots.extend(
            filesystem
                .child_directories(&pnpm.join("global"))
                .unwrap_or_default()
                .into_iter()
                .take(16)
                .map(|version| version.join("node_modules")),
        );
        extend_package_roots_for_shim(&mut roots, shim_directory, &pnpm, pnpm_roots);
    }

    if let Some(yarn) = environment_directory(env, "YARN_GLOBAL_FOLDER") {
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &yarn.join("global/node_modules/.bin"),
            [yarn.join("global/node_modules")],
        );
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &yarn.join("bin"),
            [
                yarn.join("node_modules"),
                yarn.join("global/node_modules"),
                yarn.join("global/5/node_modules"),
            ],
        );
    }

    let nvm = environment_directory(env, "NVM_HOME").or_else(|| {
        if env.platform == CatalogPlatform::Windows {
            env.appdata.as_ref().map(|path| path.join("nvm"))
        } else {
            environment_directory(env, "NVM_DIR")
                .map(|path| path.join("versions/node"))
                .or_else(|| {
                    env.home
                        .as_ref()
                        .map(|path| path.join(".nvm/versions/node"))
                })
        }
    });
    if let Some(nvm) = nvm {
        for version in filesystem
            .child_directories(&nvm)
            .unwrap_or_default()
            .into_iter()
            .take(32)
        {
            let bin = if env.platform == CatalogPlatform::Windows {
                version.clone()
            } else {
                version.join("bin")
            };
            extend_package_roots_for_shim(
                &mut roots,
                shim_directory,
                &bin,
                [
                    version.join("node_modules"),
                    version.join("lib/node_modules"),
                ],
            );
        }
    }
    let fnm = environment_directory(env, "FNM_DIR").or_else(|| {
        if env.platform == CatalogPlatform::Windows {
            env.appdata.as_ref().map(|path| path.join("fnm"))
        } else {
            env.home.as_ref().map(|path| path.join(".local/share/fnm"))
        }
    });
    if let Some(fnm) = fnm {
        let versions = fnm.join("node-versions");
        for version in filesystem
            .child_directories(&versions)
            .unwrap_or_default()
            .into_iter()
            .take(32)
        {
            let installation = version.join("installation");
            let bin = if env.platform == CatalogPlatform::Windows {
                installation.clone()
            } else {
                installation.join("bin")
            };
            extend_package_roots_for_shim(
                &mut roots,
                shim_directory,
                &bin,
                [
                    installation.join("node_modules"),
                    version.join("node_modules"),
                    version.join("lib/node_modules"),
                ],
            );
        }
    }

    if let Some(bun) = environment_directory(env, "BUN_INSTALL") {
        extend_package_roots_for_shim(
            &mut roots,
            shim_directory,
            &bun.join("bin"),
            [bun.join("install/global/node_modules")],
        );
    }
    let mut seen = HashSet::new();
    roots.retain(|path| absolute(path) && seen.insert(path_key(path)));
    roots
}

/// Searches ordered PATH + declared directories, never registry/shell profiles.
pub fn discover_agent(entry: &AgentEntry, env: &DiscoveryEnvironment) -> AgentDiscovery {
    discover_agent_with_filesystem(entry, env, &LocalDiscoveryFileSystem)
}

/// Discovers a catalog in one read-only filesystem snapshot. Common manager
/// roots and directory listings are shared across entries; per-Agent identity
/// checks still run independently and in parallel.
pub fn discover_agents(
    entries: &[AgentEntry],
    env: &DiscoveryEnvironment,
) -> Vec<AgentDiscoveryBatchResult> {
    if entries.is_empty() {
        return Vec::new();
    }

    let filesystem = BatchDiscoveryFileSystem::new(env.platform);
    let manager_directories = manager_search_directories(env, &filesystem);
    let workers = thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(entries.len());
    let chunk_size = entries.len().div_ceil(workers);

    thread::scope(|scope| {
        let handles = entries
            .chunks(chunk_size)
            .map(|chunk| {
                let filesystem = &filesystem;
                let manager_directories = &manager_directories;
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|entry| {
                            discover_agent_with_manager_directories(
                                entry,
                                env,
                                filesystem,
                                Some(manager_directories),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("Agent discovery worker panicked"))
            .collect()
    })
}

#[derive(Debug)]
struct BatchDirectoryListing {
    file_names: Arc<HashSet<String>>,
    child_directories: Vec<PathBuf>,
}

type DirectoryListingCache =
    Mutex<HashMap<PathBuf, Arc<OnceLock<Result<Arc<BatchDirectoryListing>, io::ErrorKind>>>>>;
type FileKindCache =
    Mutex<HashMap<PathBuf, Arc<OnceLock<Result<Option<DiscoveryFileKind>, io::ErrorKind>>>>>;

/// The batch scanner keeps one bounded directory enumeration and one file
/// metadata result per normalized path for the duration of a roster scan.
struct BatchDiscoveryFileSystem {
    platform: CatalogPlatform,
    directories: DirectoryListingCache,
    file_kinds: FileKindCache,
}

impl BatchDiscoveryFileSystem {
    fn new(platform: CatalogPlatform) -> Self {
        Self {
            platform,
            directories: Mutex::new(HashMap::new()),
            file_kinds: Mutex::new(HashMap::new()),
        }
    }

    fn listing(&self, path: &Path) -> io::Result<Arc<BatchDirectoryListing>> {
        let key = path_key(path);
        let cell = {
            let mut cache = self
                .directories
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            cache
                .entry(key)
                .or_insert_with(|| Arc::new(OnceLock::new()))
                .clone()
        };
        let result = cell.get_or_init(|| {
            let entries = fs::read_dir(path).map_err(|error| error.kind())?;
            let mut file_names = HashSet::new();
            let mut child_directories = Vec::new();
            for entry in entries {
                let Ok(entry) = entry else { continue };
                let entry_path = entry.path();
                if let Some(name) = entry_path.file_name().and_then(|name| name.to_str()) {
                    file_names.insert(directory_name_key(name, self.platform));
                }
                if child_directories.len() < 64
                    && entry.file_type().ok().is_some_and(|kind| kind.is_dir())
                {
                    child_directories.push(entry_path);
                }
            }
            child_directories.sort();
            Ok(Arc::new(BatchDirectoryListing {
                file_names: Arc::new(file_names),
                child_directories,
            }))
        });
        result.clone().map_err(io::Error::from)
    }
}

impl DiscoveryFileSystem for BatchDiscoveryFileSystem {
    fn file_kind(&self, path: &Path) -> io::Result<Option<DiscoveryFileKind>> {
        let key = path_key(path);
        let cell = {
            let mut cache = self
                .file_kinds
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            cache
                .entry(key)
                .or_insert_with(|| Arc::new(OnceLock::new()))
                .clone()
        };
        (*cell.get_or_init(|| {
            LocalDiscoveryFileSystem
                .file_kind(path)
                .map_err(|error| error.kind())
        }))
        .map_err(io::Error::from)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        LocalDiscoveryFileSystem.canonicalize(path)
    }

    fn is_executable_file(&self, path: &Path, platform: CatalogPlatform) -> io::Result<bool> {
        LocalDiscoveryFileSystem.is_executable_file(path, platform)
    }

    fn read_package(&self, path: &Path) -> Result<Option<Vec<u8>>, ExecutableSearchError> {
        LocalDiscoveryFileSystem.read_package(path)
    }

    fn child_directories(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        match self.listing(path) {
            Ok(listing) => Ok(listing.child_directories.clone()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }

    fn directory_file_names(
        &self,
        path: &Path,
        _platform: CatalogPlatform,
    ) -> io::Result<Option<Arc<HashSet<String>>>> {
        match self.listing(path) {
            Ok(listing) => Ok(Some(listing.file_names.clone())),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(Some(Arc::new(HashSet::new())))
            }
            Err(error) => Err(error),
        }
    }

    fn read_metadata(
        &self,
        path: &Path,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, ExecutableSearchError> {
        LocalDiscoveryFileSystem.read_metadata(path, limit)
    }

    fn read_program_header(&self, path: &Path) -> Result<Vec<u8>, ExecutableSearchError> {
        LocalDiscoveryFileSystem.read_program_header(path)
    }
}

fn directory_name_key(name: &str, platform: CatalogPlatform) -> String {
    if platform == CatalogPlatform::Windows {
        name.to_ascii_lowercase()
    } else {
        name.to_owned()
    }
}

pub fn discover_agent_with_filesystem(
    entry: &AgentEntry,
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
) -> AgentDiscovery {
    discover_agent_with_manager_directories(entry, env, filesystem, None).discovery
}

fn discover_agent_with_manager_directories(
    entry: &AgentEntry,
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
    shared_manager_directories: Option<&[PathBuf]>,
) -> AgentDiscoveryBatchResult {
    let mut result = AgentDiscovery {
        agent_id: entry.id.clone(),
        status: DiscoveryStatus::NotFound,
        executables: Vec::new(),
        traces: Vec::new(),
        diagnostics: Vec::new(),
        searched_locations: Vec::new(),
    };
    if let Some(manual_path) = manual_executable_path(entry, env) {
        if let Some(parent) = manual_path.parent().filter(|_| absolute(manual_path)) {
            result.searched_locations.push(parent.to_path_buf());
        }
        match resolve_entry(entry, manual_path, None, env, filesystem, None) {
            Ok(executable) => result.executables.push(executable),
            Err(error) => diagnostic(
                &mut result,
                match error {
                    ExecutableSearchError::NodeMissing => DiscoveryDiagnostic::NodeMissing,
                    ExecutableSearchError::Io(_)
                    | ExecutableSearchError::UnsafeMetadata
                    | ExecutableSearchError::ExecutableMissing => {
                        DiscoveryDiagnostic::FilesystemUnavailable
                    }
                    ExecutableSearchError::InvalidMetadata
                    | ExecutableSearchError::MetadataTooLarge => {
                        DiscoveryDiagnostic::InvalidMetadata
                    }
                    _ => DiscoveryDiagnostic::UnsupportedEntry,
                },
            ),
        }
        result.status = if result.executables.is_empty() {
            DiscoveryStatus::Unknown
        } else {
            DiscoveryStatus::ExecutableFound
        };
        return AgentDiscoveryBatchResult {
            discovery: result,
            powershell_shim_only: false,
        };
    }
    let mut directories = Vec::new();
    let mut search_seen = HashSet::new();
    let manager_directories = shared_manager_directories
        .map(<[PathBuf]>::to_vec)
        .unwrap_or_else(|| manager_search_directories(env, filesystem));
    for directory in env
        .path
        .iter()
        .cloned()
        .chain(
            entry
                .extra_search_dirs
                .iter()
                .filter_map(|rule| resolve_catalog_path(rule, env)),
        )
        .chain(manager_directories)
    {
        if absolute(&directory) && search_seen.insert(path_key(&directory)) {
            directories.push(directory);
        }
    }
    let fallback_directories = env
        .path
        .iter()
        .cloned()
        .chain(
            entry
                .extra_search_dirs
                .iter()
                .filter_map(|rule| resolve_catalog_path(rule, env)),
        )
        .filter(|directory| absolute(directory))
        .map(|directory| path_key(&directory))
        .collect::<HashSet<_>>();
    result.searched_locations = directories.clone();
    if entry.id == "antigravity"
        && let Some(managed_dir) = prismlab_antigravity_dir(env)
    {
        result.searched_locations.insert(0, managed_dir);
    }
    let mut directory_file_names = HashMap::new();
    for directory in &directories {
        match filesystem.directory_file_names(directory, env.platform) {
            Ok(Some(names)) => {
                directory_file_names.insert(path_key(directory), names);
            }
            Ok(None) => {}
            // When a directory cannot be enumerated, preserve the original
            // per-candidate `file_kind` path below; it distinguishes a denied
            // candidate from an absent one without changing the scan result.
            Err(_) => {}
        }
    }
    let mut seen = HashSet::new();
    if entry.id == "antigravity"
        && let Some(executable) = managed_prismlab_antigravity(env, filesystem)
        && filesystem
            .is_executable_file(&executable.executable, env.platform)
            .unwrap_or(false)
    {
        seen.insert(path_key(&executable.executable));
        result.executables.push(executable);
    }
    let (mut powershell_candidate, mut other_candidate) = (false, false);
    for candidate in executable_candidates(&entry.executable_names, directories, env.platform) {
        let Some(parent) = candidate.parent() else {
            continue;
        };
        let directory_key = path_key(parent);
        if let Some(names) = directory_file_names.get(&directory_key)
            && !candidate
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| names.contains(&directory_name_key(name, env.platform)))
        {
            continue;
        }
        match filesystem.file_kind(&candidate) {
            Ok(Some(DiscoveryFileKind::File)) => {
                if fallback_directories.contains(&directory_key) {
                    if extension(&candidate, &["ps1"]) {
                        powershell_candidate = true;
                    } else {
                        other_candidate = true;
                    }
                }
            }
            Ok(_) => continue,
            Err(_) => {
                diagnostic(&mut result, DiscoveryDiagnostic::FilesystemUnavailable);
                continue;
            }
        }
        match resolve_entry(entry, &candidate, None, env, filesystem, None) {
            Ok(executable) => {
                if entry.identity_signals.require_identity
                    && executable.package_name.is_none()
                    && !trusted_identity(entry, &executable, env, filesystem)
                {
                    diagnostic(&mut result, DiscoveryDiagnostic::IdentityUnverified);
                    continue;
                }
                if seen.insert(path_key(&executable.executable)) {
                    result.executables.push(executable);
                }
            }
            Err(error) => diagnostic(
                &mut result,
                match error {
                    ExecutableSearchError::NodeMissing => DiscoveryDiagnostic::NodeMissing,
                    ExecutableSearchError::Io(_)
                    | ExecutableSearchError::UnsafeMetadata
                    | ExecutableSearchError::ExecutableMissing => {
                        DiscoveryDiagnostic::FilesystemUnavailable
                    }
                    ExecutableSearchError::InvalidMetadata
                    | ExecutableSearchError::MetadataTooLarge => {
                        DiscoveryDiagnostic::InvalidMetadata
                    }
                    _ => DiscoveryDiagnostic::UnsupportedEntry,
                },
            ),
        }
    }
    let mut seen = HashSet::new();
    for path in entry
        .config_paths
        .iter()
        .chain(&entry.session_paths)
        .filter_map(|rule| resolve_catalog_path(rule, env))
    {
        match filesystem.file_kind(&path) {
            Ok(Some(DiscoveryFileKind::Directory)) => match filesystem.canonicalize(&path) {
                Ok(path) if seen.insert(path_key(&path)) => result.traces.push(path),
                Ok(_) => {}
                Err(_) => diagnostic(&mut result, DiscoveryDiagnostic::FilesystemUnavailable),
            },
            Ok(_) => {}
            Err(_) => diagnostic(&mut result, DiscoveryDiagnostic::FilesystemUnavailable),
        }
    }
    result.status = if !result.executables.is_empty() {
        DiscoveryStatus::ExecutableFound
    } else if !result.diagnostics.is_empty() {
        DiscoveryStatus::Unknown
    } else if !result.traces.is_empty() {
        DiscoveryStatus::TracesOnly
    } else {
        DiscoveryStatus::NotFound
    };
    AgentDiscoveryBatchResult {
        discovery: result,
        powershell_shim_only: powershell_candidate && !other_candidate,
    }
}

/// PrismLab's own managed tools root (independent of T3 Code or any third-party
/// directory): `<local_data>/PrismLab/tools`, or explicit `PRISMLAB_TOOLS_DIR`.
pub fn prismlab_tools_root(env: &DiscoveryEnvironment) -> Option<PathBuf> {
    if let Some(explicit) = environment_directory(env, "PRISMLAB_TOOLS_DIR") {
        return Some(explicit);
    }
    let base = match env.platform {
        CatalogPlatform::Windows => env
            .localappdata
            .as_ref()
            .filter(|root| absolute(root))
            .cloned()
            .or_else(|| {
                env.home
                    .as_ref()
                    .filter(|root| absolute(root))
                    .map(|home| home.join("AppData/Local"))
            })?,
        CatalogPlatform::Macos => env
            .home
            .as_ref()
            .filter(|root| absolute(root))
            .map(|home| home.join("Library/Application Support"))?,
        CatalogPlatform::Linux => environment_directory(env, "XDG_DATA_HOME").or_else(|| {
            env.home
                .as_ref()
                .filter(|root| absolute(root))
                .map(|home| home.join(".local/share"))
        })?,
        CatalogPlatform::Any => return None,
    };
    Some(base.join("PrismLab/tools"))
}

fn prismlab_antigravity_dir(env: &DiscoveryEnvironment) -> Option<PathBuf> {
    let platform = match env.platform {
        CatalogPlatform::Windows => "win32",
        CatalogPlatform::Macos => "darwin",
        CatalogPlatform::Linux => "linux",
        CatalogPlatform::Any => return None,
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else {
        return None;
    };
    Some(
        prismlab_tools_root(env)?
            .join("antigravity-acp")
            .join(format!("{platform}-{arch}")),
    )
}

/// PrismLab's built-in Antigravity CLI path following T3 Code's versioned layout
/// (`<PrismLab>/tools/antigravity-acp/<platform>-<arch>/active.json` +
/// `versions/<releaseId>/<binary>`), with a direct `<binary>` fallback inside
/// the same PrismLab-owned folder. Never consults `~/.t3`.
fn managed_prismlab_antigravity(
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
) -> Option<DiscoveredExecutable> {
    let root = prismlab_antigravity_dir(env)?;
    let binary_name = if env.platform == CatalogPlatform::Windows {
        "agy.exe"
    } else {
        "antigravity"
    };
    if let Ok(Some(bytes)) = filesystem.read_metadata(&root.join("active.json"), 4096)
        && let Ok(active) = serde_json::from_slice::<Value>(&bytes)
        && let Some(release) = active.get("releaseId").and_then(Value::as_str)
        && (16..=128).contains(&release.len())
        && release
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        let version_root = root.join("versions").join(release);
        let binary = version_root.join(binary_name);
        if require_file(filesystem, &binary).is_ok()
            && let Ok(executable) = filesystem.canonicalize(&binary)
        {
            let mut package_version = filesystem
                .read_metadata(&version_root.join(".install-complete.json"), 8192)
                .ok()
                .flatten()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|value| {
                    value
                        .get("version")
                        .or_else(|| value.get("packageVersion"))
                        .and_then(Value::as_str)
                        .filter(|v| {
                            !v.trim().is_empty()
                                && v.len() <= 128
                                && !v.chars().any(char::is_control)
                        })
                        .map(str::to_owned)
                });
            if package_version.is_none()
                && env.platform == CatalogPlatform::Windows
                && extension(&executable, &["exe"])
            {
                package_version = super::pe_version::version(&executable);
            }
            return Some(DiscoveredExecutable {
                discovered_path: executable.clone(),
                executable,
                node_executable: None,
                package_name: None,
                package_version,
            });
        }
    }
    // Direct drop-in inside PrismLab's managed antigravity folder.
    let direct_candidates = [
        root.join(binary_name),
        prismlab_tools_root(env)?
            .join("antigravity-acp")
            .join(binary_name),
    ];
    for binary in direct_candidates {
        if require_file(filesystem, &binary).is_ok()
            && let Ok(executable) = filesystem.canonicalize(&binary)
        {
            let package_version = (env.platform == CatalogPlatform::Windows
                && extension(&executable, &["exe"]))
            .then(|| super::pe_version::version(&executable))
            .flatten();
            return Some(DiscoveredExecutable {
                discovered_path: executable.clone(),
                executable,
                node_executable: None,
                package_name: None,
                package_version,
            });
        }
    }
    None
}

fn diagnostic(result: &mut AgentDiscovery, code: DiscoveryDiagnostic) {
    if !result.diagnostics.contains(&code) {
        result.diagnostics.push(code);
    }
}

fn path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    return PathBuf::from(path.to_string_lossy().to_lowercase());
    #[cfg(not(windows))]
    path.to_path_buf()
}

fn trusted_identity(
    entry: &AgentEntry,
    executable: &DiscoveredExecutable,
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
) -> bool {
    entry
        .identity_signals
        .trusted_executable_dirs
        .iter()
        .filter_map(|rule| resolve_catalog_path(rule, env))
        .filter_map(|path| filesystem.canonicalize(&path).ok())
        .any(|root| {
            executable
                .executable
                .parent()
                .is_some_and(|parent| path_key(parent) == path_key(&root))
        })
}

/// The legacy two-runtime entry point shares this ordering. Relative PATH
/// entries and non-basename executable names never become candidates.
pub(crate) fn executable_candidates(
    names: &[String],
    directories: impl IntoIterator<Item = PathBuf>,
    platform: CatalogPlatform,
) -> Vec<PathBuf> {
    let suffixes: &[&str] = if platform == CatalogPlatform::Windows {
        &[".exe", ".cmd", ".bat", ".ps1"]
    } else {
        &[""]
    };
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for directory in directories.into_iter().filter(|path| absolute(path)) {
        if !seen.insert(path_key(&directory)) {
            continue;
        }
        for name in names.iter().filter(|name| {
            !name.is_empty()
                && *name != "."
                && *name != ".."
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        }) {
            for suffix in suffixes {
                result.push(directory.join(format!("{name}{suffix}")));
            }
        }
    }
    result
}

/// Resolves an explicit selection using supplied environment/package identities;
/// it does not authorize that executable for launch.
pub fn resolve_catalog_executable(
    entry: &AgentEntry,
    executable: &Path,
    node: Option<&Path>,
    env: &DiscoveryEnvironment,
) -> Result<DiscoveredExecutable, ExecutableSearchError> {
    if entry.id == "antigravity"
        && let Some(managed) = managed_prismlab_antigravity(env, &LocalDiscoveryFileSystem)
        && fs::canonicalize(executable).ok().as_ref() == Some(&managed.executable)
    {
        return Ok(managed);
    }
    resolve_entry(
        entry,
        executable,
        node,
        env,
        &LocalDiscoveryFileSystem,
        None,
    )
}

/// Preserves the legacy adapter's exact official npm entrypoint restrictions.
pub(crate) fn resolve_legacy_executable(
    entry: &AgentEntry,
    executable: &Path,
    node: Option<&Path>,
    env: &DiscoveryEnvironment,
    expected_entry: &str,
) -> Result<DiscoveredExecutable, ExecutableSearchError> {
    resolve_entry(
        entry,
        executable,
        node,
        env,
        &LocalDiscoveryFileSystem,
        Some(expected_entry),
    )
}

fn extension(path: &Path, values: &[&str]) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|ext| values.iter().any(|value| ext.eq_ignore_ascii_case(value)))
}

fn require_file(
    filesystem: &dyn DiscoveryFileSystem,
    path: &Path,
) -> Result<(), ExecutableSearchError> {
    if !absolute(path) {
        return Err(ExecutableSearchError::AbsolutePathRequired);
    }
    if filesystem.file_kind(path)? != Some(DiscoveryFileKind::File) {
        return Err(ExecutableSearchError::ExecutableMissing);
    }
    Ok(())
}

fn native_program(path: &Path, platform: CatalogPlatform) -> bool {
    (platform != CatalogPlatform::Windows || extension(path, &["exe"]))
        && !extension(path, &["cmd", "ps1", "bat", "js", "mjs", "cjs", "sh"])
}

/// npm may declare an extensionless Node launcher (for example bin/cline).
/// Recognize its interpreter without running the npm shim or accepting shell
/// instructions. Native binaries and scripts for other interpreters retain
/// their existing platform-specific treatment.
pub(crate) fn node_program(
    path: &Path,
    platform: CatalogPlatform,
    filesystem: &dyn DiscoveryFileSystem,
) -> Result<bool, ExecutableSearchError> {
    if extension(path, &["js", "mjs", "cjs"]) {
        return Ok(true);
    }
    // POSIX already executes these through their shebang. Preserve its native
    // launch path, including executable files that are not readable.
    if platform != CatalogPlatform::Windows || path.extension().is_some() {
        return Ok(false);
    }
    let prefix = filesystem.read_program_header(path)?;
    let end = prefix.iter().position(|byte| *byte == b'\n');
    if end.is_none() && prefix.len() == 128 {
        return Ok(false);
    }
    let Ok(line) = std::str::from_utf8(&prefix[..end.unwrap_or(prefix.len())]) else {
        return Ok(false);
    };
    let Some(interpreter) = line.strip_prefix("#!") else {
        return Ok(false);
    };
    let words = interpreter.split_ascii_whitespace().collect::<Vec<_>>();
    Ok(matches!(
        words.as_slice(),
        ["/usr/bin/env", "node"] | ["/usr/bin/node"] | ["/bin/node"]
    ))
}

fn resolve_entry(
    entry: &AgentEntry,
    executable: &Path,
    node: Option<&Path>,
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
    expected_entry: Option<&str>,
) -> Result<DiscoveredExecutable, ExecutableSearchError> {
    require_file(filesystem, executable)?;
    if extension(executable, &["cmd", "ps1", "bat"]) {
        return resolve_npm(entry, executable, node, env, filesystem, expected_entry);
    }
    let canonical = filesystem.canonicalize(executable)?;
    let node = if node_program(&canonical, env.platform, filesystem)? {
        Some(resolve_node(node, None, env, filesystem)?)
    } else {
        if !native_program(&canonical, env.platform)
            || !filesystem.is_executable_file(&canonical, env.platform)?
        {
            return Err(ExecutableSearchError::UnsupportedExecutable);
        }
        None
    };
    let mut package_name = None;
    let mut package_version = None;
    if env.platform == CatalogPlatform::Windows && extension(&canonical, &["exe"]) {
        if let Some((name, version)) = bunx_package_metadata(entry, &canonical, env, filesystem) {
            package_name = Some(name);
            package_version = version;
        }
        if package_version.is_none() {
            package_version = super::pe_version::version(&canonical);
        }
    }
    Ok(DiscoveredExecutable {
        discovered_path: canonical.clone(),
        executable: canonical,
        node_executable: node,
        package_name,
        package_version,
    })
}

/// Bun's Windows shims keep their package entry point in a small UTF-16LE
/// sidecar. Resolve only packages already declared for this catalog entry.
fn bunx_package_metadata(
    entry: &AgentEntry,
    executable: &Path,
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
) -> Option<(String, Option<String>)> {
    let bytes = filesystem
        .read_metadata(&executable.with_extension("bunx"), 64 * 1024)
        .ok()??;
    if bytes.len() > 64 * 1024 {
        return None;
    }
    let units = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect::<Vec<_>>();
    let path_text = String::from_utf16_lossy(&units)
        .trim_start_matches('\u{feff}')
        .replace('\0', "")
        .replace('\\', "/");

    entry
        .identity_signals
        .npm_packages
        .iter()
        .find_map(|package| {
            let package_root = bunx_package_root(&path_text, package);
            let mut metadata_paths = Vec::new();
            if let Some(root) = package_root {
                metadata_paths.push(root.join("package.json"));
            }
            metadata_paths.extend(bun_global_package_jsons(executable, env, package));

            let mut seen = HashSet::new();
            metadata_paths.into_iter().find_map(|path| {
                if !absolute(&path) || !seen.insert(path_key(&path)) {
                    return None;
                }
                let bytes = filesystem.read_metadata(&path, 64 * 1024).ok()??;
                if bytes.len() > 64 * 1024 {
                    return None;
                }
                let metadata: Value = serde_json::from_slice(&bytes).ok()?;
                if metadata.get("name").and_then(Value::as_str) != Some(package.as_str()) {
                    return None;
                }
                let version = metadata
                    .get("version")
                    .and_then(Value::as_str)
                    .filter(|version| {
                        version.len() <= 128 && !version.chars().any(char::is_control)
                    })
                    .map(str::to_owned);
                Some((package.clone(), version))
            })
        })
}

fn bunx_package_root(path_text: &str, package: &str) -> Option<PathBuf> {
    let marker = format!("node_modules/{package}/");
    let start = path_text.find(&marker)?;
    if start > 0 && path_text.as_bytes().get(start - 1) != Some(&b'/') {
        return None;
    }
    let end = start.checked_add(marker.len())?.checked_sub(1)?;
    let root = PathBuf::from(&path_text[..end]);
    absolute(&root).then_some(root)
}

fn bun_global_package_jsons(
    executable: &Path,
    env: &DiscoveryEnvironment,
    package: &str,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(root) = env.variables.get("BUN_INSTALL") {
        roots.push(root.clone());
    }
    if let Some(home) = &env.home {
        roots.push(home.join(".bun"));
    }
    let mut ancestor = executable.parent();
    while let Some(path) = ancestor {
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(".bun"))
        {
            roots.push(path.to_path_buf());
        }
        ancestor = path.parent();
    }

    let mut seen = HashSet::new();
    roots
        .into_iter()
        .map(|root| {
            root.join("install")
                .join("global")
                .join("node_modules")
                .join(package)
                .join("package.json")
        })
        .filter(|path| absolute(path) && seen.insert(path_key(path)))
        .collect()
}

fn resolve_node(
    node: Option<&Path>,
    adjacent: Option<&Path>,
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
) -> Result<PathBuf, ExecutableSearchError> {
    let name = if env.platform == CatalogPlatform::Windows {
        "node.exe"
    } else {
        "node"
    };
    let mut candidates = Vec::new();
    if let Some(node) = node {
        candidates.push(node.to_path_buf());
    } else {
        if let Some(parent) = adjacent {
            candidates.push(parent.join(name));
        }
        candidates.extend(
            env.path
                .iter()
                .filter(|path| absolute(path))
                .map(|path| path.join(name)),
        );
        candidates.extend(
            manager_search_directories(env, filesystem)
                .into_iter()
                .map(|path| path.join(name)),
        );
    }
    for path in candidates {
        if !absolute(&path) {
            return Err(ExecutableSearchError::AbsolutePathRequired);
        }
        if filesystem.file_kind(&path)? == Some(DiscoveryFileKind::File) {
            if !native_program(&path, env.platform)
                || !filesystem.is_executable_file(&path, env.platform)?
            {
                return Err(ExecutableSearchError::UnsupportedExecutable);
            }
            return filesystem.canonicalize(&path).map_err(Into::into);
        }
        if node.is_some() {
            return Err(ExecutableSearchError::ExecutableMissing);
        }
    }
    Err(ExecutableSearchError::NodeMissing)
}

fn resolve_npm(
    entry: &AgentEntry,
    shim: &Path,
    node: Option<&Path>,
    env: &DiscoveryEnvironment,
    filesystem: &dyn DiscoveryFileSystem,
    expected_entry: Option<&str>,
) -> Result<DiscoveredExecutable, ExecutableSearchError> {
    let parent = shim
        .parent()
        .ok_or(ExecutableSearchError::UnsupportedExecutable)?;
    let managed_modules = managed_release_modules(parent, filesystem);
    let package_roots = manager_package_roots(parent, env, filesystem);
    for package in &entry.identity_signals.npm_packages {
        for root in package_roots
            .iter()
            .cloned()
            .chain(managed_modules.clone())
            .map(|modules| modules.join(package))
        {
            let Some(bytes) = filesystem.read_package(&root.join("package.json"))? else {
                continue;
            };
            let metadata: Value = serde_json::from_slice(&bytes)
                .map_err(|_| ExecutableSearchError::InvalidMetadata)?;
            if !metadata.is_object() {
                return Err(ExecutableSearchError::InvalidMetadata);
            }
            if metadata.get("name").and_then(Value::as_str) != Some(package) {
                continue;
            }
            let name = if expected_entry.is_some() {
                // Legacy explicit selections may have renamed the shim, while the
                // runtime's official bin key must remain unchanged.
                entry.executable_names.first().map(String::as_str)
            } else {
                shim.file_stem().and_then(|name| name.to_str())
            }
            .ok_or(ExecutableSearchError::UnsupportedExecutable)?;
            let bin = metadata
                .get("bin")
                .and_then(|bin| {
                    bin.as_str()
                        .or_else(|| bin.get(name).and_then(Value::as_str))
                })
                .ok_or(ExecutableSearchError::UnsupportedExecutable)?;
            let relative = bin.trim_start_matches("./");
            if expected_entry.is_some_and(|expected| relative != expected)
                || !safe_package_entry(relative)
            {
                return Err(ExecutableSearchError::UnsupportedExecutable);
            }
            let script = root.join(relative);
            require_file(filesystem, &script)?;
            let canonical_root = filesystem.canonicalize(&root)?;
            let executable = filesystem.canonicalize(&script)?;
            if !executable.starts_with(&canonical_root) {
                return Err(ExecutableSearchError::UnsafeMetadata);
            }
            let node_executable = if node_program(&executable, env.platform, filesystem)? {
                Some(resolve_node(node, Some(parent), env, filesystem)?)
            } else if native_program(&executable, env.platform) {
                None
            } else {
                return Err(ExecutableSearchError::UnsupportedExecutable);
            };
            return Ok(DiscoveredExecutable {
                discovered_path: filesystem.canonicalize(shim)?,
                executable,
                node_executable,
                package_name: Some(package.clone()),
                package_version: metadata
                    .get("version")
                    .and_then(Value::as_str)
                    .filter(|version| {
                        version.len() <= 128 && !version.chars().any(char::is_control)
                    })
                    .map(str::to_owned),
            });
        }
    }
    Err(ExecutableSearchError::UnsupportedExecutable)
}

/// Versioned installers such as Pi's official `pi.dev` installer keep the
/// launcher in `<agent>/bin` and the npm package under
/// `<agent>/install/releases/<current-version>/node_modules`. Only the bounded
/// version marker is read here; the launcher itself is never parsed or run, and
/// the package must still be one the catalog entry declares.
fn managed_release_modules(
    shim_dir: &Path,
    filesystem: &dyn DiscoveryFileSystem,
) -> Option<PathBuf> {
    let install = shim_dir.parent()?.join("install");
    let bytes = filesystem
        .read_metadata(&install.join("current-version"), 128)
        .ok()??;
    let version = std::str::from_utf8(&bytes).ok()?.trim();
    let valid = !version.is_empty()
        && version != "."
        && version != ".."
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    valid.then(|| install.join("releases").join(version).join("node_modules"))
}

fn safe_package_entry(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.chars().any(|c| c.is_control() || "\\:{}".contains(c))
        && value
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Explicit opt-in, separate from discovery. Uses the same hidden managed
/// process capture as `probe_native_version`: 5 seconds, 4096 combined bytes,
/// closed stdin, process-tree cleanup. Never called by `discover_agent`.
pub fn probe_discovered_version(
    entry: &DiscoveredExecutable,
) -> Result<String, ExecutableSearchError> {
    let mut paths = vec![entry.executable.as_path()];
    if let Some(node) = &entry.node_executable {
        paths.push(node.as_path());
    }
    crate::version_cache::probe("catalog", &paths, || observe_version(entry))
}

fn observe_version(entry: &DiscoveredExecutable) -> Result<String, ExecutableSearchError> {
    let cwd = entry
        .executable
        .parent()
        .ok_or(ExecutableSearchError::VersionProbeFailed)?;
    let program = entry.node_executable.as_ref().unwrap_or(&entry.executable);
    if !absolute(program) || !native_program(program, DiscoveryEnvironment::default().platform) {
        return Err(ExecutableSearchError::VersionProbeFailed);
    }
    let mut spec = ProcessSpec::new(program, cwd);
    if entry.node_executable.is_some() {
        spec = spec.arg(entry.executable.as_os_str());
    }
    let output =
        capture_output(spec.arg("--version"), Duration::from_secs(5), 4096).map_err(|error| {
            error.startup_closure_id().map_or(
                ExecutableSearchError::VersionProbeFailed,
                ExecutableSearchError::StartupClosureUnconfirmed,
            )
        })?;
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| ExecutableSearchError::VersionProbeFailed)?
        .trim();
    if !output.exit.success
        || text.len() > 512
        || text.chars().any(char::is_control)
        || !text
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .any(|part| {
                part.split('.').count() >= 2
                    && part.split('.').all(|number| {
                        !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())
                    })
            })
    {
        return Err(ExecutableSearchError::VersionProbeFailed);
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs as test_fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("prismlab-discovery-{}-{nonce}", std::process::id()));
            test_fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = test_fs::remove_dir_all(&self.0);
        }
    }

    fn windows_env(home: &Path, path: PathBuf) -> DiscoveryEnvironment {
        DiscoveryEnvironment {
            platform: CatalogPlatform::Windows,
            path: vec![path],
            home: Some(home.to_path_buf()),
            appdata: None,
            localappdata: None,
            variables: BTreeMap::new(),
        }
    }

    fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
        bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn pe_with_version(major: u16, minor: u16, build: u16, revision: u16) -> Vec<u8> {
        let pe = 0x80;
        let optional_size = 0xe0;
        let section = pe + 24 + optional_size;
        let resource_file_offset = 0x200;
        let version_resource_offset = 0x260;
        let mut bytes = vec![0; 0x500];
        bytes[..2].copy_from_slice(b"MZ");
        put_u32(&mut bytes, 60, pe as u32);
        bytes[pe..pe + 4].copy_from_slice(b"PE\0\0");
        put_u16(&mut bytes, pe + 6, 1);
        put_u16(&mut bytes, pe + 20, optional_size as u16);
        let optional = pe + 24;
        put_u16(&mut bytes, optional, 0x20b);
        put_u32(&mut bytes, optional + 112 + 16, 0x1000);
        put_u32(&mut bytes, optional + 112 + 20, 128);
        put_u32(&mut bytes, section + 12, 0x1000);
        put_u32(&mut bytes, section + 16, 0x300);
        put_u32(&mut bytes, section + 20, resource_file_offset as u32);

        let resource = resource_file_offset;
        put_u16(&mut bytes, resource + 14, 1);
        put_u32(&mut bytes, resource + 16, 16);
        put_u32(&mut bytes, resource + 20, 0x8000_0018);
        put_u16(&mut bytes, resource + 24 + 14, 1);
        put_u32(&mut bytes, resource + 40, 0);
        put_u32(&mut bytes, resource + 44, 0x8000_0030);
        put_u16(&mut bytes, resource + 48 + 14, 1);
        put_u32(&mut bytes, resource + 64, 0);
        put_u32(&mut bytes, resource + 68, 72);
        put_u32(&mut bytes, resource + 72, 0x1060);

        let key = "VS_VERSION_INFO\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let fixed = (6 + key.len() + 3) & !3;
        let mut version_info = vec![0; fixed + 16];
        version_info[6..6 + key.len()].copy_from_slice(&key);
        put_u32(&mut version_info, fixed, 0xfeef_04bd);
        put_u32(
            &mut version_info,
            fixed + 8,
            (u32::from(major) << 16) | u32::from(minor),
        );
        put_u32(
            &mut version_info,
            fixed + 12,
            (u32::from(build) << 16) | u32::from(revision),
        );
        put_u32(&mut bytes, resource + 76, version_info.len() as u32);
        bytes[version_resource_offset..version_resource_offset + version_info.len()]
            .copy_from_slice(&version_info);
        bytes
    }

    fn write_bunx(path: &Path, target: &Path) {
        let text = target.to_string_lossy().replace('\\', "/");
        let bytes = text
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        test_fs::write(path, bytes).unwrap();
    }

    fn synthetic_pe() -> Vec<u8> {
        let mut bytes = vec![0u8; 90];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[70..72].copy_from_slice(&1u16.to_le_bytes());
        bytes[84..86].copy_from_slice(&2u16.to_le_bytes());
        bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes
    }

    #[test]
    fn reads_bunx_global_package_version_for_windows_exe() {
        let temp = TempDir::new();
        let package = "@oh-my-pi/pi-coding-agent";
        let binary_dir = temp.path().join(".bun/bin");
        let package_root = temp
            .path()
            .join(".bun/install/global/node_modules")
            .join(package);
        test_fs::create_dir_all(&binary_dir).unwrap();
        test_fs::create_dir_all(&package_root).unwrap();
        let executable = binary_dir.join("omp.exe");
        test_fs::write(&executable, synthetic_pe()).unwrap();
        write_bunx(
            &binary_dir.join("omp.bunx"),
            &package_root.join("dist/index.mjs"),
        );
        test_fs::write(
            package_root.join("package.json"),
            format!(r#"{{"name":"{package}","version":"18.12.4"}}"#),
        )
        .unwrap();

        let catalog = super::super::builtin_catalog().unwrap();
        let entry = catalog.get("omp").unwrap();
        let discovery = discover_agent(entry, &windows_env(temp.path(), binary_dir));

        let detected = discovery.executables.first().unwrap();
        assert_eq!(detected.package_name.as_deref(), Some(package));
        assert_eq!(detected.package_version.as_deref(), Some("18.12.4"));
    }

    #[test]
    fn pe_version_fills_missing_windows_exe_package_version() {
        let temp = TempDir::new();
        let binary_dir = temp.path().join("bin");
        test_fs::create_dir_all(&binary_dir).unwrap();
        let executable = binary_dir.join("claude.exe");
        test_fs::write(&executable, pe_with_version(2, 1, 332, 0)).unwrap();

        let catalog = super::super::builtin_catalog().unwrap();
        let discovery = discover_agent(
            catalog.get("claude").unwrap(),
            &windows_env(temp.path(), binary_dir),
        );

        let detected = discovery.executables.first().unwrap();
        assert_eq!(detected.package_name, None);
        assert_eq!(detected.package_version.as_deref(), Some("2.1.332"));
    }

    #[test]
    fn bunx_package_version_precedes_pe_resource_version() {
        let temp = TempDir::new();
        let package = "@oh-my-pi/pi-coding-agent";
        let binary_dir = temp.path().join(".bun/bin");
        let package_root = temp
            .path()
            .join(".bun/install/global/node_modules")
            .join(package);
        test_fs::create_dir_all(&binary_dir).unwrap();
        test_fs::create_dir_all(&package_root).unwrap();
        let executable = binary_dir.join("omp.exe");
        test_fs::write(&executable, pe_with_version(99, 1, 2, 3)).unwrap();
        write_bunx(
            &binary_dir.join("omp.bunx"),
            &package_root.join("dist/index.mjs"),
        );
        test_fs::write(
            package_root.join("package.json"),
            format!(r#"{{"name":"{package}","version":"18.12.4"}}"#),
        )
        .unwrap();

        let catalog = super::super::builtin_catalog().unwrap();
        let discovery = discover_agent(
            catalog.get("omp").unwrap(),
            &windows_env(temp.path(), binary_dir),
        );

        assert_eq!(
            discovery.executables[0].package_version.as_deref(),
            Some("18.12.4")
        );
    }

    #[test]
    fn antigravity_prefers_prismlab_builtin_managed_dir_and_ignores_t3_dir() {
        let temp = TempDir::new();
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let release = "0123456789abcdef0123456789abcdef";
        let localappdata = temp.path().join("AppData/Local");

        // Decoy T3 Code managed copy (must NEVER be discovered).
        let t3_release = temp.path().join(format!(
            ".t3/tools/antigravity-acp/win32-{arch}/versions/{release}"
        ));
        test_fs::create_dir_all(&t3_release).unwrap();
        test_fs::write(
            temp.path().join(format!(
                ".t3/tools/antigravity-acp/win32-{arch}/active.json"
            )),
            format!(r#"{{"releaseId":"{release}"}}"#),
        )
        .unwrap();
        test_fs::write(t3_release.join("agy.exe"), pe_with_version(1, 5, 16, 0)).unwrap();

        // Official installer copy.
        let official_dir = localappdata.join("agy/bin");
        test_fs::create_dir_all(&official_dir).unwrap();
        test_fs::write(official_dir.join("agy.exe"), pe_with_version(1, 5, 23, 0)).unwrap();

        let catalog = super::super::builtin_catalog().unwrap();
        let entry = catalog.get("antigravity").unwrap();
        let mut env = DiscoveryEnvironment {
            platform: CatalogPlatform::Windows,
            home: Some(temp.path().to_path_buf()),
            localappdata: Some(localappdata.clone()),
            ..Default::default()
        };

        // Without PrismLab built-in binary, official path is found and .t3 is ignored.
        let discovery = discover_agent(entry, &env);
        assert_eq!(discovery.executables.len(), 1);
        assert!(
            discovery.executables[0]
                .executable
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase()
                .contains("agy/bin/agy.exe")
        );
        assert!(
            !discovery
                .executables
                .iter()
                .any(|item| item.executable.to_string_lossy().contains(".t3"))
        );

        // Once PrismLab built-in managed release exists, it takes precedence over official path.
        let managed_root =
            localappdata.join(format!("PrismLab/tools/antigravity-acp/win32-{arch}"));
        let managed_release = managed_root.join("versions").join(release);
        test_fs::create_dir_all(&managed_release).unwrap();
        test_fs::write(
            managed_root.join("active.json"),
            format!(r#"{{"releaseId":"{release}"}}"#),
        )
        .unwrap();
        test_fs::write(
            managed_release.join(".install-complete.json"),
            format!(r#"{{"releaseId":"{release}","version":"1.5.25"}}"#),
        )
        .unwrap();
        test_fs::write(
            managed_release.join("agy.exe"),
            pe_with_version(1, 5, 25, 0),
        )
        .unwrap();

        let discovery = discover_agent(entry, &env);
        assert_eq!(discovery.executables.len(), 2);
        assert!(
            discovery.executables[0]
                .executable
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase()
                .contains("prismlab/tools/antigravity-acp")
        );
        assert_eq!(
            discovery.executables[0].package_version.as_deref(),
            Some("1.5.25")
        );

        // Explicit PRISMLAB_TOOLS_DIR override also works.
        let custom_tools = temp.path().join("custom-tools");
        let custom_dir = custom_tools.join(format!("antigravity-acp/win32-{arch}"));
        test_fs::create_dir_all(&custom_dir).unwrap();
        test_fs::write(custom_dir.join("agy.exe"), pe_with_version(1, 5, 26, 0)).unwrap();
        env.variables
            .insert("PRISMLAB_TOOLS_DIR".into(), custom_tools);
        let discovery = discover_agent(entry, &env);
        assert!(
            discovery.executables[0]
                .executable
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase()
                .contains("custom-tools/antigravity-acp")
        );
        assert_eq!(
            discovery.executables[0].package_version.as_deref(),
            Some("1.5.26")
        );
    }
}
