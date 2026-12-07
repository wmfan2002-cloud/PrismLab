//! Preapproved Fine requests still use the native single-use reply and the
//! ordinary stop/delivery fences. A saved rule match is never execution proof.
use prismlab_application::{ApprovalDomain, FineRuleGrant, FineToolRules, GranularApprovalDomains};
use prismlab_domain::TaskId;
use prismlab_host::{FineRuleMatch, approved_test_command, match_fine_tool_with_domains};
use serde_json::{Value, json};

use crate::{CollaborationError as E, *};

pub(crate) fn parse_payload_fine_domains(
    payload: &Value,
) -> Result<Option<GranularApprovalDomains>, E> {
    match payload.get("fine_domains") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone())
            .map(Some)
            .map_err(|_| E::CorruptStore),
    }
}

fn parse_control_mode(mode: &str) -> ControlMode {
    if mode == "fine" {
        ControlMode::Fine
    } else {
        ControlMode::Automatic
    }
}

struct FineApprovalTarget {
    task: TaskId,
    instance_id: String,
    instance_version: Option<u64>,
    mode: ControlMode,
    rules: FineToolRules,
    committed: bool,
    frozen: Option<FineRuleGrant>,
}

pub(crate) fn tool_rule_schema() -> Value {
    json!({"oneOf":[
        {"type":"object","properties":{"mode":{"const":"all_ask"}},"required":["mode"],"additionalProperties":false},
        {"type":"object","properties":{
            "mode":{"const":"task_approved"},
            "edit_roots":{"type":"array","maxItems":100,"items":{"type":"string","description":"Workspace-relative path; . means the workspace. No parent traversal."}},
            "test_commands":{"type":"array","maxItems":100,"items":{"type":"object","properties":{
                "directory":{"type":"string","description":"Existing workspace-relative working directory"},
                "command":{"type":"string","minLength":1,"maxLength":4096,"description":"Exact Bash test command, without credentials"}
            },"required":["directory","command"],"additionalProperties":false}}
        },"required":["mode","edit_roots","test_commands"],"additionalProperties":false}
    ]})
}

impl ProjectController {
    /// D1 default: start from this task's last approved `TaskApproved` domain choice
    /// so revisions and retries never re-widen a prior narrowing; fall back to
    /// `rules.default_domains()` when no prior `TaskApproved` grant exists.
    pub(crate) fn default_fine_domains(
        &self,
        task: &TaskId,
        rules: &FineToolRules,
    ) -> Result<GranularApprovalDomains, E> {
        if matches!(rules, FineToolRules::AllAsk {}) {
            return Ok(GranularApprovalDomains::all_ask());
        }
        let view = self.application.task(task).map_err(app_error)?;
        for authorization in view.task.authorizations().iter().rev() {
            if authorization.revoked.is_some() {
                continue;
            }
            if let Some(grant) = self
                .application
                .fine_rule_grant(task, authorization.id.as_str())
                .map_err(app_error)?
                && matches!(grant.rules, FineToolRules::TaskApproved { .. })
            {
                return Ok(grant.effective_domains());
            }
        }
        Ok(rules.default_domains())
    }

    fn fine_approval_target(&self, approval: &Approval) -> Result<Option<FineApprovalTarget>, E> {
        if !matches!(approval.kind.as_str(), "dispatch" | "revision") {
            return Ok(None);
        }
        let Some(task_str) = approval.task_id.as_deref() else {
            return Ok(None);
        };
        let task = TaskId::new(task_str).map_err(|_| E::CorruptStore)?;
        let state = self.state()?;
        let view = self.application.task(&task).map_err(app_error)?;

        let (authorization, instance_id, instance_version, mode, rules, frozen) =
            if approval.kind == "revision" {
                let request: TaskRevisionRequest =
                    serde_json::from_value(approval.payload["request"].clone())
                        .map_err(|_| E::CorruptStore)?;
                let call = approval.payload["call"].as_str().ok_or(E::CorruptStore)?;
                let authorization = format!("grant-{call}");
                let instance_id = view
                    .task
                    .runs()
                    .iter()
                    .find(|run| run.id.as_str() == request.run_id)
                    .map(|run| run.instance_id.as_str().to_owned())
                    .unwrap_or_else(|| approval.instance_id.clone());
                let frozen = self
                    .application
                    .fine_rule_grant(&task, &authorization)
                    .map_err(app_error)?;
                let snapshot = self
                    .application
                    .run_customization(&task, &request.run_id)
                    .map_err(app_error)?
                    .execution_snapshot;
                let governed = self
                    .application
                    .run_dispatch_selection(&task, &request.run_id)
                    .map_err(app_error)?;
                let mode = snapshot
                    .as_ref()
                    .map(|value| value.mode.as_str())
                    .or_else(|| {
                        governed
                            .as_ref()
                            .map(|value| value.approval.selection.mode.as_str())
                    })
                    .map(parse_control_mode)
                    .unwrap_or_else(|| {
                        if frozen.is_some() {
                            ControlMode::Fine
                        } else {
                            state.mode
                        }
                    });
                let instance_version = snapshot
                    .as_ref()
                    .and_then(|value| {
                        prismlab_application::customization_version(&value.instance.version).ok()
                    })
                    .or_else(|| {
                        governed.as_ref().and_then(|value| {
                            prismlab_application::customization_version(
                                &value.approval.selection.instance.version,
                            )
                            .ok()
                        })
                    });
                let rules = match &frozen {
                    Some(grant) => grant.rules.clone(),
                    None => self
                        .application
                        .task_fine_rules(&task, request.revision)
                        .map_err(app_error)?,
                };
                (
                    authorization,
                    instance_id,
                    instance_version,
                    mode,
                    rules,
                    frozen,
                )
            } else {
                let authorization = approval.payload["grant"]
                    .as_str()
                    .ok_or(E::CorruptStore)?
                    .to_owned();
                let revision = u32::try_from(approval.payload["revision"].as_u64().unwrap_or(1))
                    .map_err(|_| E::CorruptStore)?;
                let instance_id = approval.payload["instance"]
                    .as_str()
                    .unwrap_or(&approval.instance_id)
                    .to_owned();
                let frozen = self
                    .application
                    .fine_rule_grant(&task, &authorization)
                    .map_err(app_error)?;
                let snapshot = self
                    .application
                    .execution_grant(&task, &authorization)
                    .map_err(app_error)?;
                let governed_grant = self
                    .application
                    .dispatch_selection_grant(&task, &authorization)
                    .map_err(app_error)?;
                let proposed_governance: Option<prismlab_application::DispatchApproval> =
                    if approval.payload["governance"].is_null() {
                        None
                    } else {
                        Some(
                            serde_json::from_value(approval.payload["governance"].clone())
                                .map_err(|_| E::CorruptStore)?,
                        )
                    };
                let mode = snapshot
                    .as_ref()
                    .map(|value| value.mode.as_str())
                    .or_else(|| {
                        governed_grant
                            .as_ref()
                            .map(|value| value.approval.selection.mode.as_str())
                    })
                    .or_else(|| {
                        proposed_governance
                            .as_ref()
                            .map(|value| value.selection.mode.as_str())
                    })
                    .map(parse_control_mode)
                    .unwrap_or_else(|| {
                        if frozen.is_some() {
                            ControlMode::Fine
                        } else {
                            state.mode
                        }
                    });
                let instance_version = snapshot
                    .as_ref()
                    .and_then(|value| {
                        prismlab_application::customization_version(&value.instance.version).ok()
                    })
                    .or_else(|| {
                        governed_grant.as_ref().and_then(|value| {
                            prismlab_application::customization_version(
                                &value.approval.selection.instance.version,
                            )
                            .ok()
                        })
                    })
                    .or_else(|| {
                        proposed_governance.as_ref().and_then(|value| {
                            prismlab_application::customization_version(
                                &value.selection.instance.version,
                            )
                            .ok()
                        })
                    });
                let rules = match &frozen {
                    Some(grant) => grant.rules.clone(),
                    None => self
                        .application
                        .task_fine_rules(&task, revision)
                        .map_err(app_error)?,
                };
                (
                    authorization,
                    instance_id,
                    instance_version,
                    mode,
                    rules,
                    frozen,
                )
            };

        let committed = view
            .task
            .authorizations()
            .iter()
            .any(|auth| auth.id.as_str() == authorization);

        Ok(Some(FineApprovalTarget {
            task,
            instance_id,
            instance_version,
            mode,
            rules,
            committed,
            frozen,
        }))
    }

