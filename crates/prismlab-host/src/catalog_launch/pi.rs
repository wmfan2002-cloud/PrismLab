//! pi-rpc catalog launches (Pi). The recipe is literal argv apart from
//! `{session_id}`, which becomes the Lab-generated UUID; the resolver then
//! appends `-e FILE` for the private Lab extension and the optional model
//! arguments. The bridge URL and token reach the Agent only through its
//! environment, which the extension references by name.
//!
//! Source evidence (`repo/pi@1402973a`, `packages/coding-agent`):
//! `src/cli/args.ts:96,136,186` parse only the separated `--mode`,
//! `--session-id` and `-e` spellings; `src/main.ts:436-448` creates a new
//! session for an unknown `--session-id`; `src/extensions/mcp/config.ts:146-150`
//! reads `mcp.json` from the agent directory (`src/config.ts:605-611`:
//! `PI_CODING_AGENT_DIR`, else `~/.pi/agent`) and from the trusted project's
//! `.pi`, and `src/extensions/mcp/index.ts:344-356` lets those files win over
//! an extension registration of the same name.

use std::{
    ffi::OsString,
    fmt, fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use prismlab_domain::{NativeSessionId, SessionId};
use serde::{Deserialize, Serialize};

use super::{
    BRIDGE_TOKEN, BRIDGE_URL, CatalogLaunchError, CatalogLaunchPolicy, CatalogLaunchRequest,
    check_bridge, literal, model_arguments_match, ordinary_directory,
};
use crate::{
    ChannelLaunch, ChannelRuntime, NativeCapabilities, PiRpcLaunch,
    agent_config::{
        AgentControl, AgentEntry, BridgeConflictCheck, CapabilityStatus, CatalogPlatform,
        DiscoveryEnvironment, LabToolsStrategy, PathRule, ResumeStrategy,
    },
    pi_bridge_extension, write_pi_bridge_extension,
};

const SESSION_ID: &str = "{session_id}";
const RECORDS: &str = "pi-sessions";
const MAX_PRIVATE_FILE: u64 = 64 * 1024;

/// Flags the resolver adds itself, or that would select another session,
/// output mode, extension set, model or tool set. A recipe naming one (or its
/// `=` spelling) outside the two required positions is refused.
const RESERVED: [&str; 19] = [
    "--mode",
    "--session-id",
    "--session",
    "--session-dir",
    "--continue",
    "-c",
    "--resume",
    "-r",
    "--fork",
    "--no-session",
    "--print",
    "-p",
    "--extension",
    "-e",
    "--model",
    "-m",
    "--no-tools",
    "-nt",
    "--no-mcp",
];

/// Lab-owned identities of one pi-rpc launch.
#[derive(Clone, PartialEq, Eq)]
pub struct PiCatalogSession {
    /// The Lab-generated canonical UUID of a new session, or the registered
    /// one being resumed (then equal to `CatalogLaunchRequest::resume_native`).
    pub native_session: NativeSessionId,
    /// A new extension file directly beneath the launch's private root, named
    /// `[A-Za-z0-9_-]+.ts`. `prepare_catalog_launch` creates it.
    pub extension_file: PathBuf,
    /// When resuming: the exact native record registered for the session.
    pub resume_record: Option<PathBuf>,
}

impl fmt::Debug for PiCatalogSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PiCatalogSession")
            .field("resuming", &self.resume_record.is_some())
            .finish_non_exhaustive()
    }
}

