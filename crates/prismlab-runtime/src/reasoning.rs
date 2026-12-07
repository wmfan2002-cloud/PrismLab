//! Explicit protocol values. Model-specific acceptance remains a native runtime decision.

pub const CODEX_REASONING_EFFORTS: &[&str] = &[
    "none",
    "minimal",
    "low",
    "medium",
    "high",
    "xhigh",
    "max",
    "ultra",
    "persistent",
];
pub const CLAUDE_REASONING_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
// `ultrathink` is a prompt keyword (CLI 2.1.87), not --effort/effortLevel.
// `ultracode` and `fastMode` are separate boolean controls in newer CLIs.
pub const PI_REASONING_EFFORTS: &[&str] =
    &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

pub fn reasoning_efforts(runtime: &str) -> &'static [&'static str] {
    match runtime {
        "codex" => CODEX_REASONING_EFFORTS,
        "claude" => CLAUDE_REASONING_EFFORTS,
        "pi" => PI_REASONING_EFFORTS,
        _ => &[],
    }
}

pub fn valid_reasoning_effort(runtime: &str, effort: Option<&str>) -> bool {
    effort.is_none_or(|value| match runtime {
        // Current Codex accepts a non-empty model-defined effort string (Custom).
        "codex" => !value.is_empty() && valid_dynamic_effort(value),
        "claude" | "pi" => reasoning_efforts(runtime).contains(&value),
        // ACP option values belong to the peer. The catalog/factory checks
        // that this runtime has a setting transport; the handshake checks
        // the selected model's advertised values before accepting input.
        _ => valid_dynamic_effort(value),
    })
}

pub fn valid_dynamic_effort(value: &str) -> bool {
    value.len() <= 128 && !value.chars().any(char::is_control)
}

/// Codex catalogs may contain model-defined effort tokens. Normalize known
/// levels and accept only bounded, single-token custom values; malformed
/// catalog entries are ignored by the caller.
pub fn canonical_codex_effort(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
        return None;
    }
    if value.chars().any(char::is_whitespace) {
        return None;
    }
    if let Some(known) = CODEX_REASONING_EFFORTS
        .iter()
        .find(|known| known.eq_ignore_ascii_case(value))
    {
        return Some((*known).to_owned());
    }
    value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
        .then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_efforts_canonicalize_known_levels_and_bound_custom_tokens() {
        assert_eq!(canonical_codex_effort(" HIGH ").as_deref(), Some("high"));
        for level in CODEX_REASONING_EFFORTS {
            assert_eq!(canonical_codex_effort(level).as_deref(), Some(*level));
        }
        assert_eq!(
            canonical_codex_effort("reasoning-v2").as_deref(),
            Some("reasoning-v2")
        );
        assert_eq!(canonical_codex_effort(""), None);
        assert_eq!(canonical_codex_effort("two words"), None);
        assert_eq!(canonical_codex_effort(&"x".repeat(129)), None);
        assert_eq!(canonical_codex_effort("bad\nvalue"), None);
    }

    #[test]
    fn pi_efforts_include_max_level() {
        assert_eq!(
            PI_REASONING_EFFORTS,
            &["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        );
        assert!(valid_reasoning_effort("pi", Some("max")));
        assert!(valid_reasoning_effort("pi", Some("xhigh")));
        assert!(!valid_reasoning_effort("pi", Some("ultra")));
    }
}
