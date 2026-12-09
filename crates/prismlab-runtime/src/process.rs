//! Owned subprocess transport. Pipe writes, native acknowledgements, leader exit
//! and pipe closure are separate facts. This module never launches a runtime on
//! discovery, retries a message, or derives Lab task completion from an exit code.

use std::{
    error::Error,
    ffi::OsString,
    fmt,
    io::{self, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use process_wrap::std::{ChildWrapper, CommandWrap};
use serde_json::Value;

use crate::{FrameError, NdjsonDecoder};

mod capture;
mod lifetime;
mod pdf_limits;
mod pi;
mod resources;
mod startup;
pub use capture::*;
pub use lifetime::*;
pub use pdf_limits::*;
pub use resources::*;
pub use startup::*;

const READ_CHUNK: usize = 4096;
const WAIT_SLICE: Duration = Duration::from_millis(10);

/// Explicit executable and argv, never a concatenated shell command. Environment
/// overrides affect only this child. The caller authorizes their source and use.
#[derive(Clone)]
pub struct ProcessSpec {
    program: PathBuf,
    cwd: PathBuf,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    env_remove: Vec<OsString>,
    clear_env: bool,
    pi_rpc_stdout: bool,
}

impl ProcessSpec {
    pub fn new(program: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            cwd: cwd.into(),
            args: Vec::new(),
            env: Vec::new(),
            env_remove: Vec::new(),
            clear_env: false,
            pi_rpc_stdout: false,
        }
    }

    pub fn arg(mut self, argument: impl Into<OsString>) -> Self {
        self.args.push(argument.into());
        self
    }

    pub fn env(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }

    pub fn env_remove(mut self, name: impl Into<OsString>) -> Self {
        self.env_remove.push(name.into());
        self
    }

    /// Opt-in isolation for fixed helpers. Normal Agent specs continue to
    /// inherit their original environment unless this method is called.
    pub fn clear_environment(mut self) -> Self {
        self.clear_env = true;
        self
    }

    /// Pi repeats every message of a low-level run in `agent_end`. Stream an
    /// oversized aggregate one bounded message at a time, retaining only its
    /// last assistant status. Individual events and messages keep the normal
    /// byte limit; malformed or truncated aggregates still fail closed.
    /// Other processes use unchanged, whole-frame NDJSON decoding by default.
    pub fn pi_rpc_stdout(mut self) -> Self {
        self.pi_rpc_stdout = true;
        self
    }
}

impl fmt::Debug for ProcessSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProcessSpec")
            .field("argument_count", &self.args.len())
            .field("environment_override_count", &self.env.len())
            .finish_non_exhaustive()
    }
}

/// Queue limits bound memory. A slow event consumer applies pipe backpressure,
/// never silently drops output. One write may be active beyond the write queue.
#[derive(Debug, Clone, Copy)]
pub struct ProcessLimits {
    pub max_frame_bytes: usize,
    pub write_queue_capacity: usize,
    /// Capacity of each of the three event queues and of one shutdown batch.
    pub event_queue_capacity: usize,
}

impl Default for ProcessLimits {
    fn default() -> Self {
        Self {
            max_frame_bytes: 1024 * 1024,
            write_queue_capacity: 16,
            event_queue_capacity: 64,
        }
    }
}