/// A pi-rpc recipe the driver can run: RPC mode and the exact session id in
/// their separated spellings, otherwise plain literals, `--model {model}` as
/// the only model template, and the Lab extension with its conflict files.
pub(super) fn recipe(control: &AgentControl) -> Result<(), CatalogLaunchError> {
    if control.lab_tools != LabToolsStrategy::PiExtension || control.bridge_conflicts.is_none() {
        return Err(CatalogLaunchError::PiExtensionUnverified);
    }
    let invalid = Err(CatalogLaunchError::ControlInvalid);
    let Some((first, args)) = control.command.split_first() else {
        return invalid;
    };
    let positions = |value: &str| {
        args.iter()
            .enumerate()
            .filter(|(_, arg)| arg.as_str() == value)
            .map(|(index, _)| index)
            .collect::<Vec<_>>()
    };
    let (mode, session, placeholder) = (
        positions("--mode"),
        positions("--session-id"),
        positions(SESSION_ID),
    );
    let ([mode], [session], [placeholder]) =
        (mode.as_slice(), session.as_slice(), placeholder.as_slice())
    else {
        return invalid;
    };
    let arguments = args.iter().enumerate().all(|(index, arg)| {
        index == *placeholder
            || (literal(arg) && (index == *mode || index == *session || !reserved(arg)))
    });
    if first == "{exe}"
        && args.get(mode + 1).map(String::as_str) == Some("rpc")
        && *placeholder == session + 1
        && arguments
        && (control.model_args.is_empty() || control.model_args == ["--model", "{model}"])
        && matches!(
            control.resume,
            ResumeStrategy::SessionIdArg | ResumeStrategy::None
        )
    {
        Ok(())
    } else {
        invalid
    }
}

fn reserved(arg: &str) -> bool {
    RESERVED.iter().any(|flag| {
        arg == *flag
            || arg
                .strip_prefix(flag)
                .is_some_and(|tail| tail.starts_with('='))
    })
}

/// Pi RPC has no native per-tool permission request. Fine still applies Lab
/// authorization; tool-level confirmation depends on the normal Pi runtime.
pub(super) fn capabilities(entry: &AgentEntry) -> NativeCapabilities {
    let summary = match entry.capabilities.disable_all_tools.status {
        CapabilityStatus::Supported => {
            "目录记录了禁用全部工具的能力，但 Lab 尚未以 --no-tools --no-mcp 启动并核实工具隔离，纯总结不可用。"
        }
        _ => "argv 虽可传 --no-tools --no-mcp，但禁用全部工具的实际效果未实测，纯总结同样阻断。",
    };
    NativeCapabilities {
        automatic: true,
        fine: true,
        summary_only: false,
        reason: format!(
            "该 Agent 的工具调用不会逐项确认。Pi RPC 没有原生工具审批；精细模式仍由 Lab 管理计划、派工与规则外授权。{summary}自动模式沿用 Pi 原生配置与工具规则。"
        ),
    }
}

/// The pi-rpc half of `resolve_catalog_launch`: argv after the program, the
/// trusted `PiRpcLaunch` and the bridge environment.
pub(super) fn runtime(
    request: &CatalogLaunchRequest<'_>,
    control: &AgentControl,
    cwd: &Path,
    arguments: &mut Vec<OsString>,
    model_arguments: Vec<OsString>,
) -> Result<(ChannelRuntime, Vec<(OsString, OsString)>), CatalogLaunchError> {
    let session = request
        .pi
        .as_ref()
        .filter(|session| uuid(session.native_session.as_str()))
        .ok_or(CatalogLaunchError::InvalidLaunch)?;
    let resume_record = match (&request.resume_native, &session.resume_record) {
        (None, None) => None,
        (Some(_), _) if control.resume != ResumeStrategy::SessionIdArg => {
            return Err(CatalogLaunchError::ResumeUnsupported);
        }
        (Some(native), Some(record)) if native == &session.native_session => {
            resume_record(request, native, record)?
        }
        (Some(native), None) if native == &session.native_session => {
            return Err(CatalogLaunchError::ResumeRecordUnavailable);
        }
        _ => return Err(CatalogLaunchError::InvalidLaunch),
    };
    let extension = extension_path(&request.private_state, &session.extension_file)?;
    let check = control
        .bridge_conflicts
        .as_ref()
        .ok_or(CatalogLaunchError::PiExtensionUnverified)?;
    let mcp_config_paths = conflict_paths(check, request.environment, cwd)?;
    check_bridge(request.bridge)?;
    let id = session.native_session.as_str();
    arguments.extend(
        control
            .command
            .iter()
            .skip(1)
            .map(|arg| OsString::from(if arg == SESSION_ID { id } else { arg })),
    );
    arguments.push("-e".into());
    arguments.push(extension.clone().into_os_string());
    arguments.extend(model_arguments);
    let mut launch = PiRpcLaunch::new(session.native_session.clone(), extension);
    launch.handshake_timeout = control
        .handshake_timeout()
        .map_err(|_| CatalogLaunchError::ControlInvalid)?;
    launch.model = request.model.map(str::to_owned);
    launch.mcp_config_paths = mcp_config_paths;
    launch.resume_record = resume_record;
    Ok((
        ChannelRuntime::PiRpc(launch),
        vec![
            (BRIDGE_URL.into(), request.bridge.url.clone().into()),
            (BRIDGE_TOKEN.into(), request.bridge.token.clone().into()),
        ],
    ))
}

