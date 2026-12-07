//! Failed startup keeps its owned child until closure is positively observed.
//! No native session is resumed and no external PID can be attached here.

use std::{
    collections::BTreeMap,
    ops::Bound::{Excluded, Unbounded},
    sync::{OnceLock, TryLockError, atomic::AtomicU64},
};
#[cfg(windows)]
use std::{
    ffi::OsString,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use super::*;

const STARTUP_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const REGISTRY_RECONCILE_BUDGET: Duration = Duration::from_millis(5);
#[cfg(windows)]
const WINDOWS_SHIM_MAX_BYTES: u64 = 16 * 1024;

/// Resolve only a directly recognizable npm-family shim command. Batch files
/// are data here: their syntax is never passed to cmd.exe or evaluated.
#[cfg(windows)]
pub(super) fn unwrap_windows_cmd(
    program: &Path,
    args: &[OsString],
    overrides: &[(OsString, OsString)],
    removed: &[OsString],
    clear_env: bool,
) -> Result<(PathBuf, Vec<OsString>), TransportError> {
    let extension = program.extension();
    if !extension
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        return Ok((program.to_owned(), args.to_vec()));
    }
    let file = File::open(program).map_err(|error| TransportError::Spawn(error.kind()))?;
    let mut bytes = Vec::new();
    file.take(WINDOWS_SHIM_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| TransportError::Spawn(error.kind()))?;
    if bytes.len() as u64 > WINDOWS_SHIM_MAX_BYTES {
        return Err(TransportError::UnsupportedProgram);
    }
    let body = std::str::from_utf8(&bytes).map_err(|_| TransportError::UnsupportedProgram)?;
    let body = body.strip_prefix('\u{feff}').unwrap_or(body);
    let executable =
        parse_windows_shim_command(program, body).ok_or(TransportError::UnsupportedProgram)?;
    let (target, fixed_args, uses_node) = executable;
    let path_override = overrides
        .iter()
        .rev()
        .find(|(name, _)| name.to_string_lossy().eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| value.clone());
    let path_value = path_override.or_else(|| {
        let is_removed = |name: &OsString| name.to_string_lossy().eq_ignore_ascii_case("PATH");
        (!clear_env && !removed.iter().any(is_removed))
            .then(|| std::env::var_os("PATH"))
            .flatten()
    });
    let target = if uses_node && !target.is_file() {
        resolve_node_on_path(path_value.as_deref()).ok_or(TransportError::UnsupportedProgram)?
    } else {
        target
    };
    if !target.is_file()
        || !target
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return Err(TransportError::UnsupportedProgram);
    }
    let mut resolved_args = fixed_args;
    resolved_args.extend(args.iter().cloned());
    Ok((target, resolved_args))
}

#[cfg(windows)]
fn resolve_node_on_path(path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?)
        .map(|directory| directory.join("node.exe"))
        .find(|candidate| candidate.is_file())
}