/// Diagnostics contain only categories, not command arguments or OS error text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportError {
    InvalidLimit,
    ProgramMustBeAbsolute,
    WorkingDirectoryMustBeAbsolute,
    UnsupportedProgram,
    Spawn(io::ErrorKind),
    WorkerStart(io::ErrorKind),
    PipesUnavailable,
    InputClosed,
    QueueFull,
    InvalidFrame,
    FrameTooLarge,
    SequenceExhausted,
    Control(io::ErrorKind),
    Wait(io::ErrorKind),
    StartupIdentityUnavailable,
    /// The failed launch still owns a group whose closure could not be
    /// confirmed. Keep its admission slot until the retained owner is closed.
    StartupClosureUnconfirmed(StartupClosureId),
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidLimit => "process transport limits must be positive",
            Self::ProgramMustBeAbsolute => "process executable must use an absolute path",
            Self::WorkingDirectoryMustBeAbsolute => "process working directory must be absolute",
            Self::UnsupportedProgram => {
                "process requires a native executable, not an implicit shell wrapper"
            }
            Self::Spawn(_) => "could not start the managed process group",
            Self::WorkerStart(_) => "could not start a process transport worker",
            Self::PipesUnavailable => "managed process did not provide the required pipes",
            Self::InputClosed => "process input is closed",
            Self::QueueFull => "process input queue is full; the message was not queued",
            Self::InvalidFrame => "process input must be a JSON object",
            Self::FrameTooLarge => "process input exceeds the configured frame byte limit",
            Self::SequenceExhausted => "process write sequence is exhausted",
            Self::Control(_) => "managed process termination request failed",
            Self::Wait(_) => "managed process exit observation failed",
            Self::StartupIdentityUnavailable => "could not create a process startup identity",
            Self::StartupClosureUnconfirmed(_) => {
                "failed process startup requires owned closure reconciliation"
            }
        })
    }
}

impl Error for TransportError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WriteId(u64);

impl WriteId {
    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// A complete pipe write is not native delivery or processing. An I/O failure is
/// indeterminate even if no byte count was confirmed; never replay it blindly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    Written {
        bytes: usize,
    },
    NotWritten,
    Indeterminate {
        bytes_confirmed: usize,
        kind: io::ErrorKind,
    },
}

/// Raw payloads require explicit inspection; Debug only reports safe metadata.
#[derive(Clone, PartialEq)]
pub enum TransportEvent {
    Stdout(Value),
    StdoutBytes(Vec<u8>),
    Stderr(Vec<u8>),
    FrameError(FrameError),
    ReadError { stream: Stream, kind: io::ErrorKind },
    StreamClosed(Stream),
    WriteCompleted { id: WriteId, outcome: WriteOutcome },
    WriterClosed,
}

impl fmt::Debug for TransportEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stdout(_) => formatter.write_str("Stdout(<redacted>)"),
            Self::StdoutBytes(bytes) => formatter
                .debug_struct("StdoutBytes")
                .field("bytes", &bytes.len())
                .finish(),
            Self::Stderr(bytes) => formatter
                .debug_struct("Stderr")
                .field("bytes", &bytes.len())
                .finish(),
            Self::FrameError(error) => formatter.debug_tuple("FrameError").field(error).finish(),
            Self::ReadError { stream, kind } => formatter
                .debug_struct("ReadError")
                .field("stream", stream)
                .field("kind", kind)
                .finish(),
            Self::StreamClosed(stream) => {
                formatter.debug_tuple("StreamClosed").field(stream).finish()
            }
            Self::WriteCompleted { id, outcome } => formatter
                .debug_struct("WriteCompleted")
                .field("id", id)
                .field("outcome", outcome)
                .finish(),
            Self::WriterClosed => formatter.write_str("WriterClosed"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessExit {
    pub success: bool,
    pub code: Option<i32>,
}

/// Independent shutdown facts, not a claim that all descendants have exited.
/// A closed stream may also have emitted a ReadError; inspect retained events.
#[derive(Debug)]
pub struct ShutdownReport {
    pub leader_exit: Option<ProcessExit>,
    pub stdout_closed: bool,
    pub stderr_closed: bool,
    pub writer_closed: bool,
    pub timed_out: bool,
    pub batch_limit_reached: bool,
    pub termination_error: Option<io::ErrorKind>,
    pub wait_error: Option<io::ErrorKind>,
    pub events: Vec<TransportEvent>,
}

struct PendingWrite {
    id: WriteId,
    bytes: Vec<u8>,
}

enum StdoutFormat {
    Ndjson,
    PiRpc,
    Raw,
}

/// Owns only the child/group it spawned; never attaches to an external PID.
/// Call `shutdown` and consume its evidence for explicit lifecycle control. Drop
/// requests best-effort termination and releases queues without unbounded waits.
pub struct ManagedProcess {
    child: Box<dyn ChildWrapper>,
    resources: OwnedProcessView,
    input: Option<SyncSender<PendingWrite>>,
    output: Vec<Receiver<TransportEvent>>,
    next_channel: usize,
    cancel: Arc<AtomicBool>,
    accepting: Arc<Mutex<bool>>,
    workers: Vec<JoinHandle<()>>,
    limits: ProcessLimits,
    next_write: u64,
    leader_exit: Option<ProcessExit>,
    stdout_closed: bool,
    stderr_closed: bool,
    writer_closed: bool,
    termination: Option<Result<(), io::ErrorKind>>,
    graceful_deadline: Option<Instant>,
    #[cfg(unix)]
    leader_reaped: bool,
}

impl fmt::Debug for ManagedProcess {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ManagedProcess")
            .field("pid", &self.id())
            .field("leader_exit", &self.leader_exit)
            .field("input_open", &self.input.is_some())
            .field("termination", &self.termination)
            .finish_non_exhaustive()
    }
}