/// The extension directly beneath the private root, in the ordinary spelling
/// Node can load when that names the same directory.
fn extension_path(private_state: &Path, file: &Path) -> Result<PathBuf, CatalogLaunchError> {
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| {
            name.len() <= 128
                && name.strip_suffix(".ts").is_some_and(|stem| {
                    !stem.is_empty()
                        && stem
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
                })
        })
        .filter(|_| file.parent() == Some(private_state))
        .ok_or(CatalogLaunchError::InvalidLaunch)?;
    let path = ordinary_directory(private_state).join(name);
    path.to_str()
        .is_some()
        .then_some(path)
        .ok_or(CatalogLaunchError::InvalidLaunch)
}

/// Exactly the files the Agent reads MCP servers from: the user-level one
/// and the one below the session working directory.
fn conflict_paths(
    check: &BridgeConflictCheck,
    environment: &DiscoveryEnvironment,
    cwd: &Path,
) -> Result<Vec<PathBuf>, CatalogLaunchError> {
    let user = first_set_path(&check.user, environment)
        .ok_or(CatalogLaunchError::BridgeConfigUnavailable)?;
    let mut project = cwd.to_path_buf();
    for part in &check.project {
        project.push(part);
    }
    Ok(vec![user, project])
}

/// The first alternative whose root is set, as Pi resolves its agent
/// directory (`PI_CODING_AGENT_DIR` when non-empty, else the home default).
/// A set root that is not an absolute normal path is not guessed around.
fn first_set_path(rule: &PathRule, environment: &DiscoveryEnvironment) -> Option<PathBuf> {
    if rule.validate().is_err()
        || (rule.platform != CatalogPlatform::Any && rule.platform != environment.platform)
    {
        return None;
    }
    for template in &rule.alternatives {
        let (token, suffix) = template.strip_prefix('{')?.split_once('}')?;
        let root = match token {
            "home" => environment.home.as_ref(),
            "appdata" => environment.appdata.as_ref(),
            "localappdata" => environment.localappdata.as_ref(),
            token => environment.variables.get(token.strip_prefix("env:")?),
        };
        let Some(root) = root.filter(|root| !root.as_os_str().is_empty()) else {
            continue;
        };
        if !normal_absolute(root) {
            return None;
        }
        let mut path = root.clone();
        for component in suffix.split('/').filter(|part| !part.is_empty()) {
            path.push(component);
        }
        return Some(path);
    }
    None
}