    /// Snapshot projection for a pending approval's five-domain configuration.
    /// Returns `Some((domains, fine_preapproval))` only for dispatch/revision
    /// approvals whose effective mode is `Fine` and whose rules are `TaskApproved`.
    /// `fine_preapproval` is true only when the executor runtime is Claude.
    pub fn approval_fine_domains(
        &self,
        approval: &Approval,
    ) -> Result<Option<(GranularApprovalDomains, bool)>, E> {
        let Some(target) = self.fine_approval_target(approval)? else {
            return Ok(None);
        };
        if target.mode != ControlMode::Fine
            || !matches!(target.rules, FineToolRules::TaskApproved { .. })
            || (target.committed && target.frozen.is_none())
        {
            return Ok(None);
        }
        let domains = if let Some(grant) = &target.frozen {
            grant.effective_domains()
        } else if let Some(recorded) = parse_payload_fine_domains(&approval.payload)? {
            recorded
        } else {
            self.default_fine_domains(&target.task, &target.rules)?
        };
        let state = self.state()?;
        let runtime = target
            .instance_version
            .and_then(|version| {
                state
                    .instance_versions
                    .get(&target.instance_id)
                    .and_then(|versions| versions.get(&version))
            })
            .or_else(|| state.instances.get(&target.instance_id))
            .map(|instance| &instance.runtime);
        let fine_preapproval = matches!(runtime, Some(AgentRuntime::Claude));
        Ok(Some((domains, fine_preapproval)))
    }

    /// Record the user's five-domain approval choice on a pending dispatch or
    /// revision approval before executing the approval command.
    pub fn choose_fine_domains(
        &mut self,
        command: &str,
        id: &str,
        domains: GranularApprovalDomains,
    ) -> Result<(), E> {
        valid_id(command)?;
        valid_id(id)?;
        let key = format!("{id}-fine-domains-{command}");
        valid_id(&key)?;
        if self
            .conversation
            .decision_replay(&key, None, &(id, domains))?
        {
            return Ok(());
        }
        let approval = self
            .state()?
            .approvals
            .get(id)
            .cloned()
            .ok_or(E::NotFound)?;
        let Some(target) = self.fine_approval_target(&approval)? else {
            return Err(E::InvalidInput);
        };
        if target.mode != ControlMode::Fine {
            return Err(E::InvalidInput);
        }
        domains.validate_for(&target.rules).map_err(app_error)?;
        if approval.decision == Some(false)
            || approval.payload["invalidated"] == true
            || approval.payload["resolved"] == true
        {
            return Err(E::InvalidTransition);
        }
        if target.committed {
            return match target.frozen {
                Some(grant) if grant.effective_domains() == domains => Ok(()),
                _ => Err(E::InvalidTransition),
            };
        }
        if approval.decision.is_some() {
            return Err(E::InvalidTransition);
        }
        self.ensure_handoff_idle()?;
        self.conversation
            .decide(&key, None, &(id, domains), |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                approval.payload["fine_domains"] = json!(domains);
                Ok(())
            })?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execution_fine_grant(
        &self,
        task: &TaskId,
        authorization: &str,
        revision: u32,
        instance: &str,
        mode: ControlMode,
        proposed: Option<FineToolRules>,
        chosen: Option<GranularApprovalDomains>,
    ) -> Result<Option<FineRuleGrant>, E> {
        let frozen = self
            .application
            .fine_rule_grant(task, authorization)
            .map_err(app_error)?;
        if frozen.is_some() {
            return Ok(frozen);
        }
        // A legacy grant that already exists cannot silently acquire new rules.
        if mode != ControlMode::Fine
            || self
                .application
                .task(task)
                .map_err(app_error)?
                .task
                .authorizations()
                .iter()
                .any(|grant| grant.id.as_str() == authorization)
        {
            return Ok(None);
        }
        let rules = match proposed {
            Some(rules) => rules,
            None => self
                .application
                .task_fine_rules(task, revision)
                .map_err(app_error)?,
        };
        let domains = match chosen {
            Some(domains) => domains,
            None => self.default_fine_domains(task, &rules)?,
        };
        domains.validate_for(&rules).map_err(app_error)?;
        Ok(Some(FineRuleGrant {
            authorization_id: authorization.into(),
            revision,
            instance_id: instance.into(),
            workspace: self.registration.workspace.clone(),
            rules,
            domains: Some(domains),
        }))
    }

    pub(crate) fn fine_permission_match(
        &self,
        session: &str,
        turn: &str,
        kind: &str,
        input: &Value,
    ) -> Result<Option<Value>, E> {
        let Some(active) = self.channels.get(session) else {
            return Ok(None);
        };
        if active.context.mode != ControlMode::Fine
            || active.context.summary_only
            || active.context.instance.runtime != AgentRuntime::Claude
            || active.turn.as_deref() != Some(turn)
        {
            return Ok(None);
        }
        let Some(worker) = &active.worker else {
            return Ok(None);
        };
        let task = TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?;
        let view = self.application.task(&task).map_err(app_error)?;
        if view.task.current_revision().number.get() != worker.revision {
            return Ok(None);
        }
        let owned = view.task.authorizations().iter().any(|authorization| {
            authorization.id.as_str() == worker.authorization_id
                && authorization.revision.get() == worker.revision
                && authorization.instance_id.as_str() == worker.instance_id
                && authorization.revoked.is_none()
                && (authorization.used_by.as_ref().is_some_and(|run| run.as_str() == worker.run_id)
                    || matches!(&authorization.target, prismlab_domain::ExecutionTarget::ExistingRun(run) if run.as_str() == worker.run_id))
        });
        if !owned {
            return Ok(None);
        }
        let Some(grant) = self
            .application
            .fine_rule_grant(&task, &worker.authorization_id)
            .map_err(app_error)?
        else {
            return Ok(None);
        };
        if grant.authorization_id != worker.authorization_id
            || grant.revision != worker.revision
            || grant.instance_id != worker.instance_id
            || grant.workspace != active.context.project.workspace
        {
            return Ok(None);
        }
        let domains = grant.effective_domains();
        let Some(matched) =
            match_fine_tool_with_domains(&grant.rules, &domains, &grant.workspace, kind, input)
        else {
            return Ok(None);
        };
        let domain = if matches!(&matched, FineRuleMatch::Test { .. }) {
            ApprovalDomain::Sandbox
        } else {
            prismlab_host::classify_approval_domain(kind, input)
        };
        let rule = match matched {
            FineRuleMatch::Read => "读取".into(),
            FineRuleMatch::Edit { root } => format!("编辑范围 {root}"),
            FineRuleMatch::Test { index } => format!("指定测试 {}", index + 1),
        };
        // Edit rules authorize the scope, not particular file contents. Keep
        // only its validated shape and path for retry checks; the native
        // channel retains the exact original request for AllowOnce.
        let retained = if kind == "Edit" {
            json!({"file_path":input["file_path"],"old_string":"","new_string":"","replace_all":input["replace_all"].as_bool().unwrap_or(false)})
        } else {
            input.clone()
        };
        Ok(Some(
            json!({"authorization_id":grant.authorization_id,"revision":grant.revision,"rule":rule,"domain":domain,"input":retained}),
        ))
    }