impl ManagedProcess {
    pub fn spawn(spec: ProcessSpec, limits: ProcessLimits) -> Result<Self, TransportError> {
        validate_spec(&spec, limits)?;
        Self::own(
            spawn_child(&spec, Stdio::piped())?,
            limits,
            spec.pi_rpc_stdout,
        )
    }

    /// Takes ownership of an already-created child group and its three pipes.
    fn own(
        child: Box<dyn ChildWrapper>,
        limits: ProcessLimits,
        pi_rpc_stdout: bool,
    ) -> Result<Self, TransportError> {
        Self::own_with_stdout(
            child,
            limits,
            if pi_rpc_stdout {
                StdoutFormat::PiRpc
            } else {
                StdoutFormat::Ndjson
            },
        )
    }

    /// Captures use the same transport ownership and startup cleanup, with raw
    /// stdout and no queued input. Closing the writer gives the peer stdin EOF.
    fn spawn_capture(spec: ProcessSpec, limits: ProcessLimits) -> Result<Self, TransportError> {
        validate_spec(&spec, limits)?;
        let mut owner = Self::own_with_stdout(
            spawn_child(&spec, Stdio::piped())?,
            limits,
            StdoutFormat::Raw,
        )?;
        owner.close_stdin();
        Ok(owner)
    }

    fn own_with_stdout(
        child: Box<dyn ChildWrapper>,
        limits: ProcessLimits,
        stdout_format: StdoutFormat,
    ) -> Result<Self, TransportError> {
        let (input, writes) = mpsc::sync_channel(limits.write_queue_capacity);
        let (stdout_events, stdout_output) = mpsc::sync_channel(limits.event_queue_capacity);
        let (stderr_events, stderr_output) = mpsc::sync_channel(limits.event_queue_capacity);
        let (write_events, write_output) = mpsc::sync_channel(limits.event_queue_capacity);
        // Missing/not-yet-started readers have no outstanding stream. Once a
        // worker starts, its actual closure event is required before release.
        let mut owner = Self::without_transport(child, limits);
        owner.input = Some(input);
        owner.output = vec![stdout_output, stderr_output, write_output];
        let setup = (|| {
            let stdin = owner
                .child
                .stdin()
                .take()
                .ok_or(TransportError::PipesUnavailable)?;
            let stdout = owner
                .child
                .stdout()
                .take()
                .ok_or(TransportError::PipesUnavailable)?;
            let stderr = owner
                .child
                .stderr()
                .take()
                .ok_or(TransportError::PipesUnavailable)?;
            let decoder = if matches!(stdout_format, StdoutFormat::Ndjson) {
                Some(
                    NdjsonDecoder::new(limits.max_frame_bytes)
                        .map_err(|_| TransportError::InvalidLimit)?,
                )
            } else {
                None
            };
            owner.workers.push(spawn_worker(
                "prismlab-stdout",
                move || match stdout_format {
                    StdoutFormat::PiRpc => {
                        pi::read_stream(stdout, limits.max_frame_bytes, stdout_events);
                    }
                    StdoutFormat::Ndjson | StdoutFormat::Raw => {
                        read_stream(stdout, Stream::Stdout, decoder, stdout_events);
                    }
                },
            )?);
            owner.stdout_closed = false;
            owner.workers.push(spawn_worker("prismlab-stderr", move || {
                read_stream(stderr, Stream::Stderr, None, stderr_events);
            })?);
            owner.stderr_closed = false;
            let cancel = owner.cancel.clone();
            let accepting = owner.accepting.clone();
            owner.workers.push(spawn_worker("prismlab-stdin", move || {
                write_stream(stdin, writes, write_events, cancel, accepting);
            })?);
            owner.writer_closed = false;
            Ok(())
        })();
        if let Err(error) = setup {
            return Err(owner.startup_failed(error));
        }
        Ok(owner)
    }