#[cfg(windows)]
fn parse_windows_shim_command(shim: &Path, body: &str) -> Option<(PathBuf, Vec<OsString>, bool)> {
    let directory = shim.parent()?;
    let mut program_variable = None;
    for line in body.lines() {
        let line = line.trim();
        let line = line.strip_prefix('@').unwrap_or(line);
        let Some(line) = line
            .get(..4)
            .filter(|prefix| prefix.eq_ignore_ascii_case("SET "))
            .map(|_| &line[4..])
        else {
            continue;
        };
        let assignment = line.trim().trim_matches('"');
        if let Some((name, value)) = assignment.split_once('=')
            && name.trim().eq_ignore_ascii_case("_prog")
        {
            program_variable = Some(value.trim().trim_matches('"').to_owned());
            break;
        }
    }

    for line in body.lines() {
        let line = line.trim_start();
        let line = line.strip_prefix('@').unwrap_or(line).trim_start();
        if is_batch_comment(line) {
            continue;
        }
        let Some(command) = last_batch_command(line) else {
            continue;
        };
        let command = command.strip_prefix('@').unwrap_or(command).trim_start();
        let Some(tokens) = split_batch_tokens(command) else {
            continue;
        };
        if tokens.len() < 2 || tokens.len() > 64 || tokens.last().map(String::as_str) != Some("%*")
        {
            continue;
        }
        let head = 0;
        let Some(raw_program) = tokens.get(head) else {
            continue;
        };
        let raw_program = if raw_program.eq_ignore_ascii_case("%_prog%") {
            program_variable.as_deref()?
        } else {
            raw_program
        };
        let program_is_node = raw_program.eq_ignore_ascii_case("node")
            || raw_program.eq_ignore_ascii_case("node.exe")
            || raw_program.to_ascii_lowercase().ends_with("\\node.exe");
        if program_is_node {
            let script_index = (head + 1..tokens.len() - 1).find(|index| {
                let token = &tokens[*index];
                [".js", ".cjs", ".mjs"]
                    .iter()
                    .any(|suffix| token.to_ascii_lowercase().ends_with(suffix))
            });
            let Some(script_index) = script_index else {
                continue;
            };
            let node = if raw_program.eq_ignore_ascii_case("node") {
                directory.join("node.exe")
            } else {
                expand_shim_path(raw_program, directory)?
            };
            let script = expand_shim_path(&tokens[script_index], directory)?;
            let mut fixed_args = tokens[head + 1..script_index]
                .iter()
                .map(OsString::from)
                .collect::<Vec<_>>();
            fixed_args.push(script.into_os_string());
            fixed_args.extend(
                tokens[script_index + 1..tokens.len() - 1]
                    .iter()
                    .map(OsString::from),
            );
            return Some((node, fixed_args, true));
        }
        if raw_program.to_ascii_lowercase().ends_with(".exe") {
            let target = expand_shim_path(raw_program, directory)?;
            let normalized_dir: PathBuf = directory.components().collect();
            if is_disallowed_shim_target(&target) || !target.starts_with(&normalized_dir) {
                continue;
            }
            let fixed_args = tokens[head + 1..tokens.len() - 1]
                .iter()
                .map(OsString::from)
                .collect();
            return Some((target, fixed_args, false));
        }
    }
    None
}

#[cfg(windows)]
fn is_disallowed_shim_target(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return true;
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "mshta.exe"
            | "bash.exe"
            | "sh.exe"
            | "wsl.exe"
            | "rundll32.exe"
            | "regsvr32.exe"
            | "conhost.exe"
            | "wt.exe"
            | "explorer.exe"
    )
}

#[cfg(windows)]
fn is_batch_comment(line: &str) -> bool {
    if line.starts_with("::") {
        return true;
    }
    let Some(prefix) = line.get(..3) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case("REM") {
        return false;
    }
    line.get(3..)
        .and_then(|tail| tail.chars().next())
        .is_none_or(|next| {
            next.is_whitespace()
                || matches!(
                    next,
                    ';' | ','
                        | '='
                        | '('
                        | ')'
                        | '.'
                        | '/'
                        | ':'
                        | '&'
                        | '|'
                        | '<'
                        | '>'
                        | '^'
                        | '\\'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '%'
                        | '!'
                )
        })
}

#[cfg(windows)]
fn last_batch_command(line: &str) -> Option<&str> {
    let mut quoted = false;
    let mut last = 0;
    for (index, character) in line.char_indices() {
        match character {
            '"' => quoted = !quoted,
            '&' if !quoted => last = index + character.len_utf8(),
            _ => {}
        }
    }
    let command = line[last..].trim();
    (!command.is_empty()).then_some(command)
}