/// The pi-rpc half of `CatalogLaunchPolicy`: the recorded recipe with the
/// launch's own UUID, `-e` naming this policy's bridge extension inside the
/// private root, optional model arguments, and only the bridge environment.
pub(super) fn authorized(
    policy: &CatalogLaunchPolicy,
    launch: &ChannelLaunch,
    session: &PiRpcLaunch,
) -> bool {
    let authorization = &policy.authorization;
    let Some(rest) = policy.after_script(&launch.arguments) else {
        return false;
    };
    let id = session.native_session.as_str();
    let literals: Vec<&str> = authorization
        .command
        .iter()
        .skip(1)
        .map(|arg| if arg == SESSION_ID { id } else { arg.as_str() })
        .collect();
    let Some(extension) = session.extension_file.to_str() else {
        return false;
    };
    let fixed = literals.len() + 2;
    if rest.len() < fixed
        || rest
            .iter()
            .zip(literals.iter().chain(&["-e", extension]))
            .any(|(actual, expected)| actual.to_str() != Some(expected))
    {
        return false;
    }
    let model = &rest[fixed..];
    let model_matches = match &session.model {
        None => model.is_empty(),
        Some(chosen) => {
            model_arguments_match(model, &authorization.model_args)
                && model
                    .iter()
                    .zip(&authorization.model_args)
                    .all(|(actual, template)| {
                        actual.to_str() == Some(template.replace("{model}", chosen).as_str())
                    })
        }
    };
    let environment = launch.environment.len() == 2
        && launch.environment[0].0.to_str() == Some(BRIDGE_URL)
        && launch.environment[1].0.to_str() == Some(BRIDGE_TOKEN)
        && launch
            .environment
            .iter()
            .all(|(_, value)| !value.is_empty());
    model_matches
        && environment
        && !session.summary_only
        && !session.mcp_config_paths.is_empty()
        && extension_matches(policy, &session.extension_file)
}

/// The file is the Lab bridge registration for this policy's bridge, inside
/// the private root, and nothing else.
fn extension_matches(policy: &CatalogLaunchPolicy, file: &Path) -> bool {
    let Ok(expected) = pi_bridge_extension(&policy.bridge) else {
        return false;
    };
    let inside = match (
        fs::canonicalize(file),
        fs::canonicalize(&policy.private_state),
    ) {
        (Ok(file), Ok(root)) => file.starts_with(root),
        _ => false,
    };
    inside && read_private(file).is_some_and(|bytes| bytes == expected.as_bytes())
}

/// Creates the private files a resolved launch names, before it is spawned:
/// for pi-rpc a fresh Lab extension (an existing file is never replaced).
/// Returns the file to remove once the channel's shutdown completes, or when
/// spawning fails. DSH also names a JSON control file in its trusted launch.
pub fn prepare_catalog_launch(
    launch: &ChannelLaunch,
    bridge_executable: &Path,
) -> Result<Option<PathBuf>, CatalogLaunchError> {
    if let ChannelRuntime::Acp(acp) = &launch.runtime
        && let Some(patch) = &acp.permission_patch
    {
        super::dsh::prepare(&launch.private_state, patch)?;
        return Ok(Some(super::dsh::plugin_path(patch)));
    }
    let ChannelRuntime::PiRpc(session) = &launch.runtime else {
        return Ok(None);
    };
    write_pi_bridge_extension(
        &launch.private_state,
        &session.extension_file,
        bridge_executable,
    )
    .map_err(|_| CatalogLaunchError::PrivateStateUnavailable)?;
    Ok(Some(session.extension_file.clone()))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    format: u32,
    lab_session: String,
    native_session: String,
    record: PathBuf,
    /// `None` is the v1 format, which cannot prove there were no prompts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_attempted: Option<bool>,
}

impl Registration {
    fn matches(&self, lab: &SessionId, native: &NativeSessionId) -> bool {
        matches!(self.format, 1 | 2)
            && (self.format == 1 || self.prompt_attempted.is_some())
            && self.lab_session == lab.as_str()
            && self.native_session == native.as_str()
            && normal_absolute(&self.record)
    }

    fn never_prompted(&self) -> bool {
        self.format == 2 && self.prompt_attempted == Some(false)
    }
}