    /// An owned child before transport setup, including a suspended Windows
    /// child whose Job assignment failed. It has no published pipe events.
    fn without_transport(child: Box<dyn ChildWrapper>, limits: ProcessLimits) -> Self {
        let resources = resources::for_child(child.as_ref());
        Self {
            child,
            resources,
            input: None,
            output: Vec::new(),
            next_channel: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            accepting: Arc::new(Mutex::new(true)),
            workers: Vec::new(),
            limits,
            next_write: 1,
            leader_exit: None,
            stdout_closed: true,
            stderr_closed: true,
            writer_closed: true,
            termination: None,
            graceful_deadline: None,
            #[cfg(unix)]
            leader_reaped: false,
        }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Clone only a read capability. No OS resource sampling occurs here.
    pub fn owned_process(&self) -> OwnedProcessView {
        self.resources.clone()
    }

    /// Returns a local queue receipt, not a delivery receipt. QueueFull and all
    /// validation errors leave the write sequence and native process untouched.
    pub fn send_json(&mut self, value: &Value) -> Result<WriteId, TransportError> {
        let input = self.input.as_ref().ok_or(TransportError::InputClosed)?;
        let following = self
            .next_write
            .checked_add(1)
            .ok_or(TransportError::SequenceExhausted)?;
        let bytes = encode_frame(value, self.limits.max_frame_bytes)?;
        let id = WriteId(self.next_write);
        let accepting = self
            .accepting
            .lock()
            .map_err(|_| TransportError::InputClosed)?;
        if !*accepting {
            return Err(TransportError::InputClosed);
        }
        match input.try_send(PendingWrite { id, bytes }) {
            Ok(()) => {
                self.next_write = following;
                Ok(id)
            }
            Err(TrySendError::Full(_)) => Err(TransportError::QueueFull),
            Err(TrySendError::Disconnected(_)) => Err(TransportError::InputClosed),
        }
    }

    /// Graceful input closure: already queued messages are still written in order.
    pub fn close_stdin(&mut self) {
        self.input.take();
    }

    /// Fairly polls three independent bounded queues. Each stream preserves its
    /// own order; stdout, stderr and write receipts have no combined total order.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<TransportEvent, RecvTimeoutError> {
        let event = next_event(&self.output, &mut self.next_channel, timeout)?;
        match &event {
            TransportEvent::StreamClosed(Stream::Stdout) => self.stdout_closed = true,
            TransportEvent::StreamClosed(Stream::Stderr) => self.stderr_closed = true,
            TransportEvent::WriterClosed => self.writer_closed = true,
            _ => {}
        }
        Ok(event)
    }

    /// Observes only the group leader. Windows retains its Job handle; most
    /// Unix targets leave the leader unreaped until group termination, while
    /// Darwin's safe wait path reaps it and relies on surviving group members
    /// to retain the PGID.
    pub fn try_wait(&mut self) -> Result<Option<ProcessExit>, TransportError> {
        #[cfg(unix)]
        {
            self.observe_unix_leader()
        }
        #[cfg(not(unix))]
        {
            if self.leader_exit.is_none() {
                self.leader_exit = self
                    .child
                    .try_wait()
                    .map_err(|error| TransportError::Wait(error.kind()))?
                    .map(|status| ProcessExit {
                        success: status.success(),
                        code: status.code(),
                    });
            }
            if self.leader_exit.is_some() {
                self.resources.ended();
            }
            Ok(self.leader_exit)
        }
    }