#[cfg(windows)]
fn split_batch_tokens(command: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut quoted = false;
    for character in command.chars() {
        match character {
            '"' => quoted = !quoted,
            value if value.is_whitespace() && !quoted => {
                if !token.is_empty() {
                    tokens.push(std::mem::take(&mut token));
                }
            }
            '&' | '|' | '<' | '>' | '^' if !quoted => return None,
            _ => token.push(character),
        }
    }
    if quoted {
        return None;
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    Some(tokens)
}

#[cfg(windows)]
fn expand_shim_path(value: &str, directory: &Path) -> Option<PathBuf> {
    let dir = directory.to_str()?;
    let dir = if dir.ends_with('\\') || dir.ends_with('/') {
        dir.to_owned()
    } else {
        format!("{dir}\\")
    };
    let mut expanded = value.to_owned();
    for (needle, replacement) in [("%~dp0", &dir), ("%dp0%", &dir)] {
        let mut start = 0;
        while let Some(relative) = expanded[start..].to_ascii_lowercase().find(needle) {
            let index = start + relative;
            expanded.replace_range(index..index + needle.len(), replacement);
            start = index + replacement.len();
        }
    }
    if expanded.contains('%') || expanded.chars().any(char::is_control) {
        return None;
    }
    let path = PathBuf::from(expanded);
    let resolved = if path.is_absolute() {
        path
    } else {
        directory.join(path)
    };
    Some(resolved.components().collect())
}

/// Opaque process-local identity of an owner retained after failed startup.
/// It is independent of the operating system PID and cannot attach a process.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct StartupClosureId(u64);

impl StartupClosureId {
    pub fn get(self) -> u64 {
        self.0
    }
}

/// Closure evidence without protocol output, arguments, environment or keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupClosureReport {
    pub closure_id: StartupClosureId,
    pub complete: bool,
    pub leader_exit: Option<ProcessExit>,
    pub termination_error: Option<io::ErrorKind>,
    pub wait_error: Option<io::ErrorKind>,
    pub timed_out: bool,
}

/// Live captures keep exclusive control of their processes. Pending closures
/// have handed that control to the registry. A single snapshot covers both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupClosureInventory {
    pub active_captures: usize,
    pub pending_closures: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupClosureError {
    /// A missing owner is not proof of closure, including after service restart.
    NotRegistered,
}

impl fmt::Display for StartupClosureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("failed startup owner is not registered in this service process")
    }
}

impl Error for StartupClosureError {}

type RetainedOwner = Arc<Mutex<ManagedProcess>>;
#[derive(Default)]
struct StartupRegistry {
    pending: BTreeMap<StartupClosureId, RetainedOwner>,
    closed: BTreeMap<StartupClosureId, StartupClosureReport>,
    cursor: Option<StartupClosureId>,
    active_captures: usize,
}

static RETAINED: OnceLock<Mutex<StartupRegistry>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Seed before any child is created. A new service cannot accidentally reuse a
/// retained closure ID from the preceding process's recovery records.
pub(super) fn prepare_identity() -> Result<(), TransportError> {
    if NEXT_ID.load(Ordering::Acquire) == 0 {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|_| TransportError::StartupIdentityUnavailable)?;
        let seed = u64::from_ne_bytes(bytes).max(1);
        let _ = NEXT_ID.compare_exchange(0, seed, Ordering::AcqRel, Ordering::Acquire);
    }
    Ok(())
}

fn retained() -> &'static Mutex<StartupRegistry> {
    RETAINED.get_or_init(|| Mutex::new(StartupRegistry::default()))
}

pub fn startup_closure_inventory() -> StartupClosureInventory {
    let registry = retained().lock().unwrap_or_else(|error| error.into_inner());
    StartupClosureInventory {
        active_captures: registry.active_captures,
        pending_closures: registry.pending.len(),
    }
}

/// Count from capture entry through confirmed cleanup or registered handoff.
/// Registration precedes the decrement, so exit inventory has no empty gap.
pub(super) struct ActiveCapture;

pub(super) fn capture_started() -> ActiveCapture {
    retained()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .active_captures += 1;
    ActiveCapture
}

impl Drop for ActiveCapture {
    fn drop(&mut self) {
        retained()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .active_captures -= 1;
    }
}

fn record_closed(
    registry: &mut StartupRegistry,
    id: StartupClosureId,
    owner: &RetainedOwner,
    report: StartupClosureReport,
) {
    if report.complete
        && registry
            .pending
            .get(&id)
            .is_some_and(|current| Arc::ptr_eq(current, owner))
    {
        registry.pending.remove(&id);
        // Keep a receipt for every exposed ID closed in this service. Another
        // consumer can finish the owner without stranding its original lease.
        registry.closed.insert(id, report);
    }
}

