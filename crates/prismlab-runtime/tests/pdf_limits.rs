use prismlab_runtime::process::{
    PdfHelperLimits, PdfLimitError, ProcessSpec, capture_output, limit_pdf_helper_current_process,
};
use std::{env, path::PathBuf, time::Duration};

fn spec(mode: &str) -> ProcessSpec {
    let executable = env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("pdf_limit_fixture{}", env::consts::EXE_SUFFIX));
    ProcessSpec::new(executable, PathBuf::from(env!("CARGO_MANIFEST_DIR"))).arg(mode)
}

#[test]
fn pdf_limits_invalid_input_never_limits_the_test_process() {
    for limits in [
        PdfHelperLimits {
            memory_bytes: 0,
            cpu_seconds: 1,
        },
        PdfHelperLimits {
            memory_bytes: 512 * 1024 * 1024,
            cpu_seconds: 0,
        },
        PdfHelperLimits {
            memory_bytes: 512 * 1024 * 1024,
            cpu_seconds: 61,
        },
    ] {
        assert_eq!(
            limit_pdf_helper_current_process(limits),
            Err(PdfLimitError::InvalidLimits)
        );
    }
    for error in [
        PdfLimitError::Unsupported,
        PdfLimitError::ConfigureFailed,
        PdfLimitError::AlreadyConfigured,
    ] {
        assert!(!error.to_string().is_empty());
    }
}

#[test]
fn pdf_helper_environment_clear_is_opt_in_and_explicit_overrides_still_work() {
    for clear in [false, true] {
        let mut command = spec("environment").env("PRISMLAB_PDF_PROBE", "synthetic-only");
        if clear {
            command = command.clear_environment();
        }
        let output = capture_output(command, Duration::from_secs(5), 4096).unwrap();
        assert!(output.exit.success);
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["probe"], "synthetic-only");
        assert_eq!(
            value["path_present"],
            !clear && env::var_os("PATH").is_some()
        );
    }
}

#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
#[test]
fn pdf_helper_memory_limit_is_effective_and_reconfiguration_is_refused() {
    let output = capture_output(spec("memory"), Duration::from_secs(5), 4096).unwrap();
    assert!(output.exit.success);
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["allocation_refused"], true);
    let output = capture_output(spec("idempotent"), Duration::from_secs(5), 4096).unwrap();
    assert!(output.exit.success);
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["same"], true);
    assert_eq!(value["different_rejected"], true);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_pdf_helper_limit_configuration_is_idempotent() {
    // Darwin's RLIMIT_AS is not a reliable memory cap. The owning service
    // enforces the same RSS limit from its dedicated process-group sampler.
    let output = capture_output(spec("idempotent"), Duration::from_secs(5), 4096).unwrap();
    assert!(output.exit.success);
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["same"], true);
    assert_eq!(value["different_rejected"], true);
}

#[cfg(any(windows, unix))]
#[test]
fn pdf_helper_cpu_limit_terminates_a_busy_parser_without_wall_timeout() {
    // CPU limits count scheduled processor time. A heavily loaded host may
    // need much longer than one wall-clock second to supply one CPU second.
    let output = capture_output(spec("cpu"), Duration::from_secs(30), 4096).unwrap();
    assert!(!output.exit.success);
    assert!(String::from_utf8_lossy(&output.stdout).contains("\"limits\":true"));
    #[cfg(windows)]
    assert_eq!(output.exit.code, Some(0xC0000044_u32 as i32)); // STATUS_QUOTA_EXCEEDED
}
