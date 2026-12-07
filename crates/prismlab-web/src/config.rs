use std::{collections::HashMap, ffi::OsString, fmt, path::PathBuf};

use prismlab_domain::ProjectId;

use crate::StartupError;

/// Paths are supplied by the local launcher, never by HTTP clients. Directories
/// already exist; the server does not browse for or create a user's workspace.
#[derive(Clone)]
pub struct Config {
    pub workspace: PathBuf,
    pub private_state: PathBuf,
    pub project: ProjectId,
    /// Empty when the sidecar serves APIs only; supplied paths still require
    /// a built index.html. Keeping PathBuf preserves existing Rust callers.
    pub web_dir: PathBuf,
    pub port: u16,
    pub ready_file: Option<PathBuf>,
    /// When launched with a piped stdin, EOF means the owning launcher is gone.
    pub parent_stdin: bool,
    /// Optional user-level channel store. HTTP requests cannot select its path.
    pub agent_config_root: Option<PathBuf>,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// Parses arguments after the executable name. Duplicate, unknown and missing
/// options fail rather than silently choosing a different directory or project.
pub fn parse_arguments(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<Config, StartupError> {
    let mut arguments = arguments.into_iter();
    let mut options = HashMap::new();
    let mut parent_stdin = false;
    while let Some(name) = arguments.next() {
        let name = name
            .into_string()
            .map_err(|_| StartupError::InvalidArguments)?;
        if name == "--parent-stdin" {
            if parent_stdin {
                return Err(StartupError::InvalidArguments);
            }
            parent_stdin = true;
            continue;
        }
        if !matches!(
            name.as_str(),
            "--workspace"
                | "--private-state"
                | "--project"
                | "--web-dir"
                | "--port"
                | "--ready-file"
                | "--agent-config-root"
        ) {
            return Err(StartupError::InvalidArguments);
        }
        let value = arguments.next().ok_or(StartupError::InvalidArguments)?;
        if options.insert(name, value).is_some() {
            return Err(StartupError::InvalidArguments);
        }
    }
    let mut required = |key| options.remove(key).ok_or(StartupError::InvalidArguments);
    let workspace = PathBuf::from(required("--workspace")?);
    let private_state = PathBuf::from(required("--private-state")?);
    let project = required("--project")?
        .into_string()
        .map_err(|_| StartupError::InvalidArguments)?;
    if project.len() > 512 {
        return Err(StartupError::InvalidArguments);
    }
    let project = ProjectId::new(project).map_err(|_| StartupError::InvalidArguments)?;
    let web_dir = match options.remove("--web-dir") {
        Some(path) if path.is_empty() => return Err(StartupError::InvalidArguments),
        Some(path) => PathBuf::from(path),
        None => PathBuf::new(),
    };
    let port = options
        .remove("--port")
        .map(|value| {
            value
                .into_string()
                .ok()
                .and_then(|value| value.parse::<u16>().ok())
                .ok_or(StartupError::InvalidArguments)
        })
        .transpose()?
        .unwrap_or(3847);
    let ready_file = options.remove("--ready-file").map(PathBuf::from);
    let agent_config_root = options.remove("--agent-config-root").map(PathBuf::from);
    if agent_config_root
        .as_ref()
        .is_some_and(|path| !path.is_absolute())
    {
        return Err(StartupError::InvalidArguments);
    }
    Ok(Config {
        workspace,
        private_state,
        project,
        web_dir,
        port,
        ready_file,
        parent_stdin,
        agent_config_root,
    })
}
