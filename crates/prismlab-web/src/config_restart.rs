//! Hands a confirmed write of a runtime's own user configuration to every
//! opened Project (CONFIG DESIGN §6.3) and summarizes which instances it
//! reaches. The summary names Projects and instances only: no paths, values or
//! credentials. Nothing is restarted here; running instances that read the
//! file get the collaboration layer's pending-restart prompt.

use prismlab_collaboration::{AgentRuntime, NativeConfigChange};
use prismlab_host::agent_config::{AgentConfigService, ConfigRuntime, NativeConfigChanged};
use serde::Serialize;

use crate::{native::reads_user_config_in, projects::Projects};

/// Ordinary terminals read the same file; Lab does not manage them.
pub(crate) const TERMINAL_HINT: &str =
    "本机配置也影响普通终端；请自行结束并重新打开相应 Agent。已运行进程是否重读配置尚待验证。";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Effect {
    /// Its running process started before the write: marked for a restart.
    RestartRequired,
    /// Running process hot-reloads this field automatically without restarting.
    HotReload,
    /// Not running: its next start reads the new configuration.
    NextStart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ProjectRef {
    pub project_id: String,
    pub project_name: String,
    pub conversation_id: String,
    pub conversation_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct InstanceRef {
    #[serde(flatten)]
    pub project: ProjectRef,
    pub instance_id: String,
    pub instance_label: String,
    /// Absent for an instance the write does not reach.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct RestartSummary {
    /// Instances of the runtime that read the written file.
    pub affected: Vec<InstanceRef>,
    /// Instances of the runtime on a Lab private root or not yet configured.
    pub unaffected: Vec<InstanceRef>,
    /// Open Projects that could not record the change (their prompt is missing).
    pub unavailable_projects: Vec<ProjectRef>,
    pub terminal_hint: &'static str,
    /// Internal delivery proof; an unreadable Projects collection is not an
    /// empty successful delivery and must not acknowledge the durable outbox.
    #[serde(skip)]
    enumerated_projects: bool,
}

/// Restart categories of the written native fields, as the collaboration
/// layer labels them; values never leave the configuration writer.
#[cfg(test)]
pub(crate) fn categories(fields: &[String]) -> Vec<String> {
    classify_fields(None, fields)
}

pub(crate) fn categories_for(runtime: ConfigRuntime, fields: &[String]) -> Vec<String> {
    classify_fields(Some(runtime), fields)
}

fn classify_fields(runtime: Option<ConfigRuntime>, fields: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for raw in fields {
        let field = raw.to_ascii_lowercase();
        if (runtime == Some(ConfigRuntime::GrokBuild) && field.starts_with("model."))
            || field.starts_with("model.prismlab/")
        {
            result.extend(
                ["auth", "base_url", "model", "provider"]
                    .into_iter()
                    .map(str::to_owned),
            );
            continue;
        }
        let category = if ["token", "api_key", "apikey", "auth"]
            .iter()
            .any(|part| field.contains(part))
        {
            "auth"
        } else if field.ends_with("base_url") || field.ends_with("baseurl") {
            "base_url"
        } else if [
            "provider",
            "wire_api",
            "use_bedrock",
            "use_vertex",
            "use_foundry",
        ]
        .iter()
        .any(|part| field.contains(part))
        {
            "provider"
        } else if field.contains("model") {
            "model"
        } else {
            "other"
        };
        result.push(category.to_owned());
    }
    result.sort();
    result.dedup();
    result
}

fn agent_runtime(runtime: ConfigRuntime) -> AgentRuntime {
    match runtime {
        ConfigRuntime::Claude => AgentRuntime::Claude,
        ConfigRuntime::Codex => AgentRuntime::Codex,
        other => AgentRuntime::Catalog(other.id().into()),
    }
}

#[derive(Clone, Copy)]
enum NoticeMode {
    Publish,
    ReadOnly,
    Deferred,
}

/// Only the ordered outbox drain may publish. Replaying an acknowledged
/// receipt observes current markers instead of publishing a historical version.
fn summarize(
    projects: Option<&Projects>,
    change: &NativeConfigChanged,
    mode: NoticeMode,
) -> RestartSummary {
    let mut summary = RestartSummary {
        affected: vec![],
        unaffected: vec![],
        unavailable_projects: vec![],
        terminal_hint: TERMINAL_HINT,
        enumerated_projects: false,
    };
    let Some(projects) = projects else {
        return summary;
    };
    let runtime = agent_runtime(change.runtime);
    let notice = NativeConfigChange {
        runtime: runtime.clone(),
        target_path: change.target_path.clone(),
        categories: categories_for(change.runtime, &change.changed_fields),
        applied_version: change.applied_version,
    };
    let environment = projects.agents.environment();
    let Ok(opened) = projects.opened() else {
        return summary;
    };
    summary.enumerated_projects = true;
    for project in opened {
        let mut owner = match project.owned.lock() {
            Ok(owner) => owner,
            Err(poisoned) => {
                let owner = poisoned.into_inner();
                summary.unavailable_projects.push(ProjectRef {
                    project_id: owner.registration.project_id.clone(),
                    project_name: owner.registration.name.clone(),
                    conversation_id: owner.conversation_registration.conversation_id.clone(),
                    conversation_name: owner.conversation_registration.name.clone(),
                });
                continue;
            }
        };
        let reference = ProjectRef {
            project_id: owner.registration.project_id.clone(),
            project_name: owner.registration.name.clone(),
            conversation_id: owner.conversation_registration.conversation_id.clone(),
            conversation_name: owner.conversation_registration.name.clone(),
        };
        let impact = match mode {
            NoticeMode::Deferred => {
                summary.unavailable_projects.push(reference);
                continue;
            }
            NoticeMode::ReadOnly => None,
            NoticeMode::Publish => match owner.native_config_changed(&notice) {
                Ok(impact) => Some(impact),
                Err(_) => {
                    summary.unavailable_projects.push(reference);
                    continue;
                }
            },
        };
        let Ok(state) = owner.state() else {
            summary.unavailable_projects.push(reference);
            continue;
        };
        for instance in state.instances.values().filter(|i| i.runtime == runtime) {
            let reaches = reads_user_config_in(
                &environment,
                instance,
                &change.target_path,
                Some(&owner.registration.workspace),
            );
            let marked = impact.as_ref().map_or_else(
                || {
                    reaches
                        && state
                            .restart_markers
                            .get(&instance.instance_id)
                            .is_some_and(|marker| marker.native_config)
                },
                |impact| impact.marked.contains(&instance.instance_id),
            );
            let effect = if marked {
                Some(Effect::RestartRequired)
            } else if reaches
                && impact
                    .as_ref()
                    .is_some_and(|i| i.unaffected.contains(&instance.instance_id))
            {
                Some(Effect::HotReload)
            } else if reaches {
                Some(Effect::NextStart)
            } else {
                None
            };
            let entry = InstanceRef {
                project: reference.clone(),
                instance_id: instance.instance_id.clone(),
                instance_label: instance.label.clone(),
                effect,
            };
            if effect.is_some() {
                summary.affected.push(entry);
            } else {
                summary.unaffected.push(entry);
            }
        }
    }
    summary
}

/// Finish the receipt -> restart-marker handoff, including startup recovery.
/// Failed enumeration/recording/acknowledgement leaves durable work for the next
/// startup or request. No native writes, Agent launch, or restart happens here.
pub(crate) fn notify_pending(channels: &AgentConfigService, projects: &Projects) {
    drain_pending(
        channels,
        projects,
        None,
        #[cfg(test)]
        None,
    );
}

#[cfg(test)]
pub(crate) fn notify_pending_observed(
    channels: &AgentConfigService,
    projects: &Projects,
    observer: &(dyn Fn() + Send + Sync),
) {
    drain_pending(channels, projects, None, Some(observer));
}

enum DrainReport {
    AlreadyRecorded,
    Deferred,
    Attempted(RestartSummary),
}

fn drain_pending(
    channels: &AgentConfigService,
    projects: &Projects,
    requested: Option<&str>,
    #[cfg(test)] observer: Option<&(dyn Fn() + Send + Sync)>,
) -> DrainReport {
    let Ok(receipts) = channels.pending_notifications() else {
        return DrainReport::Deferred;
    };
    #[cfg(test)]
    if let Some(observer) = observer {
        observer();
    }
    let mut report = if receipts
        .iter()
        .any(|receipt| Some(receipt.command_id.as_str()) == requested)
    {
        DrainReport::Deferred
    } else {
        DrainReport::AlreadyRecorded
    };
    for receipt in receipts {
        let Some(change) = receipt.change.as_ref() else {
            break;
        };
        let summary = summarize(Some(projects), change, NoticeMode::Publish);
        let delivered = summary.enumerated_projects && summary.unavailable_projects.is_empty();
        if Some(receipt.command_id.as_str()) == requested {
            report = DrainReport::Attempted(summary);
        }
        if !delivered {
            // Never bypass an older failed notice, including in the confirm
            // response path: a late older notice could lower a restart marker.
            break;
        }
        if channels
            .acknowledge_notification(&receipt.command_id)
            .is_err()
        {
            break;
        }
    }
    report
}

/// Preserve the confirmation response's summary without a second publication
/// path. A blocked new receipt reports undelivered Projects; an acknowledged
/// replay observes current markers and cannot lower their applied version.
pub(crate) fn receipt_summary(
    channels: &AgentConfigService,
    projects: Option<&Projects>,
    command_id: &str,
    change: &NativeConfigChanged,
) -> RestartSummary {
    let Some(projects) = projects else {
        return summarize(None, change, NoticeMode::ReadOnly);
    };
    match drain_pending(
        channels,
        projects,
        Some(command_id),
        #[cfg(test)]
        None,
    ) {
        DrainReport::Attempted(summary) => summary,
        DrainReport::AlreadyRecorded => summarize(Some(projects), change, NoticeMode::ReadOnly),
        DrainReport::Deferred => summarize(Some(projects), change, NoticeMode::Deferred),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grok_build_model_paths_classify_as_full_endpoint_change_without_affecting_qwen() {
        assert_eq!(
            categories_for(
                ConfigRuntime::GrokBuild,
                &["model.prismlab/deepseek/v4".into()]
            ),
            vec!["auth", "base_url", "model", "provider"]
        );
        assert_eq!(
            categories_for(ConfigRuntime::GrokBuild, &["model.custom/x".into()]),
            vec!["auth", "base_url", "model", "provider"]
        );
        assert_eq!(
            categories(&["model.prismlab/deepseek/v4".into()]),
            vec!["auth", "base_url", "model", "provider"]
        );
        assert_eq!(
            categories_for(ConfigRuntime::Qwen, &["model.name".into()]),
            vec!["model"]
        );
        assert_eq!(
            categories_for(ConfigRuntime::Qwen, &["model.baseUrl".into()]),
            vec!["base_url"]
        );
    }
}