/// Continue terminating/draining only a failed launch that this process still
/// owns. Complete receipts are idempotent for this service's registered IDs;
/// the caller keeps the admission slot while `complete` is false.
pub fn reconcile_startup_closure(
    id: StartupClosureId,
    timeout: Duration,
) -> Result<StartupClosureReport, StartupClosureError> {
    let start = Instant::now();
    let owner = {
        let registry = retained().lock().unwrap_or_else(|error| error.into_inner());
        if let Some(report) = registry.closed.get(&id) {
            return Ok(*report);
        }
        registry
            .pending
            .get(&id)
            .cloned()
            .ok_or(StartupClosureError::NotRegistered)?
    };
    let report = loop {
        let mut process = match owner.try_lock() {
            Ok(process) => process,
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
            Err(TryLockError::WouldBlock) => {
                let remaining = timeout.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    return Ok(StartupClosureReport {
                        closure_id: id,
                        complete: false,
                        leader_exit: None,
                        termination_error: None,
                        wait_error: None,
                        timed_out: true,
                    });
                }
                thread::sleep(remaining.min(WAIT_SLICE));
                continue;
            }
        };
        break process.close_failed_start(id, timeout.saturating_sub(start.elapsed()));
    };
    if report.complete {
        let mut registry = retained().lock().unwrap_or_else(|error| error.into_inner());
        record_closed(&mut registry, id, &owner, report);
    }
    Ok(report)
}