    pub(crate) fn apply_fine_permission(&mut self, id: &str) -> Result<(), E> {
        let Some(approval) = self.state()?.approvals.get(id).cloned() else {
            return Ok(());
        };
        if !fine_pending(&approval) {
            return Ok(());
        }
        let session = approval.payload["session"]
            .as_str()
            .ok_or(E::CorruptStore)?;
        let turn = approval.payload["turn"].as_str().ok_or(E::CorruptStore)?;
        let proof = &approval.payload["fine_rule"];
        let current_proof =
            self.fine_permission_match(session, turn, &approval.kind, &proof["input"])?;
        let Some(current_proof) =
            current_proof.filter(|current| fine_proof_matches(proof, current))
        else {
            self.conversation.decide(
                &format!("{id}-fine-no-longer-matches"),
                None,
                &id,
                |state| {
                    let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                    approval.payload["fine_auto_pending"] = json!(false);
                    // An Edit match deliberately did not retain file content.
                    // Never turn that scoped grant into an incomplete manual
                    // approval after its path or revision changed.
                    approval.payload["allow_available"] = json!(false);
                    approval.summary.push_str(
                        "\n已批准规则当前不再匹配；请拒绝本次请求，由执行者按当前要求重新提出。",
                    );
                    Ok(())
                },
            )?;
            return Ok(());
        };
        // Older persisted approvals predate the domain field. Revalidate them
        // against today's five-domain policy, then persist the classified
        // domain before applying the existing one-shot approval.
        if proof.get("domain").is_none() {
            self.conversation
                .decide(&format!("{id}-fine-proof-domain"), None, &id, |state| {
                    state.approvals.get_mut(id).ok_or(E::NotFound)?.payload["fine_rule"] =
                        current_proof.clone();
                    Ok(())
                })?;
        }
        match self.approve_permission(&format!("{id}-fine-allow"), id, true, false) {
            Ok(()) => {}
            Err(error @ (E::Storage | E::CorruptStore)) => return Err(error),
            Err(_) => return Ok(()),
        }
        self.conversation
            .decide(&format!("{id}-fine-allowed"), None, &id, |state| {
                state.approvals.get_mut(id).ok_or(E::NotFound)?.payload["fine_auto_approved"] =
                    json!(true);
                Ok(())
            })?;
        self.status_message(
            session,
            &format!(
                "按任务 r{} 已批准的工具规则单次放行：{}（{}）。执行结果以工具反馈为准。",
                proof["revision"],
                proof["rule"].as_str().unwrap_or(""),
                approval.kind
            ),
        )
    }

    pub(crate) fn retry_fine_permissions(&mut self) -> Result<(), E> {
        let ids: Vec<_> = self
            .state()?
            .approvals
            .values()
            .filter(|approval| fine_pending(approval))
            .map(|approval| approval.id.clone())
            .collect();
        for id in ids {
            self.apply_fine_permission(&id)?;
        }
        Ok(())
    }

    pub(crate) fn fine_context(&self, worker: &WorkerAssignment) -> Result<String, E> {
        let task = TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?;
        let grant = self
            .application
            .fine_rule_grant(&task, &worker.authorization_id)
            .map_err(app_error)?;
        let Some(grant) = grant else {
            return Ok("\nFine tool rules: every tool requires a separate approval.\n".into());
        };
        let domains = grant.effective_domains();
        let mut text = format!(
            "\nTask-approved Fine tool rules for revision {}: {}\nApproval domains: {}\n",
            grant.revision,
            json!(grant.rules),
            json!(domains),
        );
        if let FineToolRules::TaskApproved { test_commands, .. } = &grant.rules {
            if domains.allows(ApprovalDomain::Rules) {
                text.push_str("Read of an ordinary local path is preapproved. Network/device paths and paths through links require individual approval. Edit is preapproved only within the listed edit roots. ");
            } else {
                text.push_str(
                    "Read and Edit require individual approval (the rules domain is set to ask). ",
                );
            }
            if domains.allows(ApprovalDomain::Sandbox) {
                text.push_str("Other tools require individual approval. For a listed test use Bash with exactly the following entire command and no execution-option flags; the explicit cd pins its approved directory.\n");
            } else {
                text.push_str("Other tools and all Bash commands, including the listed test commands below, require individual approval (the sandbox domain is set to ask).\n");
            }
            for test in test_commands {
                if let Some(command) = approved_test_command(&grant.workspace, test) {
                    text.push_str(&format!("{}\n", json!({"command":command})));
                }
            }
        }
        Ok(text)
    }
}

fn expected_legacy_domain(rule: &str) -> Option<&'static str> {
    if rule == "读取" || rule == "read" || rule == "edit" || rule.starts_with("编辑范围 ") {
        Some("rules")
    } else if rule == "test" || rule.starts_with("指定测试 ") {
        Some("sandbox")
    } else {
        None
    }
}

fn fine_proof_matches(stored: &Value, current: &Value) -> bool {
    if stored.get("domain").is_some() {
        return stored == current;
    }

    let Some(rule) = stored.get("rule").and_then(Value::as_str) else {
        return false;
    };
    let Some(expected_domain) = expected_legacy_domain(rule) else {
        return false;
    };
    let Some(mut current_fields) = current.as_object().cloned() else {
        return false;
    };
    if current_fields
        .remove("domain")
        .and_then(|value| value.as_str().map(str::to_owned))
        .as_deref()
        != Some(expected_domain)
    {
        return false;
    }
    Value::Object(current_fields) == *stored
}

fn fine_pending(approval: &Approval) -> bool {
    approval.payload["fine_auto_pending"] == true
        && approval.payload["resolved"] != true
        && approval.payload["invalidated"] != true
        && match approval.decision {
            None => true,
            Some(true) => approval.payload["response_delivery"] == "not_queued",
            Some(false) => false,
        }
}

/// Dedicated Fine-mode renderers for structured native tools (Edit, Write,
/// Bash, PowerShell, Read, Glob, Grep, LS, NotebookEdit, WebSearch, WebFetch).
/// Oversized, sensitive, control-char, or unknown-field inputs downgrade to a
/// redacted/truncated high-risk preview with explicit warnings while keeping
/// allow available for the user to decide.
pub(crate) fn native_permission_summary(
    kind: &str,
    input: &Value,
) -> Option<crate::engine::PermissionDisplay> {
    // Let ACP-wrapped `{toolCall, options}` payloads unwrap in `engine.rs`.
    if input.get("toolCall").is_some_and(Value::is_object)
        && input.get("options").is_some_and(Value::is_array)
    {
        return None;
    }
    let result = match kind {
        "Edit" => render_edit_summary(input).map(|summary| (summary, Vec::new())),
        "Write" => render_write_summary(input).map(|summary| (summary, Vec::new())),
        "Bash" | "PowerShell" => render_shell_summary(kind, input),
        "Read" => render_read_summary(input).map(|summary| (summary, Vec::new())),
        "Glob" => render_glob_summary(input).map(|summary| (summary, Vec::new())),
        "Grep" => render_grep_summary(input).map(|summary| (summary, Vec::new())),
        "LS" => render_ls_summary(input).map(|summary| (summary, Vec::new())),
        "NotebookEdit" => render_notebook_edit_summary(input).map(|summary| (summary, Vec::new())),
        "WebSearch" => render_web_search_summary(input).map(|summary| (summary, Vec::new())),
        "WebFetch" => render_web_fetch_summary(input).map(|summary| (summary, Vec::new())),
        _ => return None,
    };
    Some(match result {
        Ok((summary, risk_warnings)) => {
            if summary.len() > crate::engine::LAB_APPROVAL_DISPLAY_LIMIT {
                crate::engine::format_permission_display(
                    kind,
                    input,
                    crate::engine::PermissionBlockReason::Oversized(summary.len()),
                )
            } else {
                crate::engine::PermissionDisplay {
                    summary,
                    allow_available: true,
                    high_risk: !risk_warnings.is_empty(),
                    risk_warnings,
                    known_lab_invalid_args: false,
                }
            }
        }
        Err(reason) => crate::engine::format_permission_display(kind, input, reason),
    })
}

fn check_native_object<'a>(
    input: &'a Value,
    allowed: &[&str],
) -> Result<&'a serde_json::Map<String, Value>, crate::engine::PermissionBlockReason> {
    use crate::engine::{
        LAB_APPROVAL_DISPLAY_LIMIT, PermissionBlockReason, permission_sensitive_keys,
    };
    let Some(fields) = input.as_object() else {
        return Err(PermissionBlockReason::InvalidShape(
            "参数必须为 JSON 对象".into(),
        ));
    };
    if permission_sensitive_keys(input) {
        return Err(PermissionBlockReason::Sensitive);
    }
    let bytes = input.to_string().len();
    if bytes > LAB_APPROVAL_DISPLAY_LIMIT {
        return Err(PermissionBlockReason::Oversized(bytes));
    }
    let unknown = fields
        .keys()
        .filter(|field| !allowed.contains(&field.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    if !unknown.is_empty() {
        return Err(PermissionBlockReason::UnknownFields(unknown));
    }
    Ok(fields)
}

fn check_native_str(value: &str) -> Result<(), crate::engine::PermissionBlockReason> {
    use crate::engine::{
        PermissionBlockReason, has_disallowed_control_char, is_sensitive_permission_text,
    };
    if is_sensitive_permission_text(value) {
        return Err(PermissionBlockReason::Sensitive);
    }
    if has_disallowed_control_char(value) {
        return Err(PermissionBlockReason::ControlChar);
    }
    Ok(())
}

fn required_native_str<'a>(
    fields: &'a serde_json::Map<String, Value>,
    field: &str,
    allow_empty: bool,
) -> Result<&'a str, crate::engine::PermissionBlockReason> {
    use crate::engine::PermissionBlockReason;
    let Some(value) = fields.get(field) else {
        return Err(PermissionBlockReason::InvalidShape(format!(
            "缺少必填字段 {field}"
        )));
    };
    let Some(text) = value.as_str() else {
        return Err(PermissionBlockReason::InvalidShape(format!(
            "字段 {field} 必须为字符串"
        )));
    };
    if !allow_empty && text.is_empty() {
        return Err(PermissionBlockReason::InvalidShape(format!(
            "字段 {field} 不能为空"
        )));
    }
    check_native_str(text)?;
    Ok(text)
}