/// A missing file is different from an unreadable or non-regular record.
/// Only a proven empty v2 session may recreate a missing file with its UUID.
fn resume_record(
    request: &CatalogLaunchRequest<'_>,
    native: &NativeSessionId,
    record: &Path,
) -> Result<Option<PathBuf>, CatalogLaunchError> {
    if !normal_absolute(record) {
        return Err(CatalogLaunchError::ResumeRecordUnavailable);
    }
    match fs::symlink_metadata(record) {
        Ok(metadata) if metadata.is_file() && plain(&metadata) => {
            fs::File::open(record).map_err(|_| CatalogLaunchError::ResumeRecordUnavailable)?;
            Ok(Some(record.into()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let empty = registration_path(&request.private_state, native)
                .and_then(|path| read_registration(&path))
                .is_some_and(|registration| {
                    registration.matches(&request.lab_session, native)
                        && registration.record == record
                        && registration.never_prompted()
                });
            empty
                .then_some(None)
                .ok_or(CatalogLaunchError::ResumeRecordMissing)
        }
        _ => Err(CatalogLaunchError::ResumeRecordUnavailable),
    }
}

fn registration_path(private_state: &Path, native: &NativeSessionId) -> Option<PathBuf> {
    (normal_absolute(private_state) && uuid(native.as_str())).then(|| {
        private_state
            .join(RECORDS)
            .join(format!("{}.json", native.as_str()))
    })
}

/// Registers the exact native record Pi reported for a Lab session
/// (`SessionChannel::pi_session_record`). This established entry point does
/// not prove a zero-prompt session: it conservatively records
/// `prompt_attempted:true`, including when promoting an existing false marker.
/// A caller using `SessionChannel::send_turn` directly therefore keeps the
/// original rule that a missing native record must not be silently recreated.
pub fn save_pi_session_record(
    private_state: &Path,
    lab_session: &SessionId,
    native: &NativeSessionId,
    record: &Path,
) -> Result<(), CatalogLaunchError> {
    register_session(private_state, lab_session, native, record, true)
}

/// Registers a newly ready Pi session proven to have had no prompt attempts.
/// Only callers that persist [`mark_pi_session_prompt`] before every prompt
/// write may use this entry point. Existing conservative registrations (v1 or
/// `prompt_attempted:true`) are never reset, nor may the registered path change.
pub fn save_empty_pi_session_record(
    private_state: &Path,
    lab_session: &SessionId,
    native: &NativeSessionId,
    record: &Path,
) -> Result<(), CatalogLaunchError> {
    register_session(private_state, lab_session, native, record, false)
}

fn register_session(
    private_state: &Path,
    lab_session: &SessionId,
    native: &NativeSessionId,
    record: &Path,
    prompt_attempted: bool,
) -> Result<(), CatalogLaunchError> {
    let path = registration_path(private_state, native).ok_or(CatalogLaunchError::InvalidLaunch)?;
    if !normal_absolute(record) {
        return Err(CatalogLaunchError::ResumeRecordUnavailable);
    }
    let registration = Registration {
        format: 2,
        lab_session: lab_session.as_str().into(),
        native_session: native.as_str().into(),
        record: record.into(),
        prompt_attempted: Some(prompt_attempted),
    };
    let unavailable = CatalogLaunchError::PrivateStateUnavailable;
    let bytes = serde_json::to_vec(&registration).map_err(|_| unavailable)?;
    let directory = private_state.join(RECORDS);
    fs::create_dir_all(&directory).map_err(|_| unavailable)?;
    if !fs::symlink_metadata(&directory).is_ok_and(|metadata| metadata.is_dir() && plain(&metadata))
    {
        return Err(unavailable);
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&path) {
        Ok(mut file) => {
            if file
                .write_all(&bytes)
                .and_then(|()| file.sync_all())
                .is_err()
            {
                drop(file);
                // create_new succeeded, so this is this call's own partial file.
                let _ = fs::remove_file(&path);
                return Err(unavailable);
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let previous = read_registration(&path)
                .filter(|previous| previous.matches(lab_session, native))
                .ok_or(unavailable)?;
            if previous.record != record {
                return Err(unavailable);
            }
            if prompt_attempted && previous != registration {
                replace_registration(&path, &previous, &registration)
            } else {
                Ok(())
            }
        }
        Err(_) => Err(unavailable),
    }
}

/// The record registered for exactly this Lab session and native UUID; no
/// other registration or native session is read.
pub fn load_pi_session_record(
    private_state: &Path,
    lab_session: &SessionId,
    native: &NativeSessionId,
) -> Result<PathBuf, CatalogLaunchError> {
    registration_path(private_state, native)
        .and_then(|path| read_registration(&path))
        .filter(|registration| registration.matches(lab_session, native))
        .map(|registration| registration.record)
        .ok_or(CatalogLaunchError::ResumeRecordUnavailable)
}

/// The native filename can change when Pi recreates a proven empty session.
/// Only that path may change; both identities and the old missing path must
/// match the registered launch intent, and no prompt may have been attempted.
pub fn rebind_empty_pi_session_record(
    private_state: &Path,
    lab_session: &SessionId,
    native: &NativeSessionId,
    previous_record: &Path,
    record: &Path,
) -> Result<(), CatalogLaunchError> {
    let path = registration_path(private_state, native).ok_or(CatalogLaunchError::InvalidLaunch)?;
    let unavailable = CatalogLaunchError::PrivateStateUnavailable;
    let previous = read_registration(&path)
        .filter(|registration| {
            registration.matches(lab_session, native)
                && registration.record == previous_record
                && registration.never_prompted()
        })
        .ok_or(unavailable)?;
    if !normal_absolute(record) {
        return Err(CatalogLaunchError::ResumeRecordUnavailable);
    }
    if previous.record == record {
        return Ok(());
    }
    if !matches!(fs::symlink_metadata(previous_record), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(unavailable);
    }
    let mut updated = previous.clone();
    updated.record = record.into();
    replace_registration(&path, &previous, &updated)
}

/// Persisted before a catalog Pi adapter attempts its first prompt write.
/// Failure is a send barrier: the caller must not send the prompt. The marker
/// is monotonic and binds the currently reported path as well as both IDs.
pub fn mark_pi_session_prompt(
    private_state: &Path,
    lab_session: &SessionId,
    native: &NativeSessionId,
    record: &Path,
) -> Result<(), CatalogLaunchError> {
    let path = registration_path(private_state, native).ok_or(CatalogLaunchError::InvalidLaunch)?;
    let previous = read_registration(&path)
        .filter(|registration| {
            registration.matches(lab_session, native) && registration.record == record
        })
        .ok_or(CatalogLaunchError::PrivateStateUnavailable)?;
    if previous.format == 2 && previous.prompt_attempted == Some(true) {
        return Ok(());
    }
    let mut updated = previous.clone();
    updated.format = 2;
    updated.prompt_attempted = Some(true);
    replace_registration(&path, &previous, &updated)
}

/// A synced sibling followed by an atomic rename: no reader observes a
/// partial false-to-true marker or an unregistered replacement path.
fn replace_registration(
    path: &Path,
    previous: &Registration,
    updated: &Registration,
) -> Result<(), CatalogLaunchError> {
    let unavailable = CatalogLaunchError::PrivateStateUnavailable;
    let directory = path.parent().ok_or(unavailable)?;
    if !fs::symlink_metadata(directory).is_ok_and(|metadata| metadata.is_dir() && plain(&metadata))
    {
        return Err(unavailable);
    }
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).map_err(|_| unavailable)?;
    let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let temporary = directory.join(format!(".pi-session-{name}.tmp"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(|_| unavailable)?;
    let result = (|| {
        let bytes = serde_json::to_vec(updated).map_err(|_| unavailable)?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| unavailable)?;
        drop(file);
        if read_registration(path).as_ref() != Some(previous) {
            return Err(unavailable);
        }
        fs::rename(&temporary, path).map_err(|_| unavailable)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn read_registration(path: &Path) -> Option<Registration> {
    if !fs::symlink_metadata(path.parent()?)
        .is_ok_and(|metadata| metadata.is_dir() && plain(&metadata))
    {
        return None;
    }
    serde_json::from_slice(&read_private(path)?).ok()
}

/// A bounded read of a plain (not linked) file.
fn read_private(path: &Path) -> Option<Vec<u8>> {
    if !plain_file(path) {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_PRIVATE_FILE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_PRIVATE_FILE).then_some(bytes)
}

fn plain(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0000_0400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    !metadata.file_type().is_symlink() && !reparse
}

fn plain_file(path: &Path) -> bool {
    normal_absolute(path)
        && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file() && plain(&metadata))
}

fn normal_absolute(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
}

/// The canonical lowercase UUID the Pi driver requires.
fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}
