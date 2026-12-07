use super::native_cli_path;
use std::path::{Path, PathBuf};

#[test]
fn controlled_claude_requires_observed_supported_version_not_metadata() {
    use super::control::verified_claude_version;
    for version in [
        None,
        Some("2.1.296"),
        Some("2.1.296 package metadata"),
        Some("codex-cli 0.163.0"),
        Some("2.1.295 (Claude Code)"),
        Some("2.1.296-beta (Claude Code)"),
        Some("2.1.296\n1.0.0 (Claude Code)"),
    ] {
        assert!(!verified_claude_version(version), "{version:?}");
    }
    for version in [
        "2.1.296 (Claude Code)",
        "2.1.297 (Claude Code)",
        "3.0.0 (Claude Code)",
    ] {
        assert!(verified_claude_version(Some(version)));
    }
}

#[test]
fn a_policy_lookup_that_runs_out_of_time_is_not_reported_as_a_present_policy() {
    use super::NativeProfileError;
    use super::control::policy_lookup_verdict;
    use prismlab_runtime::process::{CaptureError, CapturedOutput, ProcessExit};
    let exited = |code: i32| -> Result<CapturedOutput, CaptureError> {
        Ok(CapturedOutput {
            stdout: vec![],
            exit: ProcessExit {
                success: code == 0,
                code: Some(code),
            },
        })
    };
    assert_eq!(policy_lookup_verdict(exited(0)), Ok(()));
    // 42: a policy key exists; 43: the lookup itself failed; others: unknown.
    for code in [42, 43, 1] {
        assert_eq!(
            policy_lookup_verdict(exited(code)),
            Err(NativeProfileError::ControlPolicyNotSupported)
        );
    }
    assert_eq!(
        policy_lookup_verdict(Err(CaptureError::TimedOut)),
        Err(NativeProfileError::ControlPolicyCheckTimedOut)
    );
    for error in [
        CaptureError::OutputLimit,
        CaptureError::InvalidLimit,
        CaptureError::Read(std::io::ErrorKind::BrokenPipe),
    ] {
        assert_eq!(
            policy_lookup_verdict(Err(error)),
            Err(NativeProfileError::ControlPolicyNotSupported)
        );
    }
}

#[test]
fn bare_authentication_excludes_oauth_and_respects_explicit_disabled_environment() {
    use super::control::has_authentication;
    use serde_json::{Map, json};
    let none = Map::new();
    assert!(!has_authentication(&none, None, |_| false));
    assert!(has_authentication(
        &none,
        Some(&json!("approved-helper")),
        |_| false
    ));
    assert!(has_authentication(&none, None, |name| name == "ANTHROPIC_API_KEY"));
    for (key, value, expected) in [
        ("CLAUDE_CODE_OAUTH_TOKEN", "synthetic", false),
        ("ANTHROPIC_API_KEY", "synthetic", true),
        ("ANTHROPIC_AUTH_TOKEN", "synthetic", true),
        ("CLAUDE_CODE_USE_BEDROCK", "1", true),
        ("CLAUDE_CODE_USE_VERTEX", "false", false),
    ] {
        let env = Map::from_iter([(key.into(), json!(value))]);
        assert_eq!(has_authentication(&env, None, |_| false), expected);
    }
    let env = Map::from_iter([("ANTHROPIC_API_KEY".into(), json!(""))]);
    assert!(!has_authentication(&env, None, |name| name == "ANTHROPIC_API_KEY"));
}

#[test]
fn fine_does_not_assume_direct_anthropic_or_ambiguous_endpoints_lack_managed_policy() {
    use super::control::permits_remote_managed_settings;
    use serde_json::json;
    for (base, permits) in [
        ("https://api.anthropic.com", true),
        ("https://API.ANTHROPIC.COM:443/v1", true),
        ("http://api.anthropic.com:8443", true),
        ("https://api.anthropic.com.", true),
        ("https://account@api.anthropic.com", true),
        ("", true),
        ("not-a-url", true),
        ("http://127.0.0.1:4567", false),
        ("http://[::1]:4567/v1", false),
        ("https://CUSTOM.invalid:443/api/v1", false),
        ("https://selected-provider.invalid/v1", false),
        ("https://", true),
        ("https://api.anthropic.com:", true),
        ("https://custom.invalid:", true),
        ("https://custom.invalid:65536", true),
        ("https://custom.invalid:+443", true),
        ("https://custom.invalid:0", true),
        ("http://[invalid]/v1", true),
        ("http://[::1]extra/v1", true),
        ("http://256.256.256.256", true),
        ("http://2130706433", true),
        ("https://.custom.invalid", true),
        ("https://custom..invalid", true),
        ("https://custom.invalid..", true),
        ("https://custom.invalid\\@api.anthropic.com", true),
        ("https://custom.invalid/%2e%2e", true),
        ("https://custom.invalid?redirect=api.anthropic.com", true),
        ("https://custom.invalid/#fragment", true),
        ("https://custom.invalid/\npath", true),
        ("https://account@custom.invalid", true),
        ("http://0x7f000001", true),
        ("https://例子.invalid", true),
    ] {
        let settings = json!({"env":{"ANTHROPIC_BASE_URL":base,"CLAUDE_CODE_USE_BEDROCK":"0",
            "CLAUDE_CODE_USE_VERTEX":"0","CLAUDE_CODE_USE_FOUNDRY":"0"}});
        assert_eq!(
            permits_remote_managed_settings(&settings),
            permits,
            "{base}"
        );
    }
    assert!(!permits_remote_managed_settings(
        &json!({"env":{"CLAUDE_CODE_USE_BEDROCK":"1"}})
    ));
}

#[cfg(windows)]
#[test]
fn native_cli_spelling_preserves_drive_unc_and_ordinary_paths() {
    for (source, expected) in [
        (r"\\?\C:\Lab files\中文\tmp", r"C:\Lab files\中文\tmp"),
        (
            r"\\?\UNC\server\share\Lab files\tmp",
            r"\\server\share\Lab files\tmp",
        ),
        (r"C:\Lab files\tmp", r"C:\Lab files\tmp"),
        (
            r"\\server\share\Lab files\tmp",
            r"\\server\share\Lab files\tmp",
        ),
        (r"relative\file", r"relative\file"),
    ] {
        assert_eq!(native_cli_path(Path::new(source)), PathBuf::from(expected));
    }
}

#[cfg(not(windows))]
#[test]
fn native_cli_spelling_does_not_rewrite_non_windows_paths() {
    for path in ["/tmp/Lab files/中文", "relative/path", r"C:\native\path"] {
        assert_eq!(native_cli_path(Path::new(path)), PathBuf::from(path));
    }
}