fn optional_native_str<'a>(
    fields: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<&'a str>, crate::engine::PermissionBlockReason> {
    use crate::engine::PermissionBlockReason;
    let Some(value) = fields.get(field).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let Some(text) = value.as_str() else {
        return Err(PermissionBlockReason::InvalidShape(format!(
            "字段 {field} 必须为字符串"
        )));
    };
    check_native_str(text)?;
    Ok(Some(text))
}

fn optional_native_u64(
    fields: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<u64>, crate::engine::PermissionBlockReason> {
    use crate::engine::PermissionBlockReason;
    let Some(value) = fields.get(field).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let Some(num) = value.as_u64() else {
        return Err(PermissionBlockReason::InvalidShape(format!(
            "字段 {field} 必须为非负整数"
        )));
    };
    Ok(Some(num))
}

fn optional_native_bool(
    fields: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<bool>, crate::engine::PermissionBlockReason> {
    use crate::engine::PermissionBlockReason;
    let Some(value) = fields.get(field).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let Some(flag) = value.as_bool() else {
        return Err(PermissionBlockReason::InvalidShape(format!(
            "字段 {field} 必须为布尔值"
        )));
    };
    Ok(Some(flag))
}

fn optional_native_string_list<'a>(
    fields: &'a serde_json::Map<String, Value>,
    field: &str,
    allow_empty_item: bool,
) -> Result<Option<Vec<&'a str>>, crate::engine::PermissionBlockReason> {
    use crate::engine::PermissionBlockReason;
    let Some(value) = fields.get(field).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let Some(items) = value.as_array() else {
        return Err(PermissionBlockReason::InvalidShape(format!(
            "字段 {field} 必须为字符串数组"
        )));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(text) = item.as_str() else {
            return Err(PermissionBlockReason::InvalidShape(format!(
                "字段 {field} 数组元素必须为字符串"
            )));
        };
        if !allow_empty_item && text.is_empty() {
            return Err(PermissionBlockReason::InvalidShape(format!(
                "字段 {field} 数组元素不能为空"
            )));
        }
        check_native_str(text)?;
        out.push(text);
    }
    Ok(Some(out))
}

fn render_edit_summary(input: &Value) -> Result<String, crate::engine::PermissionBlockReason> {
    let fields = check_native_object(
        input,
        &["file_path", "old_string", "new_string", "replace_all"],
    )?;
    let file_path = required_native_str(fields, "file_path", false)?;
    let old_string = required_native_str(fields, "old_string", true)?;
    let new_string = required_native_str(fields, "new_string", true)?;
    let replace_all = optional_native_bool(fields, "replace_all")?.unwrap_or(false);
    Ok(format!(
        "Edit\n文件：{file_path}\n替换全部匹配：{replace_all}\n原内容：\n{old_string}\n新内容：\n{new_string}"
    ))
}

fn render_write_summary(input: &Value) -> Result<String, crate::engine::PermissionBlockReason> {
    let fields = check_native_object(input, &["file_path", "content"])?;
    let file_path = required_native_str(fields, "file_path", false)?;
    let content = required_native_str(fields, "content", true)?;
    Ok(format!("Write\n文件：{file_path}\n内容：\n{content}"))
}

fn render_shell_summary(
    kind: &str,
    input: &Value,
) -> Result<(String, Vec<String>), crate::engine::PermissionBlockReason> {
    let fields = check_native_object(
        input,
        &[
            "command",
            "description",
            "cwd",
            "timeout",
            "run_in_background",
            "dangerouslyDisableSandbox",
        ],
    )?;
    let command = required_native_str(fields, "command", false)?;
    let cwd = optional_native_str(fields, "cwd")?;
    let description = optional_native_str(fields, "description")?;
    let timeout = optional_native_u64(fields, "timeout")?;
    let run_in_background = optional_native_bool(fields, "run_in_background")?;
    let dangerously_disable_sandbox = optional_native_bool(fields, "dangerouslyDisableSandbox")?;
    let mut lines = vec![kind.to_owned(), format!("命令：{command}")];
    if let Some(cwd) = cwd {
        lines.push(format!("工作目录：{cwd}"));
    }
    if let Some(description) = description {
        lines.push(format!("说明：{description}"));
    }
    if let Some(timeout) = timeout {
        lines.push(format!("超时（毫秒）：{timeout}"));
    }
    if let Some(run_in_background) = run_in_background {
        lines.push(format!("后台执行：{run_in_background}"));
    }
    if let Some(dangerously_disable_sandbox) = dangerously_disable_sandbox {
        lines.push(format!("禁用沙箱：{dangerously_disable_sandbox}"));
    }
    let mut warnings = crate::engine::detect_command_risk_warnings(command);
    if dangerously_disable_sandbox == Some(true) {
        warnings.push(
            "本次命令申请禁用沙箱（dangerouslyDisableSandbox: true），批准后命令将在非沙箱环境中直接运行，可能影响工作区之外的系统配置或文件。".into(),
        );
    }
    Ok((lines.join("\n"), warnings))
}

fn render_read_summary(input: &Value) -> Result<String, crate::engine::PermissionBlockReason> {
    let fields = check_native_object(input, &["file_path", "offset", "limit", "pages"])?;
    let file_path = required_native_str(fields, "file_path", false)?;
    let offset = optional_native_u64(fields, "offset")?;
    let limit = optional_native_u64(fields, "limit")?;
    let pages = optional_native_str(fields, "pages")?;
    let mut lines = vec!["Read".to_owned(), format!("文件：{file_path}")];
    if let Some(offset) = offset {
        lines.push(format!("起始行：{offset}"));
    }
    if let Some(limit) = limit {
        lines.push(format!("行数：{limit}"));
    }
    if let Some(pages) = pages {
        lines.push(format!("页码：{pages}"));
    }
    Ok(lines.join("\n"))
}

fn render_glob_summary(input: &Value) -> Result<String, crate::engine::PermissionBlockReason> {
    let fields = check_native_object(input, &["pattern", "path"])?;
    let pattern = required_native_str(fields, "pattern", false)?;
    let path = optional_native_str(fields, "path")?;
    let mut lines = vec!["Glob".to_owned(), format!("模式：{pattern}")];
    if let Some(path) = path {
        lines.push(format!("路径：{path}"));
    }
    Ok(lines.join("\n"))
}