    /// Requests group termination without the dependency's unbounded kill/wait.
    /// Queued, not-yet-attempted writes get NotWritten receipts when drained.
    pub fn terminate(&mut self) -> Result<(), TransportError> {
        self.cancel.store(true, Ordering::Release);
        // Terminate before closing input. A peer that exits normally on stdin
        // EOF could otherwise finish in between and report a natural success
        // for a shutdown that this owner forced.
        if self.termination != Some(Ok(())) {
            #[cfg(target_os = "macos")]
            let outcome = match self.child.start_kill() {
                Ok(()) => Ok(()),
                Err(error) if macos_process_group_is_gone(&error, self.leader_reaped) => Ok(()),
                Err(error)
                    if !self.leader_reaped
                        && error.raw_os_error() == Some(nix::errno::Errno::EPERM as i32) =>
                {
                    // On XNU, killing a process group containing only zombie
                    // process(es) can return EPERM. Reap a potentially exited
                    // leader and retry so live descendants are still signalled
                    // and a vanished group resolves via ESRCH.
                    let _ = self.observe_unix_leader();
                    if self.leader_reaped {
                        match self.child.start_kill() {
                            Ok(()) => Ok(()),
                            Err(retry_err)
                                if macos_process_group_is_gone(&retry_err, self.leader_reaped) =>
                            {
                                Ok(())
                            }
                            Err(retry_err) => Err(retry_err.kind()),
                        }
                    } else {
                        Err(error.kind())
                    }
                }
                Err(error) => Err(error.kind()),
            };
            #[cfg(not(target_os = "macos"))]
            let outcome = match self.child.start_kill() {
                Ok(()) => Ok(()),
                Err(error) => Err(error.kind()),
            };
            self.termination = Some(outcome);
        }
        self.close_stdin();
        self.termination.unwrap().map_err(TransportError::Control)
    }

    /// Requests termination, then drains at most `event_queue_capacity` events
    /// while polling exit within the duration. Continue consuming or call again
    /// when `batch_limit_reached`; pending output is retained with backpressure.
    pub fn shutdown(&mut self, timeout: Duration) -> ShutdownReport {
        self.drain_shutdown(timeout, None)
    }

    /// Closes input first so an idle protocol peer can exit normally. Grace is
    /// at most half this call's timeout (one second maximum), then the same
    /// owned-group termination and bounded drain used by `shutdown` applies.
    /// The grace deadline survives output batches; repeated calls cannot keep
    /// an unresponsive peer alive indefinitely. Native exit codes are retained.
    pub fn shutdown_after_input_close(&mut self, timeout: Duration) -> ShutdownReport {
        self.close_stdin();
        let deadline = *self
            .graceful_deadline
            .get_or_insert_with(|| Instant::now() + (timeout / 2).min(Duration::from_secs(1)));
        self.drain_shutdown(timeout, Some(deadline))
    }

