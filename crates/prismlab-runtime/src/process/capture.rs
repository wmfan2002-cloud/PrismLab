//! Bounded, non-interactive probes such as an explicitly authorized --version.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureError {
    InvalidLimit,
    TimedOut,
    OutputLimit,
    Read(io::ErrorKind),
    Transport(TransportError),
}

impl CaptureError {
    /// An owned helper still requires closure reconciliation. Other errors
    /// occur before creation or after its bounded cleanup confirmed closure.
    pub fn startup_closure_id(self) -> Option<StartupClosureId> {
        match self {
            Self::Transport(TransportError::StartupClosureUnconfirmed(id)) => Some(id),
            _ => None,
        }
    }
}

impl From<TransportError> for CaptureError {
    fn from(value: TransportError) -> Self {
        Self::Transport(value)
    }
}

pub struct CapturedOutput {
    pub stdout: Vec<u8>,
    pub exit: ProcessExit,
}

impl fmt::Debug for CapturedOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CapturedOutput")
            .field("stdout_bytes", &self.stdout.len())
            .field("exit", &self.exit)
            .finish()
    }
}

/// Both streams of a bounded probe, for a CLI that reports on stderr.
pub struct CapturedStreams {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit: ProcessExit,
}

impl fmt::Debug for CapturedStreams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CapturedStreams")
            .field("stdout_bytes", &self.stdout.len())
            .field("stderr_bytes", &self.stderr.len())
            .field("exit", &self.exit)
            .finish()
    }
}

/// Executes the caller's explicit process capability without stdin. Both streams
/// count toward the byte bound; stderr is drained but never returned. Uses the
/// same hidden Windows Job Object / Unix group as normal managed processes.
/// Successful output and ordinary errors follow confirmed owned closure. An
/// unconfirmed group returns `Transport(StartupClosureUnconfirmed(id))`.
pub fn capture_output(
    spec: ProcessSpec,
    timeout: Duration,
    max_output_bytes: usize,
) -> Result<CapturedOutput, CaptureError> {
    capture(spec, timeout, max_output_bytes, false).map(|streams| CapturedOutput {
        stdout: streams.stdout,
        exit: streams.exit,
    })
}

/// As [`capture_output`], and stderr is returned too. The byte bound still
/// covers both streams together.
pub fn capture_output_and_errors(
    spec: ProcessSpec,
    timeout: Duration,
    max_output_bytes: usize,
) -> Result<CapturedStreams, CaptureError> {
    capture(spec, timeout, max_output_bytes, true)
}

fn capture(
    spec: ProcessSpec,
    timeout: Duration,
    max_output_bytes: usize,
    keep_stderr: bool,
) -> Result<CapturedStreams, CaptureError> {
    let _active = startup::capture_started();
    if timeout.is_zero() || max_output_bytes == 0 {
        return Err(CaptureError::InvalidLimit);
    }
    let limits = ProcessLimits {
        write_queue_capacity: 1,
        event_queue_capacity: 4,
        ..ProcessLimits::default()
    };
    let mut process = ManagedProcess::spawn_capture(spec, limits)?;
    let start = Instant::now();
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let mut bytes = 0_usize;
    let result = loop {
        let exit = match process.try_wait() {
            Ok(exit) => exit,
            Err(error) => break Err(CaptureError::Transport(error)),
        };
        if process.stdout_closed
            && process.stderr_closed
            && let Some(exit) = exit
        {
            break Ok(CapturedStreams {
                stdout: output,
                stderr: errors,
                exit,
            });
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            break Err(CaptureError::TimedOut);
        }
        match process.recv_timeout(remaining.min(WAIT_SLICE)) {
            Ok(TransportEvent::StdoutBytes(chunk)) => {
                let Some(total) = bytes
                    .checked_add(chunk.len())
                    .filter(|total| *total <= max_output_bytes)
                else {
                    break Err(CaptureError::OutputLimit);
                };
                bytes = total;
                output.extend(chunk);
            }
            Ok(TransportEvent::Stderr(chunk)) => {
                let Some(total) = bytes
                    .checked_add(chunk.len())
                    .filter(|total| *total <= max_output_bytes)
                else {
                    break Err(CaptureError::OutputLimit);
                };
                bytes = total;
                if keep_stderr {
                    errors.extend(chunk);
                }
            }
            Ok(TransportEvent::ReadError { kind, .. }) => break Err(CaptureError::Read(kind)),
            Ok(TransportEvent::Stdout(_) | TransportEvent::FrameError(_)) => {
                break Err(CaptureError::Transport(TransportError::InvalidFrame));
            }
            Ok(
                TransportEvent::StreamClosed(_)
                | TransportEvent::WriterClosed
                | TransportEvent::WriteCompleted { .. },
            ) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => thread::sleep(remaining.min(WAIT_SLICE)),
        }
    };
    process
        .close_or_retain()
        .map_err(|id| CaptureError::Transport(TransportError::StartupClosureUnconfirmed(id)))?;
    result
}