fn render_grep_summary(input: &Value) -> Result<String, crate::engine::PermissionBlockReason> {
    let fields = check_native_object(
        input,
        &[
            "pattern",
            "path",
            "glob",
            "type",
            "output_mode",
            "head_limit",
            "offset",
            "multiline",
            "context",
            "-A",
            "-B",
            "-C",
            "-n",
            "-i",
        ],
    )?;
    let pattern = required_native_str(fields, "pattern", false)?;
    let path = optional_native_str(fields, "path")?;
    let glob = optional_native_str(fields, "glob")?;
    let file_type = optional_native_str(fields, "type")?;
    let output_mode = optional_native_str(fields, "output_mode")?;
    let head_limit = optional_native_u64(fields, "head_limit")?;
    let offset = optional_native_u64(fields, "offset")?;
    let multiline = optional_native_bool(fields, "multiline")?;
    let context = optional_native_u64(fields, "context")?;
    let after_context = optional_native_u64(fields, "-A")?;
    let before_context = optional_native_u64(fields, "-B")?;
    let around_context = optional_native_u64(fields, "-C")?;
    let line_numbers = optional_native_bool(fields, "-n")?;
    let case_insensitive = optional_native_bool(fields, "-i")?;
    let mut lines = vec!["Grep".to_owned(), format!("模式：{pattern}")];
    if let Some(path) = path {
        lines.push(format!("路径：{path}"));
    }
    if let Some(glob) = glob {
        lines.push(format!("文件过滤：{glob}"));
    }
    if let Some(file_type) = file_type {
        lines.push(format!("文件类型：{file_type}"));
    }
    if let Some(output_mode) = output_mode {
        lines.push(format!("输出模式：{output_mode}"));
    }
    if let Some(head_limit) = head_limit {
        lines.push(format!("结果上限：{head_limit}"));
    }
    if let Some(offset) = offset {
        lines.push(format!("跳过条数：{offset}"));
    }
    if let Some(multiline) = multiline {
        lines.push(format!("跨行匹配：{multiline}"));
    }
    if let Some(context) = context {
        lines.push(format!("上下文行数：{context}"));
    }
    if let Some(after_context) = after_context {
        lines.push(format!("后文行数（-A）：{after_context}"));
    }
    if let Some(before_context) = before_context {
        lines.push(format!("前文行数（-B）：{before_context}"));
    }
    if let Some(around_context) = around_context {
        lines.push(format!("前后文行数（-C）：{around_context}"));
    }
    if let Some(line_numbers) = line_numbers {
        lines.push(format!("显示行号（-n）：{line_numbers}"));
    }
    if let Some(case_insensitive) = case_insensitive {
        lines.push(format!("忽略大小写（-i）：{case_insensitive}"));
    }
    Ok(lines.join("\n"))
}

fn render_ls_summary(input: &Value) -> Result<String, crate::engine::PermissionBlockReason> {
    let fields = check_native_object(input, &["path", "ignore"])?;
    let path = required_native_str(fields, "path", false)?;
    let ignore = optional_native_string_list(fields, "ignore", false)?;
    let mut lines = vec!["LS".to_owned(), format!("路径：{path}")];
    if let Some(ignore) = ignore {
        if ignore.is_empty() {
            lines.push("忽略：（无）".into());
        } else {
            lines.push(format!("忽略：{}", ignore.join("，")));
        }
    }
    Ok(lines.join("\n"))
}

fn render_notebook_edit_summary(
    input: &Value,
) -> Result<String, crate::engine::PermissionBlockReason> {
    let fields = check_native_object(
        input,
        &[
            "notebook_path",
            "new_source",
            "cell_id",
            "cell_type",
            "edit_mode",
        ],
    )?;
    let notebook_path = required_native_str(fields, "notebook_path", false)?;
    let new_source = required_native_str(fields, "new_source", true)?;
    let cell_id = optional_native_str(fields, "cell_id")?;
    let cell_type = optional_native_str(fields, "cell_type")?;
    let edit_mode = optional_native_str(fields, "edit_mode")?;
    let mut lines = vec![
        "NotebookEdit".to_owned(),
        format!("笔记本：{notebook_path}"),
    ];
    if let Some(cell_id) = cell_id {
        lines.push(format!("单元格：{cell_id}"));
    }
    if let Some(cell_type) = cell_type {
        lines.push(format!("单元格类型：{cell_type}"));
    }
    if let Some(edit_mode) = edit_mode {
        lines.push(format!("编辑模式：{edit_mode}"));
    }
    lines.push(format!("新内容：\n{new_source}"));
    Ok(lines.join("\n"))
}

fn render_web_search_summary(
    input: &Value,
) -> Result<String, crate::engine::PermissionBlockReason> {
    let fields = check_native_object(input, &["query", "allowed_domains", "blocked_domains"])?;
    let query = required_native_str(fields, "query", false)?;
    let allowed_domains = optional_native_string_list(fields, "allowed_domains", false)?;
    let blocked_domains = optional_native_string_list(fields, "blocked_domains", false)?;
    let mut lines = vec!["WebSearch".to_owned(), format!("查询：{query}")];
    if let Some(allowed_domains) = allowed_domains {
        if allowed_domains.is_empty() {
            lines.push("允许域名：（无）".into());
        } else {
            lines.push(format!("允许域名：{}", allowed_domains.join("，")));
        }
    }
    if let Some(blocked_domains) = blocked_domains {
        if blocked_domains.is_empty() {
            lines.push("屏蔽域名：（无）".into());
        } else {
            lines.push(format!("屏蔽域名：{}", blocked_domains.join("，")));
        }
    }
    Ok(lines.join("\n"))
}

fn render_web_fetch_summary(input: &Value) -> Result<String, crate::engine::PermissionBlockReason> {
    let fields = check_native_object(input, &["url", "prompt"])?;
    let url = required_native_str(fields, "url", false)?;
    // Reject embedded userinfo (`user:pass@host`) or query key=value params
    // even when a URL omits an explicit `://` scheme.
    let authority = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    if authority.contains('@')
        || url
            .split_once('?')
            .is_some_and(|(_, query)| query.contains('='))
    {
        return Err(crate::engine::PermissionBlockReason::Sensitive);
    }
    let prompt = required_native_str(fields, "prompt", true)?;
    Ok(format!("WebFetch\n链接：{url}\n提示：{prompt}"))
}