    fn drain_shutdown(
        &mut self,
        timeout: Duration,
        grace_until: Option<Instant>,
    ) -> ShutdownReport {
        let start = Instant::now();
        let mut termination_error = None;
        let mut termination_requested = false;
        if grace_until.is_none() {
            termination_error = self.terminate().err().and_then(|error| match error {
                TransportError::Control(kind) => Some(kind),
                _ => None,
            });
            termination_requested = true;
        }
        let mut events = Vec::new();
        let mut wait_error = None;
        let mut timed_out = false;
        let mut batch_limit_reached = false;
        loop {
            if wait_error.is_none()
                && let Err(TransportError::Wait(kind)) = self.try_wait()
            {
                wait_error = Some(kind);
            }
            if !termination_requested
                && (self.leader_exit.is_some()
                    || wait_error.is_some()
                    || grace_until.is_some_and(|deadline| Instant::now() >= deadline))
            {
                // Observe a normal leader exit before closing its owned group.
                // Descendants still require cleanup even if the leader exited.
                termination_error = self.terminate().err().and_then(|error| match error {
                    TransportError::Control(kind) => Some(kind),
                    _ => None,
                });
                termination_requested = true;
                // Most Unix targets retain the leader as the PGID identity
                // anchor until termination. Darwin reaps it on its safe wait
                // path; any surviving descendant still retains the PGID.
                #[cfg(unix)]
                continue;
            }
            if self.stdout_closed
                && self.stderr_closed
                && self.writer_closed
                && (self.leader_exit.is_some() || wait_error.is_some())
            {
                break;
            }
            if events.len() == self.limits.event_queue_capacity {
                batch_limit_reached = true;
                break;
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                timed_out = true;
                break;
            }
            match self.recv_timeout(remaining.min(WAIT_SLICE)) {
                Ok(event) => events.push(event),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    if self.leader_exit.is_some() || wait_error.is_some() {
                        break;
                    }
                    thread::sleep(remaining.min(WAIT_SLICE));
                }
            }
        }
        ShutdownReport {
            leader_exit: self.leader_exit,
            stdout_closed: self.stdout_closed,
            stderr_closed: self.stderr_closed,
            writer_closed: self.writer_closed,
            timed_out,
            batch_limit_reached,
            termination_error,
            wait_error,
            events,
        }
    }

    #[cfg(unix)]
    fn observe_unix_leader(&mut self) -> Result<Option<ProcessExit>, TransportError> {
        #[cfg(target_os = "macos")]
        {
            // nix intentionally does not expose waitid on Darwin. The native
            // process-group wrapper provides a safe wait path and retains the
            // group ID while descendants remain; its first successful wait
            // reaps the leader, so never call the separate PID reaper later.
            if self.leader_exit.is_none()
                && let Some(status) = self
                    .child
                    .try_wait()
                    .map_err(|error| TransportError::Wait(error.kind()))?
            {
                self.leader_exit = Some(ProcessExit {
                    success: status.success(),
                    code: status.code(),
                });
                self.leader_reaped = true;
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            use nix::{
                sys::wait::{Id, WaitPidFlag, WaitStatus, waitid, waitpid},
                unistd::Pid,
            };
            let pid = Pid::from_raw(self.id() as i32);
            let wait_error = |error: nix::errno::Errno| {
                TransportError::Wait(io::Error::from_raw_os_error(error as i32).kind())
            };
            if self.leader_exit.is_none() {
                self.leader_exit = match waitid(
                    Id::Pid(pid),
                    WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT,
                )
                .map_err(wait_error)?
                {
                    WaitStatus::Exited(_, code) => Some(ProcessExit {
                        success: code == 0,
                        code: Some(code),
                    }),
                    WaitStatus::Signaled(..) => Some(ProcessExit {
                        success: false,
                        code: None,
                    }),
                    _ => None,
                };
            }
            if self.leader_exit.is_some() && self.termination == Some(Ok(())) && !self.leader_reaped
            {
                match waitpid(pid, Some(WaitPidFlag::WNOHANG)).map_err(wait_error)? {
                    WaitStatus::Exited(..) | WaitStatus::Signaled(..) => {
                        self.leader_reaped = true;
                    }
                    _ => {}
                }
            }
        }

        if self.leader_exit.is_some() {
            self.resources.ended();
        }
        Ok(self.leader_exit)
    }
}

#[cfg(target_os = "macos")]
fn macos_process_group_is_gone(error: &io::Error, leader_reaped: bool) -> bool {
    leader_reaped && error.raw_os_error() == Some(nix::errno::Errno::ESRCH as i32)
}

