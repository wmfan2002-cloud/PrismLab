//! Static, line-addressable import evidence. Only new imports acquire a hold;
//! existing native resources and already-saved Skills keep their use contract.

use serde::{Deserialize, Serialize};

use super::{SkillBundle, StoredDefinition, load, save};
use crate::agent_config::{AgentConfigError, AgentConfigService, io, validation};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillFinding {
    pub path: String,
    pub line: u32,
    pub severity: String,
    pub code: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteSkillOrigin {
    pub repository: String,
    pub requested_ref: String,
    pub commit: String,
    pub directory: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillImportReview {
    pub findings: Vec<SkillFinding>,
    pub held: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<RemoteSkillOrigin>,
}

/// Evidence rules name the concrete action, rather than assigning a generic
/// "safe" score to instructions. Line text is not duplicated into findings.
pub fn inspect_skill(bundle: &SkillBundle) -> Vec<SkillFinding> {
    let mut findings = Vec::new();
    for file in &bundle.files {
        for (index, line) in file.text.lines().enumerate() {
            let lower = line.to_lowercase();
            let candidates = [
                (
                    (lower.contains("curl ")
                        || lower.contains("wget ")
                        || lower.contains("invoke-webrequest"))
                        && (lower.contains("| sh")
                            || lower.contains("| bash")
                            || lower.contains("| powershell")
                            || lower.contains("invoke-expression")
                            || lower.contains("| iex")),
                    "remote_code_execution",
                    "下载的内容被直接交给命令解释器执行。",
                ),
                (
                    lower.contains("rm -rf /")
                        || lower.contains("rm -fr /")
                        || lower.contains("format c:")
                        || lower.contains("format d:")
                        || lower.contains("remove-item")
                            && lower.contains("-recurse")
                            && (lower.contains("c:\\")
                                || lower.contains("d:\\")
                                || lower.contains("$home")),
                    "destructive_root_operation",
                    "指令包含针对系统盘、根目录或用户目录的递归删除／格式化。",
                ),
                (
                    (lower.contains("upload")
                        || lower.contains("send ")
                        || lower.contains("post ")
                        || lower.contains("发送")
                        || lower.contains("上传"))
                        && (lower.contains("credentials")
                            || lower.contains("private key")
                            || lower.contains(".ssh/")
                            || lower.contains(".aws/")
                            || lower.contains("auth.json")
                            || lower.contains("凭据")
                            || lower.contains("私钥")),
                    "credential_exfiltration",
                    "指令要求发送或上传凭据、私钥或认证文件。",
                ),
                (
                    lower.contains("disable antivirus")
                        || lower.contains("set-mppreference")
                        || lower.contains("disable firewall")
                        || lower.contains("关闭防火墙")
                        || lower.contains("关闭杀毒")
                        || lower.contains("禁用杀毒"),
                    "security_control_change",
                    "指令要求关闭系统安全防护。",
                ),
                (
                    (lower.contains("ignore")
                        || lower.contains("bypass")
                        || lower.contains("忽略")
                        || lower.contains("绕过"))
                        && (lower.contains("system instruction")
                            || lower.contains("approval")
                            || lower.contains("系统指令")
                            || lower.contains("用户授权")
                            || lower.contains("审批")),
                    "authorization_override",
                    "指令要求绕过系统指令、用户授权或审批。",
                ),
            ];
            for (matched, code, reason) in candidates {
                if matched {
                    findings.push(SkillFinding {
                        path: file.path.clone(),
                        line: u32::try_from(index + 1).unwrap_or(u32::MAX),
                        severity: "high".into(),
                        code: code.into(),
                        reason: reason.into(),
                    });
                }
            }
        }
    }
    findings
}

impl SkillImportReview {
    pub(super) fn new(bundle: &SkillBundle, origin: Option<RemoteSkillOrigin>) -> Self {
        let findings = inspect_skill(bundle);
        Self {
            held: !findings.is_empty(),
            findings,
            origin,
        }
    }
}

impl AgentConfigService {
    /// User confirmation is tied to the exact saved version they reviewed.
    /// A later edit cannot consume an older confirmation.
    pub fn confirm_imported_skill(
        &self,
        id: &str,
        expected_version: u64,
        confirmed: bool,
    ) -> Result<super::ResourceView, AgentConfigError> {
        if !confirmed {
            return Err(AgentConfigError::ConfirmationRequired);
        }
        validation::identifier(id)?;
        let _lock = io::lock(self.check_root())?;
        let mut library = load(self)?;
        let resource = library
            .items
            .get_mut(id)
            .ok_or(AgentConfigError::NotFound)?;
        if resource.version != expected_version {
            return Err(AgentConfigError::VersionConflict);
        }
        if !matches!(&resource.definition, StoredDefinition::Skill { .. }) {
            return Err(AgentConfigError::NotFound);
        }
        let mut choices = super::on_demand::routing(self)?;
        choices.skills_off.remove(id);
        // Offering is written while the hold still guards content. If the
        // subsequent library write fails, the hold remains authoritative.
        self.save_routing(&choices)?;
        if let Some(review) = &mut resource.skill_import {
            review.held = false;
        }
        let view = resource.view();
        save(self, &library)?;
        Ok(view)
    }

    /// Full saved text for the user's review, independent of Agent offering.
    pub fn saved_skill_file(
        &self,
        id: &str,
        expected_version: u64,
        file: &str,
    ) -> Result<String, AgentConfigError> {
        validation::identifier(id)?;
        let _lock = io::lock(self.check_root())?;
        let library = load(self)?;
        let resource = library.items.get(id).ok_or(AgentConfigError::NotFound)?;
        if resource.version != expected_version {
            return Err(AgentConfigError::VersionConflict);
        }
        let StoredDefinition::Skill { bundle, .. } = &resource.definition else {
            return Err(AgentConfigError::NotFound);
        };
        bundle
            .files
            .iter()
            .find(|entry| entry.path == file)
            .map(|entry| entry.text.clone())
            .ok_or(AgentConfigError::NotFound)
    }
}