#[cfg(test)]
mod tests {
    use super::{fine_proof_matches, parse_payload_fine_domains};
    use crate::{
        AgentInstance, AgentRuntime, Approval, Availability, ChannelContext, ChannelFactory,
        CollaborationError, ControlMode, NativeChannel, ProjectController, WorkerAssignment,
    };
    use prismlab_application::{
        ApprovalDomain, Command, CommandRequest, DomainApprovalPolicy, FineRuleGrant,
        FineTestCommand, FineToolRules, GranularApprovalDomains, Requirements, Target,
    };
    use prismlab_domain::{ProjectId, TaskId};
    use prismlab_host::{WorkspaceLease, classify_approval_domain, match_fine_tool_with_domains};
    use serde_json::{Value, json};
    use std::{
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_UNIT: AtomicU64 = AtomicU64::new(1);

    struct UnitController {
        owner: ProjectController,
        root: PathBuf,
    }

    impl Drop for UnitController {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[derive(Debug)]
    struct NoChannels;

    impl ChannelFactory for NoChannels {
        fn availability(&self, _: &AgentInstance) -> Availability {
            Availability {
                availability: "available",
                detail: None,
            }
        }

        fn start(
            &mut self,
            _: &ChannelContext,
        ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
            Err(CollaborationError::Unsupported)
        }
    }

    fn unit_controller(mode: ControlMode, worker_runtime: AgentRuntime) -> UnitController {
        let root = std::env::temp_dir().join(format!(
            "prismlab-fine-rules-unit-{}-{}",
            std::process::id(),
            NEXT_UNIT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("work/src")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();
        let mut owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(NoChannels),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();
        owner
            .conversation
            .decide("setup-unit", None, &("setup", mode), |state| {
                state.mode = mode;
                state.instances.insert(
                    "worker".into(),
                    AgentInstance {
                        instance_id: "worker".into(),
                        version: 1,
                        label: "Worker".into(),
                        runtime: worker_runtime.clone(),
                        model: None,
                        role_description: None,
                        reasoning_effort: None,
                        service_tier: None,
                        fast_mode: None,
                        ultracode: None,
                        reasoning_native_reset: false,
                        profile: Some(json!({})),
                    },
                );
                Ok(())
            })
            .unwrap();
        UnitController { owner, root }
    }

    fn create_task_with_rules(owner: &mut ProjectController, task: &str, rules: FineToolRules) {
        let credential = owner.task_action_credential(None).unwrap();
        owner
            .application
            .execute(
                &credential,
                CommandRequest {
                    id: format!("create-{task}"),
                    task_id: TaskId::new(task).unwrap(),
                    expected_version: Some(0),
                    command: Command::Create {
                        coordinator: None,
                        requirements: Requirements {
                            goal: "goal".into(),
                            work_scope: "src".into(),
                            deliverables: vec!["output".into()],
                            acceptance_criteria: vec!["passes".into()],
                            fine_rules: Some(rules),
                        },
                    },
                },
            )
            .unwrap();
    }

    fn insert_dispatch_approval(
        owner: &mut ProjectController,
        approval_id: &str,
        task: &str,
        grant: &str,
        revision: u32,
    ) -> Approval {
        let approval = Approval {
            id: approval_id.into(),
            task_id: Some(task.into()),
            instance_id: "worker".into(),
            kind: "dispatch".into(),
            summary: "dispatch".into(),
            payload: json!({
                "task": task,
                "run": format!("run-{approval_id}"),
                "grant": grant,
                "instance": "worker",
                "call": approval_id,
                "revision": revision,
                "version": 1,
            }),
            decision: None,
        };
        owner
            .conversation
            .decide(
                &format!("seed-{approval_id}"),
                None,
                &approval_id,
                |state| {
                    state.approvals.insert(approval_id.into(), approval.clone());
                    Ok(())
                },
            )
            .unwrap();
        approval
    }

    fn rules_only_domains() -> GranularApprovalDomains {
        GranularApprovalDomains {
            rules: DomainApprovalPolicy::AllowInScope,
            sandbox: DomainApprovalPolicy::Ask,
            ..GranularApprovalDomains::all_ask()
        }
    }

    fn sandbox_only_domains() -> GranularApprovalDomains {
        GranularApprovalDomains {
            rules: DomainApprovalPolicy::Ask,
            sandbox: DomainApprovalPolicy::AllowInScope,
            ..GranularApprovalDomains::all_ask()
        }
    }

    #[test]
    fn parse_payload_fine_domains_handles_absent_valid_and_corrupt_values() {
        assert_eq!(parse_payload_fine_domains(&json!({})).unwrap(), None);
        assert_eq!(
            parse_payload_fine_domains(&json!({"fine_domains": null})).unwrap(),
            None
        );
        let narrowed = rules_only_domains();
        assert_eq!(
            parse_payload_fine_domains(&json!({"fine_domains": narrowed})).unwrap(),
            Some(narrowed)
        );
        assert_eq!(
            parse_payload_fine_domains(&json!({"fine_domains": {"unknown": "ask"}})),
            Err(CollaborationError::CorruptStore)
        );
        assert_eq!(
            parse_payload_fine_domains(&json!({"fine_domains": "bad"})),
            Err(CollaborationError::CorruptStore)
        );
    }

    #[test]
    fn d1_default_inherits_last_approved_task_approved_grant_across_revisions() {
        let mut unit = unit_controller(ControlMode::Fine, AgentRuntime::Claude);
        let task = TaskId::new("task-d1").unwrap();
        let scoped = FineToolRules::TaskApproved {
            edit_roots: vec!["src".into()],
            test_commands: vec![FineTestCommand {
                directory: ".".into(),
                command: "cargo test --offline".into(),
            }],
        };
        create_task_with_rules(&mut unit.owner, task.as_str(), scoped.clone());
        assert_eq!(
            unit.owner.default_fine_domains(&task, &scoped).unwrap(),
            GranularApprovalDomains::task_approved_default()
        );

        let credential = unit.owner.task_action_credential(None).unwrap();
        let narrowed = rules_only_domains();
        let grant_1 = unit
            .owner
            .execution_fine_grant(
                &task,
                "grant-1",
                1,
                "worker",
                ControlMode::Fine,
                None,
                Some(narrowed),
            )
            .unwrap()
            .unwrap();
        assert_eq!(grant_1.domains, Some(narrowed));
        unit.owner
            .application
            .execute_approved(
                &credential,
                CommandRequest {
                    id: "auth-1".into(),
                    task_id: task.clone(),
                    expected_version: Some(1),
                    command: Command::Authorize {
                        authorization: "grant-1".into(),
                        revision: 1,
                        instance: "worker".into(),
                        target: Target::NewRun,
                    },
                },
                None,
                None,
                Some(grant_1),
            )
            .unwrap();
        // Last approved grant narrowed sandbox -> D1 default preserves narrowing.
        assert_eq!(
            unit.owner.default_fine_domains(&task, &scoped).unwrap(),
            narrowed
        );

        // Dispatch run-1 and revise to AllAsk on r2; AllAsk rules force all_ask,
        // while a later TaskApproved revision still inherits the last TaskApproved narrowing.
        let version = unit.owner.application.task(&task).unwrap().version;
        unit.owner
            .application
            .execute(
                &credential,
                CommandRequest {
                    id: "dispatch-1".into(),
                    task_id: task.clone(),
                    expected_version: Some(version),
                    command: Command::Dispatch {
                        run: "run-1".into(),
                        authorization: "grant-1".into(),
                        retry: None,
                    },
                },
            )
            .unwrap();
        let version = unit.owner.application.task(&task).unwrap().version;
        unit.owner
            .application
            .execute(
                &credential,
                CommandRequest {
                    id: "revise-r2".into(),
                    task_id: task.clone(),
                    expected_version: Some(version),
                    command: Command::Revise {
                        revision: 1,
                        requirements: Requirements {
                            goal: "goal r2".into(),
                            work_scope: "src".into(),
                            deliverables: vec!["output".into()],
                            acceptance_criteria: vec!["passes".into()],
                            fine_rules: Some(FineToolRules::AllAsk {}),
                        },
                        reason: "all ask".into(),
                    },
                },
            )
            .unwrap();
        let grant_2 = unit
            .owner
            .execution_fine_grant(&task, "grant-2", 2, "worker", ControlMode::Fine, None, None)
            .unwrap()
            .unwrap();
        assert_eq!(grant_2.domains, Some(GranularApprovalDomains::all_ask()));
        let version = unit.owner.application.task(&task).unwrap().version;
        unit.owner
            .application
            .execute_approved(
                &credential,
                CommandRequest {
                    id: "auth-2".into(),
                    task_id: task.clone(),
                    expected_version: Some(version),
                    command: Command::Authorize {
                        authorization: "grant-2".into(),
                        revision: 2,
                        instance: "worker".into(),
                        target: Target::ExistingRun("run-1".into()),
                    },
                },
                None,
                None,
                Some(grant_2),
            )
            .unwrap();
        assert_eq!(
            unit.owner
                .default_fine_domains(&task, &FineToolRules::AllAsk {})
                .unwrap(),
            GranularApprovalDomains::all_ask()
        );
        assert_eq!(
            unit.owner.default_fine_domains(&task, &scoped).unwrap(),
            narrowed
        );

        // Choosing a different TaskApproved domain set on r3 updates the D1 default.
        let version = unit.owner.application.task(&task).unwrap().version;
        unit.owner
            .application
            .execute(
                &credential,
                CommandRequest {
                    id: "revise-r3".into(),
                    task_id: task.clone(),
                    expected_version: Some(version),
                    command: Command::Revise {
                        revision: 2,
                        requirements: Requirements {
                            goal: "goal r3".into(),
                            work_scope: "src".into(),
                            deliverables: vec!["output".into()],
                            acceptance_criteria: vec!["passes".into()],
                            fine_rules: Some(scoped.clone()),
                        },
                        reason: "back to scoped".into(),
                    },
                },
            )
            .unwrap();
        let sandbox_only = sandbox_only_domains();
        let grant_3 = unit
            .owner
            .execution_fine_grant(
                &task,
                "grant-3",
                3,
                "worker",
                ControlMode::Fine,
                None,
                Some(sandbox_only),
            )
            .unwrap()
            .unwrap();
        let version = unit.owner.application.task(&task).unwrap().version;
        unit.owner
            .application
            .execute_approved(
                &credential,
                CommandRequest {
                    id: "auth-3".into(),
                    task_id: task.clone(),
                    expected_version: Some(version),
                    command: Command::Authorize {
                        authorization: "grant-3".into(),
                        revision: 3,
                        instance: "worker".into(),
                        target: Target::ExistingRun("run-1".into()),
                    },
                },
                None,
                None,
                Some(grant_3),
            )
            .unwrap();
        assert_eq!(
            unit.owner.default_fine_domains(&task, &scoped).unwrap(),
            sandbox_only
        );
    }

    #[test]
    fn choose_and_inspect_fine_domains_validate_replay_and_respect_committed_grants() {
        let mut unit = unit_controller(ControlMode::Fine, AgentRuntime::Claude);
        let task = TaskId::new("task-choose").unwrap();
        let scoped = FineToolRules::TaskApproved {
            edit_roots: vec!["src".into()],
            test_commands: vec![FineTestCommand {
                directory: ".".into(),
                command: "cargo test --offline".into(),
            }],
        };
        create_task_with_rules(&mut unit.owner, task.as_str(), scoped.clone());
        let approval =
            insert_dispatch_approval(&mut unit.owner, "call-1", task.as_str(), "grant-1", 1);

        assert_eq!(
            unit.owner.approval_fine_domains(&approval).unwrap(),
            Some((GranularApprovalDomains::task_approved_default(), true))
        );

        // Reject fixed sensitive domains.
        let invalid = GranularApprovalDomains {
            skill: DomainApprovalPolicy::AllowInScope,
            ..GranularApprovalDomains::task_approved_default()
        };
        assert_eq!(
            unit.owner.choose_fine_domains("cmd-bad", "call-1", invalid),
            Err(CollaborationError::InvalidInput)
        );

        // Record narrowed choice; idempotent replay succeeds, conflict rejects.
        let narrowed = rules_only_domains();
        unit.owner
            .choose_fine_domains("cmd-1", "call-1", narrowed)
            .unwrap();
        unit.owner
            .choose_fine_domains("cmd-1", "call-1", narrowed)
            .unwrap();
        assert_eq!(
            unit.owner
                .choose_fine_domains("cmd-1", "call-1", sandbox_only_domains()),
            Err(CollaborationError::IdempotencyConflict)
        );
        let updated = unit.owner.state().unwrap().approvals["call-1"].clone();
        assert_eq!(
            unit.owner.approval_fine_domains(&updated).unwrap(),
            Some((narrowed, true))
        );

        // Before commit, a new command_id may update the choice.
        let sandbox_only = sandbox_only_domains();
        unit.owner
            .choose_fine_domains("cmd-2", "call-1", sandbox_only)
            .unwrap();
        let updated = unit.owner.state().unwrap().approvals["call-1"].clone();
        assert_eq!(
            unit.owner.approval_fine_domains(&updated).unwrap(),
            Some((sandbox_only, true))
        );

        // Commit the grant; afterward, matching domains succeed and differing ones fail.
        let credential = unit.owner.task_action_credential(None).unwrap();
        let chosen = parse_payload_fine_domains(&updated.payload).unwrap();
        let grant = unit
            .owner
            .execution_fine_grant(
                &task,
                "grant-1",
                1,
                "worker",
                ControlMode::Fine,
                None,
                chosen,
            )
            .unwrap()
            .unwrap();
        assert_eq!(grant.domains, Some(sandbox_only));
        unit.owner
            .application
            .execute_approved(
                &credential,
                CommandRequest {
                    id: "auth-1".into(),
                    task_id: task.clone(),
                    expected_version: Some(1),
                    command: Command::Authorize {
                        authorization: "grant-1".into(),
                        revision: 1,
                        instance: "worker".into(),
                        target: Target::NewRun,
                    },
                },
                None,
                None,
                Some(grant),
            )
            .unwrap();

        unit.owner
            .choose_fine_domains("cmd-3", "call-1", sandbox_only)
            .unwrap();
        assert_eq!(
            unit.owner.choose_fine_domains("cmd-4", "call-1", narrowed),
            Err(CollaborationError::InvalidTransition)
        );
        assert_eq!(
            unit.owner
                .approval_fine_domains(&unit.owner.state().unwrap().approvals["call-1"])
                .unwrap(),
            Some((sandbox_only, true))
        );

        // Verify fine_context reflects rules=ask, sandbox=allow_in_scope.
        let context = unit
            .owner
            .fine_context(&WorkerAssignment {
                task_id: task.as_str().into(),
                run_id: "run-call-1".into(),
                revision: 1,
                authorization_id: "grant-1".into(),
                instance_id: "worker".into(),
                session_id: None,
            })
            .unwrap();
        assert!(context.contains("Read and Edit require individual approval"));
        assert!(context.contains("cargo test --offline"));
        assert!(!context.contains("Read of an ordinary local path is preapproved."));

        // Verify Codex executor reports fine_preapproval = false and AllAsk/Automatic report None.
        let mut codex_unit = unit_controller(ControlMode::Fine, AgentRuntime::Codex);
        create_task_with_rules(&mut codex_unit.owner, "task-codex", scoped);
        let codex_approval = insert_dispatch_approval(
            &mut codex_unit.owner,
            "call-codex",
            "task-codex",
            "grant-codex",
            1,
        );
        assert_eq!(
            codex_unit
                .owner
                .approval_fine_domains(&codex_approval)
                .unwrap(),
            Some((GranularApprovalDomains::task_approved_default(), false))
        );

        create_task_with_rules(
            &mut codex_unit.owner,
            "task-all-ask",
            FineToolRules::AllAsk {},
        );
        let all_ask_approval = insert_dispatch_approval(
            &mut codex_unit.owner,
            "call-all-ask",
            "task-all-ask",
            "grant-all-ask",
            1,
        );
        assert_eq!(
            codex_unit
                .owner
                .approval_fine_domains(&all_ask_approval)
                .unwrap(),
            None
        );
        assert_eq!(
            codex_unit
                .owner
                .choose_fine_domains("cmd-widen", "call-all-ask", narrowed),
            Err(CollaborationError::InvalidInput)
        );

        let mut auto_unit = unit_controller(ControlMode::Automatic, AgentRuntime::Claude);
        create_task_with_rules(
            &mut auto_unit.owner,
            "task-auto",
            FineToolRules::task_default(),
        );
        let auto_approval = insert_dispatch_approval(
            &mut auto_unit.owner,
            "call-auto",
            "task-auto",
            "grant-auto",
            1,
        );
        assert_eq!(
            auto_unit
                .owner
                .approval_fine_domains(&auto_approval)
                .unwrap(),
            None
        );
        assert_eq!(
            auto_unit
                .owner
                .choose_fine_domains("cmd-auto", "call-auto", narrowed),
            Err(CollaborationError::InvalidInput)
        );

        // Verify fine_context when rules=allow_in_scope and sandbox=ask lists tests as ask-first.
        let mut sandbox_ask_unit = unit_controller(ControlMode::Fine, AgentRuntime::Claude);
        let task_sa = TaskId::new("task-sa").unwrap();
        let rules_sa = FineToolRules::TaskApproved {
            edit_roots: vec!["src".into()],
            test_commands: vec![FineTestCommand {
                directory: ".".into(),
                command: "cargo test --offline".into(),
            }],
        };
        create_task_with_rules(
            &mut sandbox_ask_unit.owner,
            task_sa.as_str(),
            rules_sa.clone(),
        );
        let cred = sandbox_ask_unit.owner.task_action_credential(None).unwrap();
        let grant_sa = FineRuleGrant {
            authorization_id: "grant-sa".into(),
            revision: 1,
            instance_id: "worker".into(),
            workspace: sandbox_ask_unit.root.join("work"),
            rules: rules_sa,
            domains: Some(narrowed),
        };
        sandbox_ask_unit
            .owner
            .application
            .execute_approved(
                &cred,
                CommandRequest {
                    id: "auth-sa".into(),
                    task_id: task_sa.clone(),
                    expected_version: Some(1),
                    command: Command::Authorize {
                        authorization: "grant-sa".into(),
                        revision: 1,
                        instance: "worker".into(),
                        target: Target::NewRun,
                    },
                },
                None,
                None,
                Some(grant_sa),
            )
            .unwrap();
        let context_sa = sandbox_ask_unit
            .owner
            .fine_context(&WorkerAssignment {
                task_id: task_sa.as_str().into(),
                run_id: "run-sa".into(),
                revision: 1,
                authorization_id: "grant-sa".into(),
                instance_id: "worker".into(),
                session_id: None,
            })
            .unwrap();
        assert!(context_sa.contains("Read of an ordinary local path is preapproved."));
        assert!(
            context_sa
                .contains("including the listed test commands below, require individual approval")
        );
        assert!(context_sa.contains("cargo test --offline"));
    }

    #[test]
    fn supported_fine_tools_use_their_granular_approval_domains() {
        for kind in ["Read", "Edit"] {
            assert_eq!(
                classify_approval_domain(kind, &Value::Null),
                ApprovalDomain::Rules
            );
        }
        assert_eq!(
            classify_approval_domain("Bash", &Value::Null),
            ApprovalDomain::Sandbox
        );
        assert_eq!(
            serde_json::to_value(ApprovalDomain::Rules).unwrap(),
            json!("rules")
        );
        assert_eq!(
            serde_json::to_value(ApprovalDomain::Sandbox).unwrap(),
            json!("sandbox")
        );
    }

    #[test]
    fn unsupported_tools_remain_fail_closed_under_task_approved_rules() {
        let rules = FineToolRules::task_default();
        let domains = rules.default_domains();
        for (kind, expected_domain) in [
            ("Skill", ApprovalDomain::Skill),
            ("WebFetch", ApprovalDomain::RequestPermissions),
            ("mcp__server__tool", ApprovalDomain::McpElicitations),
            ("unknown-tool", ApprovalDomain::RequestPermissions),
        ] {
            let input = json!({});
            let domain = classify_approval_domain(kind, &input);
            assert_eq!(domain, expected_domain);
            assert!(!domains.allows(domain));
            assert_eq!(
                match_fine_tool_with_domains(&rules, &domains, Path::new("."), kind, &input),
                None,
                "{kind} must stay ask-first"
            );
        }
    }

    #[test]
    fn legacy_fine_proofs_match_only_after_removing_the_new_domain_field() {
        let legacy = json!({
            "authorization_id": "auth-1",
            "revision": 2,
            "rule": "read",
            "input": {"file_path": "notes.md"}
        });
        let current = json!({
            "authorization_id": "auth-1",
            "revision": 2,
            "rule": "read",
            "domain": "rules",
            "input": {"file_path": "notes.md"}
        });

        assert!(fine_proof_matches(&legacy, &current));
        assert!(!fine_proof_matches(
            &legacy,
            &json!({
                "authorization_id": "auth-1",
                "revision": 2,
                "rule": "read",
                "domain": "sandbox",
                "input": {"file_path": "notes.md"}
            })
        ));
        assert!(!fine_proof_matches(
            &json!({"domain": "rules"}),
            &json!({"domain": "sandbox"})
        ));
    }

    #[test]
    fn native_permission_summary_covers_all_structured_tools_crlf_and_high_risk_warnings() {
        let edit = super::native_permission_summary(
            "Edit",
            &json!({
                "file_path": "D:\\work\\a.rs",
                "old_string": "let a = 1;\r\n",
                "new_string": "let a = 2;\r\n",
                "replace_all": false
            }),
        )
        .unwrap();
        assert!(edit.allow_available && !edit.high_risk, "{}", edit.summary);
        assert!(edit.summary.contains("let a = 2;\r\n"));

        let write = super::native_permission_summary(
            "Write",
            &json!({
                "file_path": "D:\\work\\empty.md",
                "content": ""
            }),
        )
        .unwrap();
        assert!(
            write.allow_available && !write.high_risk,
            "{}",
            write.summary
        );
        assert_eq!(write.summary, "Write\n文件：D:\\work\\empty.md\n内容：\n");

        let ps = super::native_permission_summary(
            "PowerShell",
            &json!({
                "command": "Write-Output \"a=1\"\r\nGet-ChildItem | ? { $_.Length -gt 0 }",
                "cwd": "D:\\work"
            }),
        )
        .unwrap();
        assert!(ps.allow_available && !ps.high_risk, "{}", ps.summary);
        assert!(ps.summary.contains("工作目录：D:\\work"));

        let glob = super::native_permission_summary(
            "Glob",
            &json!({"pattern": "**/*.rs", "path": "crates/prismlab-collaboration"}),
        )
        .unwrap();
        assert!(glob.allow_available && !glob.high_risk, "{}", glob.summary);
        assert!(
            glob.summary.contains("模式：**/*.rs")
                && glob.summary.contains("路径：crates/prismlab-collaboration")
        );

        let grep = super::native_permission_summary(
            "Grep",
            &json!({
                "pattern": "native_permission_summary",
                "path": "crates",
                "glob": "*.rs",
                "type": "rust",
                "output_mode": "content",
                "head_limit": 20,
                "offset": 0,
                "multiline": true,
                "context": 2,
                "-A": 3,
                "-B": 1,
                "-C": 2,
                "-n": true,
                "-i": false
            }),
        )
        .unwrap();
        assert!(grep.allow_available && !grep.high_risk, "{}", grep.summary);
        assert!(grep.summary.contains("模式：native_permission_summary"));
        assert!(grep.summary.contains("后文行数（-A）：3"));
        assert!(grep.summary.contains("显示行号（-n）：true"));

        let ls = super::native_permission_summary(
            "LS",
            &json!({"path": "D:\\work", "ignore": ["target", "node_modules"]}),
        )
        .unwrap();
        assert!(ls.allow_available && !ls.high_risk, "{}", ls.summary);
        assert!(
            ls.summary.contains("路径：D:\\work")
                && ls.summary.contains("忽略：target，node_modules")
        );

        let nb = super::native_permission_summary(
            "NotebookEdit",
            &json!({
                "notebook_path": "D:\\work\\exp.ipynb",
                "new_source": "x = 1\r\nprint(x)",
                "cell_id": "cell-1",
                "cell_type": "code",
                "edit_mode": "replace"
            }),
        )
        .unwrap();
        assert!(nb.allow_available && !nb.high_risk, "{}", nb.summary);
        assert!(
            nb.summary.contains("笔记本：D:\\work\\exp.ipynb")
                && nb.summary.contains("x = 1\r\nprint(x)")
        );

        let search = super::native_permission_summary(
            "WebSearch",
            &json!({
                "query": "rust serde_json Value",
                "allowed_domains": ["docs.rs"],
                "blocked_domains": ["spam.invalid"]
            }),
        )
        .unwrap();
        assert!(
            search.allow_available && !search.high_risk,
            "{}",
            search.summary
        );
        assert!(
            search.summary.contains("查询：rust serde_json Value")
                && search.summary.contains("允许域名：docs.rs")
        );

        let fetch = super::native_permission_summary(
            "WebFetch",
            &json!({
                "url": "https://docs.rs/serde/latest/serde/",
                "prompt": "Extract top-level API overview"
            }),
        )
        .unwrap();
        assert!(
            fetch.allow_available && !fetch.high_risk,
            "{}",
            fetch.summary
        );
        assert!(
            fetch
                .summary
                .contains("链接：https://docs.rs/serde/latest/serde/")
        );
        assert!(
            fetch
                .summary
                .contains("提示：Extract top-level API overview")
        );

        let missing_prompt = super::native_permission_summary(
            "WebFetch",
            &json!({"url": "https://docs.rs/serde/latest/serde/"}),
        )
        .unwrap();
        assert!(
            missing_prompt.allow_available && missing_prompt.high_risk,
            "{}",
            missing_prompt.summary
        );
        assert!(!missing_prompt.risk_warnings.is_empty());
        assert!(
            missing_prompt.summary.contains("prompt")
                && missing_prompt.summary.contains("参数预览（已脱敏）")
        );

        let userinfo_fetch = super::native_permission_summary(
            "WebFetch",
            &json!({"url": "user:opaque-val@example.invalid/page", "prompt": "read"}),
        )
        .unwrap();
        assert!(
            userinfo_fetch.allow_available && userinfo_fetch.high_risk,
            "{}",
            userinfo_fetch.summary
        );
        assert!(
            userinfo_fetch.summary.contains("凭据")
                && !userinfo_fetch.summary.contains("opaque-val")
                && userinfo_fetch
                    .risk_warnings
                    .iter()
                    .all(|warning| !warning.contains("opaque-val"))
        );

        let destructive_bash =
            super::native_permission_summary("Bash", &json!({"command": "rm -rf ./tmp-build"}))
                .unwrap();
        assert!(destructive_bash.allow_available && destructive_bash.high_risk);
        assert!(
            destructive_bash
                .risk_warnings
                .iter()
                .any(|w| w.contains("递归或强制删除"))
        );

        let destructive_ps = super::native_permission_summary(
            "PowerShell",
            &json!({"command": "Remove-Item -Path ./tmp -Recurse -Force"}),
        )
        .unwrap();
        assert!(destructive_ps.allow_available && destructive_ps.high_risk);
        assert!(
            destructive_ps
                .risk_warnings
                .iter()
                .any(|w| w.contains("递归或强制删除"))
        );

        let unsandboxed_bash = super::native_permission_summary(
            "Bash",
            &json!({"command": "cargo test --offline", "dangerouslyDisableSandbox": true}),
        )
        .unwrap();
        assert!(unsandboxed_bash.allow_available && unsandboxed_bash.high_risk);
        assert!(
            unsandboxed_bash
                .risk_warnings
                .iter()
                .any(|w| w.contains("禁用沙箱"))
        );
    }
}
