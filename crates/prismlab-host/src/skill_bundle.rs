//! An explicitly supplied, bounded UTF-8 instruction/reference package. This is
//! not an installer, native-format validator, or a claim that instructions are
//! harmless. Files are data here; no local source path is traversed or executed.

use std::{collections::BTreeSet, fmt};

use serde::{Deserialize, Serialize};

use crate::agent_config::AgentConfigError;

pub const MAX_SKILL_FILES: usize = 64;
pub const MAX_SKILL_FILE_BYTES: usize = 128 * 1024;
pub const MAX_SKILL_PACKAGE_BYTES: usize = 512 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillFile {
    pub path: String,
    pub text: String,
}

impl fmt::Debug for SkillFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SkillFile([REDACTED])")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillBundle {
    pub files: Vec<SkillFile>,
}

impl fmt::Debug for SkillBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SkillBundle")
            .field("file_count", &self.files.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillFileSummary {
    pub path: String,
    pub byte_length: u64,
}

fn invalid() -> AgentConfigError {
    AgentConfigError::InvalidInput(
        "技能包需SKILL.md和有界UTF-8文本；数量、大小、控制字符或路径不合规。禁止隐藏、设备、短名别名和冲突路径。",
    )
}

fn reserved(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) {
        return true;
    }
    for prefix in ["COM", "LPT"] {
        if let Some(suffix) = stem.strip_prefix(prefix)
            && ["1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&suffix)
        {
            return true;
        }
    }
    false
}

fn safe_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > 512
        || path.contains('\\')
        // Conservative cross-platform rule: never accept an NTFS 8.3 alias.
        || path.contains('~')
        || path
            .chars()
            .any(|ch| ch.is_control() || "<>:\"|?*".contains(ch))
    {
        return false;
    }
    for part in path.split('/') {
        if part.is_empty()
            || part.len() > 128
            || part.starts_with('.')
            || part.ends_with(['.', ' '])
            || reserved(part)
        {
            return false;
        }
    }
    let Some((stem, extension)) = path
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
    else {
        return false;
    };
    !stem.is_empty()
        && ["md", "txt", "json", "yaml", "yml", "toml", "csv"]
            .contains(&extension.to_ascii_lowercase().as_str())
}

impl SkillBundle {
    /// Validates package byte/path boundaries only. The native catalog must
    /// still validate its own SKILL.md format during an authorized load.
    pub fn validate(&self) -> Result<(), AgentConfigError> {
        if self.files.is_empty() || self.files.len() > MAX_SKILL_FILES {
            return Err(invalid());
        }
        let mut paths = BTreeSet::new();
        let mut total = 0_usize;
        let mut entry = false;
        for file in &self.files {
            total = total.checked_add(file.text.len()).ok_or_else(invalid)?;
            if !safe_path(&file.path)
                || file.text.len() > MAX_SKILL_FILE_BYTES
                || total > MAX_SKILL_PACKAGE_BYTES
                || file
                    .text
                    .chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
            {
                return Err(invalid());
            }
            let folded = file.path.to_uppercase();
            if !paths.insert(folded) {
                return Err(invalid());
            }
            if file.path == "SKILL.md" {
                if file.text.trim().is_empty() || file.text.len() > 64 * 1024 {
                    return Err(invalid());
                }
                entry = true;
            }
        }
        if !entry {
            return Err(invalid());
        }
        for path in &paths {
            let prefix = format!("{path}/");
            if paths.iter().any(|other| other.starts_with(&prefix)) {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub fn summary(&self) -> Vec<SkillFileSummary> {
        self.files
            .iter()
            .map(|file| SkillFileSummary {
                path: file.path.clone(),
                byte_length: file.text.len() as u64,
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "tests/skill_bundle.rs"]
mod tests;
