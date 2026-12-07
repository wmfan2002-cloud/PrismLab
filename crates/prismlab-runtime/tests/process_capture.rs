//! Real local pipes with synthetic peers; no models or native user configuration.
use prismlab_runtime::process::{CaptureError, ProcessSpec, capture_output};
use std::{
    env,
    path::PathBuf,
    time::{Duration, Instant},
};

fn spec(mode: &str) -> ProcessSpec {
    let executable = env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("process_fixture{}", env::consts::EXE_SUFFIX));
    ProcessSpec::new(executable, PathBuf::from(env!("CARGO_MANIFEST_DIR"))).arg(mode)
}

#[test]
fn captures_plain_output_and_retains_nonzero_exit_without_stderr() {
    let result = capture_output(spec("exit"), Duration::from_secs(5), 4096).unwrap();
    assert!(!result.exit.success);
    assert_eq!(result.exit.code, Some(23));
    assert!(String::from_utf8_lossy(&result.stdout).contains("exiting"));
    assert!(!String::from_utf8_lossy(&result.stdout).contains("synthetic nonzero"));
    assert!(!format!("{result:?}").contains("exiting"));
}

#[test]
fn capture_timeout_and_stderr_limit_are_bounded() {
    for (mode, timeout, bytes, expected) in [
        (
            "idle",
            Duration::from_millis(150),
            4096,
            CaptureError::TimedOut,
        ),
        (
            "exit-leaving-descendant",
            Duration::from_millis(150),
            4096,
            CaptureError::TimedOut,
        ),
        (
            "flood-stderr",
            Duration::from_secs(5),
            1024,
            CaptureError::OutputLimit,
        ),
    ] {
        let start = Instant::now();
        assert_eq!(
            capture_output(spec(mode), timeout, bytes).unwrap_err(),
            expected
        );
        assert!(start.elapsed() < Duration::from_secs(3));
    }
    assert_eq!(
        capture_output(spec("idle"), Duration::ZERO, 4096).unwrap_err(),
        CaptureError::InvalidLimit
    );
    assert_eq!(
        capture_output(spec("idle"), Duration::from_secs(1), 0).unwrap_err(),
        CaptureError::InvalidLimit
    );
}