fn spawn_child(spec: &ProcessSpec, stdin: Stdio) -> Result<Box<dyn ChildWrapper>, TransportError> {
    startup::prepare_identity()?;
    #[cfg(windows)]
    let (program, shim_args) = startup::unwrap_windows_cmd(
        &spec.program,
        &spec.args,
        &spec.env,
        &spec.env_remove,
        spec.clear_env,
    )?;
    #[cfg(not(windows))]
    let (program, shim_args) = (spec.program.clone(), spec.args.clone());
    let mut command = Command::new(&program);
    if spec.clear_env {
        command.env_clear();
    }
    for name in &spec.env_remove {
        command.env_remove(name);
    }
    command
        .args(&shim_args)
        .current_dir(&spec.cwd)
        .envs(spec.env.iter().cloned())
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut command = CommandWrap::from(command);
    #[cfg(windows)]
    {
        use process_wrap::std::{CreationFlags, JobObject};
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        command
            .wrap(CreationFlags(CREATE_NO_WINDOW))
            .wrap(resources::ResourceJob)
            .wrap(JobObject);
    }
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessGroup::leader());
    #[cfg(windows)]
    return startup::spawn_windows(&mut command);
    // The Unix ProcessGroup hooks only set a native command option and wrap
    // an already-created child; neither has a fallible post-spawn operation.
    #[cfg(not(windows))]
    command
        .spawn()
        .map_err(|error| TransportError::Spawn(error.kind()))
}

