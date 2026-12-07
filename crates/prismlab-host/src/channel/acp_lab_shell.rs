//! Lab-written guidance for ACP Agents that reach the Lab tools by running the
//! bundled bridge executable as a shell command (`lab_tools: shell_cli`). It
//! names environment variables only. Full guidance starts each channel;
//! later turns get a reminder instead of a globally installed skill.

pub(super) const GUIDANCE: &str = "Lab tools: CLI, not MCP/prose. Help first:
- bash/zsh: \"$PRISMLAB_CLI\" help
- PowerShell: & $env:PRISMLAB_CLI help
- cmd: \"%PRISMLAB_CLI%\" help
Schema: help lab_<name>; call lab_<name> --input <file|-> --request-id <id>.
JSON object via stdin/file outside workspace. Fresh ID/call; reuse on retry. Exit 0=command accepted, not task success/acceptance; 3=unknown: retry once, same ID.
Never print/copy/save PRISMLAB_BRIDGE_TOKEN/PRISMLAB_BRIDGE_URL/env. Token: this Run's open channel only.";

const REMINDER: &str = "Lab tools: use $PRISMLAB_CLI with the session's shell syntax and request-ID rules; help lab_<name> gives its schema.";

/// The turn input with the guidance in front, as one text block.
pub(super) fn with_guidance(text: &str, first_turn: bool) -> String {
    let guidance = if first_turn { GUIDANCE } else { REMINDER };
    format!("{guidance}\n\n{text}")
}