/// Reconcile one pending owner per call, rotating across the entire registry.
/// Selection, lock acquisition and drain share a five-millisecond budget.
/// Busy locks or an empty registry return None; live captures stay exclusive.
pub fn reconcile_pending_startup_closures() -> Option<StartupClosureReport> {
    let start = Instant::now();
    let (id, owner) = {
        let mut registry = match retained().try_lock() {
            Ok(registry) => registry,
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        let next = registry
            .cursor
            .and_then(|cursor| registry.pending.range((Excluded(cursor), Unbounded)).next())
            .or_else(|| registry.pending.first_key_value())
            .map(|(id, owner)| (*id, owner.clone()))?;
        registry.cursor = Some(next.0);
        next
    };
    let report = {
        let mut process = match owner.try_lock() {
            Ok(process) => process,
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        let remaining = REGISTRY_RECONCILE_BUDGET.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return None;
        }
        process.close_failed_start(id, remaining)
    };
    if report.complete {
        match retained().try_lock() {
            Ok(mut registry) => record_closed(&mut registry, id, &owner, report),
            Err(TryLockError::Poisoned(error)) => {
                record_closed(&mut error.into_inner(), id, &owner, report)
            }
            // The owner remains pending and closed; a later pass publishes its
            // receipt rather than blocking this call on registry contention.
            Err(TryLockError::WouldBlock) => {}
        }
    }
    Some(report)
}

impl ManagedProcess {
    /// Call only when startup has failed after this child was created. An
    /// ordinary returned error guarantees closure; the typed unconfirmed error
    /// retains the owner for `reconcile_startup_closure` instead of dropping it.
    pub fn startup_failed(self, cause: TransportError) -> TransportError {
        match self.close_or_retain() {
            Ok(()) => cause,
            Err(id) => TransportError::StartupClosureUnconfirmed(id),
        }
    }

    /// Close a failed startup or a finished capture before returning to its
    /// caller. Unconfirmed closure keeps the original group owner registered.
    pub(super) fn close_or_retain(mut self) -> Result<(), StartupClosureId> {
        let id = StartupClosureId(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let report = self.close_failed_start(id, STARTUP_CLOSE_TIMEOUT);
        if report.complete {
            return Ok(());
        }
        retained()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .pending
            .insert(id, Arc::new(Mutex::new(self)));
        Err(id)
    }

    fn close_failed_start(
        &mut self,
        id: StartupClosureId,
        timeout: Duration,
    ) -> StartupClosureReport {
        let start = Instant::now();
        loop {
            let report = self.shutdown(timeout.saturating_sub(start.elapsed()));
            let complete = report.leader_exit.is_some()
                && report.stdout_closed
                && report.stderr_closed
                && report.writer_closed
                && report.termination_error.is_none()
                && report.wait_error.is_none();
            if complete || !report.batch_limit_reached || start.elapsed() >= timeout {
                return StartupClosureReport {
                    closure_id: id,
                    complete,
                    leader_exit: report.leader_exit,
                    termination_error: report.termination_error,
                    wait_error: report.wait_error,
                    timed_out: !complete && (report.timed_out || start.elapsed() >= timeout),
                };
            }
            // Discard only unpublished failed-start output; freeing each batch
            // lets readers and write receipts reach their closure events.
        }
    }
}

/// JobObject's wrap-child failure otherwise consumes the native Child and may
/// wait without a deadline. A shared, bounded native control owner survives
/// that failure. All configured wrappers have empty post_spawn hooks, so their
/// documented spawn_with_child path preserves the same normal launch behavior.
#[cfg(windows)]
pub(super) fn spawn_windows(
    command: &mut CommandWrap,
) -> Result<Box<dyn ChildWrapper>, TransportError> {
    use std::{
        os::windows::io::{AsHandle, OwnedHandle},
        process::{Child, ChildStderr, ChildStdin, ChildStdout, ExitStatus},
    };

    struct StartupChild {
        native: Arc<Mutex<Option<Child>>>,
        id: u32,
        handle: OwnedHandle,
        stdin: Option<ChildStdin>,
        stdout: Option<ChildStdout>,
        stderr: Option<ChildStderr>,
    }

    impl fmt::Debug for StartupChild {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("StartupChild")
                .field("id", &self.id)
                .finish_non_exhaustive()
        }
    }

    impl ChildWrapper for StartupChild {
        fn inner(&self) -> &dyn ChildWrapper {
            self
        }
        fn inner_mut(&mut self) -> &mut dyn ChildWrapper {
            self
        }
        fn into_inner(self: Box<Self>) -> Box<dyn ChildWrapper> {
            self
        }
        fn id(&self) -> u32 {
            self.id
        }
        fn stdin(&mut self) -> &mut Option<ChildStdin> {
            &mut self.stdin
        }
        fn stdout(&mut self) -> &mut Option<ChildStdout> {
            &mut self.stdout
        }
        fn stderr(&mut self) -> &mut Option<ChildStderr> {
            &mut self.stderr
        }
        fn process_handle(&self) -> Option<std::os::windows::io::BorrowedHandle<'_>> {
            Some(self.handle.as_handle())
        }
        fn start_kill(&mut self) -> io::Result<()> {
            self.native
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_mut()
                .ok_or(io::ErrorKind::BrokenPipe)?
                .kill()
        }
        fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            self.native
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_mut()
                .ok_or(io::ErrorKind::BrokenPipe)?
                .try_wait()
        }
        fn wait(&mut self) -> io::Result<ExitStatus> {
            let start = Instant::now();
            loop {
                if let Some(status) = self.try_wait()? {
                    return Ok(status);
                }
                if start.elapsed() >= STARTUP_CLOSE_TIMEOUT {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                thread::sleep(WAIT_SLICE);
            }
        }
    }

    let native = Arc::new(Mutex::new(None::<Child>));
    let retained_native = native.clone();
    let result = command.spawn_with_child(move |command| {
        let mut slot = native.lock().unwrap_or_else(|error| error.into_inner());
        *slot = Some(command.spawn()?);
        let child = slot.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        let wrapper = StartupChild {
            id: child.id(),
            handle: child.as_handle().try_clone_to_owned()?,
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            native: native.clone(),
        };
        Ok(Box::new(wrapper))
    });
    match result {
        Ok(child) => Ok(child),
        Err(error) => {
            let native = retained_native
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            let cause = TransportError::Spawn(error.kind());
            match native {
                // No native Child was ever returned by Command::spawn.
                None => Err(cause),
                Some(child) => Err(ManagedProcess::without_transport(
                    Box::new(child),
                    ProcessLimits::default(),
                )
                .startup_failed(cause)),
            }
        }
    }
}