impl Drop for ManagedProcess {
    fn drop(&mut self) {
        self.resources.ended();
        self.cancel.store(true, Ordering::Release);
        self.input.take();
        // Release a full event queue before any cleanup so blocked senders wake.
        self.output.clear();
        if self.termination.is_none() {
            let _ = self.child.start_kill();
        }
        #[cfg(unix)]
        if !self.leader_reaped {
            reap_owned_leader(self.id());
        }
        // Never block Drop on a pipe inherited by an unconfirmed descendant.
        for worker in self.workers.drain(..) {
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

/// No group signals are sent from the reaper. The unreaped child itself reserves
/// this PID until waitpid consumes its status, even if the owner has been dropped.
#[cfg(unix)]
fn reap_owned_leader(id: u32) {
    use nix::{
        errno::Errno,
        sys::wait::{WaitPidFlag, WaitStatus, waitpid},
        unistd::Pid,
    };
    let pid = Pid::from_raw(id as i32);
    match waitpid(pid, Some(WaitPidFlag::WNOHANG)) {
        Ok(WaitStatus::Exited(..) | WaitStatus::Signaled(..)) | Err(Errno::ECHILD) => return,
        _ => {}
    }
    let _ = thread::Builder::new()
        .name("prismlab-reaper".into())
        .spawn(move || while let Err(Errno::EINTR) = waitpid(pid, None) {});
}

fn validate_spec(spec: &ProcessSpec, limits: ProcessLimits) -> Result<(), TransportError> {
    if limits.max_frame_bytes == 0
        || limits.write_queue_capacity == 0
        || limits.event_queue_capacity == 0
    {
        return Err(TransportError::InvalidLimit);
    }
    if !spec.program.is_absolute() {
        return Err(TransportError::ProgramMustBeAbsolute);
    }
    if !spec.cwd.is_absolute() {
        return Err(TransportError::WorkingDirectoryMustBeAbsolute);
    }
    #[cfg(windows)]
    if !spec.program.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("exe")
            || extension.eq_ignore_ascii_case("cmd")
            || extension.eq_ignore_ascii_case("bat")
    }) {
        return Err(TransportError::UnsupportedProgram);
    }
    Ok(())
}

fn spawn_worker(
    name: &str,
    work: impl FnOnce() + Send + 'static,
) -> Result<JoinHandle<()>, TransportError> {
    thread::Builder::new()
        .name(name.into())
        .spawn(work)
        .map_err(|error| TransportError::WorkerStart(error.kind()))
}

fn next_event(
    output: &[Receiver<TransportEvent>],
    next: &mut usize,
    timeout: Duration,
) -> Result<TransportEvent, RecvTimeoutError> {
    let start = Instant::now();
    loop {
        let mut connected = false;
        for offset in 0..output.len() {
            let index = (*next + offset) % output.len();
            match output[index].try_recv() {
                Ok(event) => {
                    *next = (index + 1) % output.len();
                    return Ok(event);
                }
                Err(TryRecvError::Empty) => connected = true,
                Err(TryRecvError::Disconnected) => {}
            }
        }
        if !connected {
            return Err(RecvTimeoutError::Disconnected);
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(RecvTimeoutError::Timeout);
        }
        thread::sleep(remaining.min(WAIT_SLICE));
    }
}

fn read_stream(
    mut reader: impl Read,
    stream: Stream,
    mut decoder: Option<NdjsonDecoder>,
    events: SyncSender<TransportEvent>,
) {
    let mut buffer = [0u8; READ_CHUNK];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => {
                if let Some(decoder) = &mut decoder {
                    for frame in decoder.push(&buffer[..length]) {
                        let event = match frame {
                            Ok(value) => TransportEvent::Stdout(value),
                            Err(error) => TransportEvent::FrameError(error),
                        };
                        if events.send(event).is_err() {
                            return;
                        }
                    }
                } else {
                    let bytes = buffer[..length].to_vec();
                    let event = match stream {
                        Stream::Stdout => TransportEvent::StdoutBytes(bytes),
                        Stream::Stderr => TransportEvent::Stderr(bytes),
                    };
                    if events.send(event).is_err() {
                        return;
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                if events
                    .send(TransportEvent::ReadError {
                        stream,
                        kind: error.kind(),
                    })
                    .is_err()
                {
                    return;
                }
                break;
            }
        }
    }
    if let Some(decoder) = &mut decoder
        && let Err(error) = decoder.finish()
        && events.send(TransportEvent::FrameError(error)).is_err()
    {
        return;
    }
    let _ = events.send(TransportEvent::StreamClosed(stream));
}

fn write_stream(
    mut writer: impl Write,
    writes: Receiver<PendingWrite>,
    events: SyncSender<TransportEvent>,
    cancel: Arc<AtomicBool>,
    accepting: Arc<Mutex<bool>>,
) {
    while let Ok(write) = writes.recv() {
        let outcome = write_frame(&mut writer, &write.bytes, &cancel);
        if matches!(outcome, WriteOutcome::Indeterminate { .. })
            && let Ok(mut accepting) = accepting.lock()
        {
            *accepting = false;
        }
        if events
            .send(TransportEvent::WriteCompleted {
                id: write.id,
                outcome,
            })
            .is_err()
        {
            return;
        }
        if matches!(outcome, WriteOutcome::Indeterminate { .. }) {
            // A partial frame poisons this input stream. Never append another
            // queued JSON object to its unknown prefix or retry the same bytes.
            for write in writes.try_iter() {
                if events
                    .send(TransportEvent::WriteCompleted {
                        id: write.id,
                        outcome: WriteOutcome::NotWritten,
                    })
                    .is_err()
                {
                    return;
                }
            }
            break;
        }
    }
    drop(writer);
    let _ = events.send(TransportEvent::WriterClosed);
}

fn write_frame(writer: &mut impl Write, bytes: &[u8], cancel: &AtomicBool) -> WriteOutcome {
    let mut written = 0;
    while written < bytes.len() {
        if cancel.load(Ordering::Acquire) {
            return if written == 0 {
                WriteOutcome::NotWritten
            } else {
                WriteOutcome::Indeterminate {
                    bytes_confirmed: written,
                    kind: io::ErrorKind::Interrupted,
                }
            };
        }
        match writer.write(&bytes[written..]) {
            Ok(0) => {
                return WriteOutcome::Indeterminate {
                    bytes_confirmed: written,
                    kind: io::ErrorKind::WriteZero,
                };
            }
            Ok(length) => written += length,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return WriteOutcome::Indeterminate {
                    bytes_confirmed: written,
                    kind: error.kind(),
                };
            }
        }
    }
    match writer.flush() {
        Ok(()) => WriteOutcome::Written { bytes: written },
        Err(error) => WriteOutcome::Indeterminate {
            bytes_confirmed: written,
            kind: error.kind(),
        },
    }
}

struct FrameBuffer {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for FrameBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode_frame(value: &Value, limit: usize) -> Result<Vec<u8>, TransportError> {
    if !value.is_object() {
        return Err(TransportError::InvalidFrame);
    }
    let mut buffer = FrameBuffer {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut buffer, value).map_err(|_| TransportError::FrameTooLarge)?;
    buffer.bytes.push(b'\n');
    Ok(buffer.bytes)
}

#[cfg(test)]
#[path = "tests/process.rs"]
mod tests;
