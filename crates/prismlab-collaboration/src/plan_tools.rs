//! Coordinator plans use the same records and task transactions as the workbench.
use std::collections::BTreeMap;

use prismlab_application::{
    PlanCommand, PlanDefinition, PlanState, PlanTask, PlanView, customization_version,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{CollaborationError as E, *};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavePlan {
    plan_id: String,
    expected_version: String,
    definition: PlanDefinition,
    role_bindings: BTreeMap<String, String>,
}

impl SavePlan {
    fn command(self) -> Result<(String, u64, PlanCommand), E> {
        let version = if self.expected_version == "0" {
            0
        } else {
            customization_version(&self.expected_version).map_err(app_error)?
        };
        let command = if version == 0 {
            PlanCommand::Create {
                template_ref: None,
                definition: self.definition,
                role_bindings: self.role_bindings,
            }
        } else {
            PlanCommand::Update {
                definition: self.definition,
                role_bindings: self.role_bindings,
            }
        };
        Ok((self.plan_id, version, command))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateTasks {
    plan_id: String,
    expected_version: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    rule_refs: BTreeMap<String, prismlab_application::DispatchRuleRef>,
}

#[derive(Deserialize, Serialize)]
struct PlanIntent {
    coordinator: String,
    plan: PlanView,
    tasks: Vec<PlanTask>,
    requires_approval: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    rule_refs: BTreeMap<String, prismlab_application::DispatchRuleRef>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    rule_exception: bool,
}

impl PlanIntent {
    fn command(&self) -> PlanCommand {
        if !self.rule_refs.is_empty() {
            return PlanCommand::MaterializeWithRules {
                coordinator: Some(self.coordinator.clone()),
                tasks: self.tasks.clone(),
                rule_refs: self.rule_refs.clone(),
            };
        }
        PlanCommand::Materialize {
            coordinator: Some(self.coordinator.clone()),
            tasks: self.tasks.clone(),
        }
    }
    fn version(&self) -> Result<u64, E> {
        customization_version(&self.plan.version).map_err(app_error)
    }
}

impl ProjectController {
    fn plan_team(&self, plan: &PlanView) -> Result<(), E> {
        let state = self.state()?;
        if plan
            .role_bindings
            .values()
            .any(|id| !state.instances.contains_key(id) || !self.in_team(&state, id))
        {
            return Err(E::Forbidden);
        }
        Ok(())
    }

    pub(crate) fn plan_tool(
        &mut self,
        call: &str,
        name: &str,
        args: Value,
        coordinator: &str,
    ) -> Result<Value, E> {
        if name == "lab_plan_status" {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Read {
                plan_id: Option<String>,
            }
            let request: Read = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
            return if let Some(id) = request.plan_id {
                Ok(json!(self.application.plan(&id).map_err(app_error)?))
            } else {
                let plans = self.application.plans().map_err(app_error)?;
                let items = plans.iter().take(50).map(|plan| json!({
                    "plan_id":plan.plan_id,"version":plan.version,"name":plan.definition.name,
                    "state":plan.state,"steps":plan.definition.steps.len(),"tasks":plan.tasks,"created_by":plan.created_by
                })).collect::<Vec<_>>();
                Ok(json!({"plans":items,"total":plans.len(),"truncated":plans.len()>items.len()}))
            };
        }
        self.coordinator_tool_admission(call, coordinator)?;
        if name == "lab_save_plan" {
            let request: SavePlan = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
            let state = self.state()?;
            if request
                .role_bindings
                .values()
                .any(|id| !state.instances.contains_key(id) || !self.in_team(&state, id))
            {
                return Err(E::Forbidden);
            }
            let (id, version, command) = request.command()?;
            let plan = self.change_plan_with_member_source(
                call,
                &id,
                version,
                command,
                Some(coordinator),
                Some(call),
            )?;
            return Ok(json!(plan));
        }
        let request: CreateTasks = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
        let version = customization_version(&request.expected_version).map_err(app_error)?;
        let key = format!("{call}-plan-intent");
        let intent: PlanIntent = if let Some(saved) = self
            .conversation
            .begin_tool(&key, &(coordinator, &request))?
        {
            serde_json::from_value(saved).map_err(|_| E::CorruptStore)?
        } else {
            let plan = self.application.plan(&request.plan_id).map_err(app_error)?;
            if plan.version != request.expected_version {
                return Err(E::VersionConflict);
            }
            if plan.state != PlanState::Draft {
                return Err(E::InvalidTransition);
            }
            self.plan_team(&plan)?;
            self.validate_plan_rules(&plan, &request.rule_refs)?;
            if plan
                .definition
                .roles
                .iter()
                .any(|role| !plan.role_bindings.contains_key(&role.role_id))
            {
                return Err(E::InvalidPlan);
            }
            let tasks = plan
                .definition
                .steps
                .iter()
                .enumerate()
                .map(|(index, step)| PlanTask {
                    step_id: step.step_id.clone(),
                    task_id: format!("task-{call}-{index}"),
                })
                .collect();
            let intent = PlanIntent {
                coordinator: coordinator.into(),
                rule_exception: self.state()?.require_dispatch_rule
                    && request.rule_refs.len() != plan.definition.steps.len(),
                requires_approval: self.state()?.mode == ControlMode::Fine
                    || self.state()?.require_dispatch_rule
                        && request.rule_refs.len() != plan.definition.steps.len(),
                rule_refs: request.rule_refs.clone(),
                plan,
                tasks,
            };
            self.conversation.finish_tool(&key, &json!(intent))?;
            intent
        };
        if intent.requires_approval {
            let payload = json!({"intent":intent,"call":call,"allow_available":true});
            self.conversation.decide(
                &format!("{call}-plan-proposal"),
                None,
                &payload,
                |state| {
                    state.approvals.insert(
                        call.into(),
                        Approval {
                            id: call.into(),
                            task_id: None,
                            instance_id: coordinator.into(),
                            kind: "plan".into(),
                            summary: format!(
                                "确认计划「{}」· {} 项任务{}；确认后生成任务，派发仍需单独批准。",
                                intent.plan.definition.name,
                                intent.tasks.len(),
                                if intent.rule_exception {
                                    "；确认没有引用规则的步骤作为本计划的规则外例外"
                                } else {
                                    ""
                                }
                            ),
                            payload: payload.clone(),
                            decision: None,
                        },
                    );
                    Ok(())
                },
            )?;
            Ok(
                json!({"plan_id":request.plan_id,"version":version.to_string(),"approval_id":call,"state":"awaiting_approval"}),
            )
        } else {
            Ok(json!(self.apply_plan_tasks(call, &intent, false)?))
        }
    }

    fn apply_plan_tasks(
        &mut self,
        call: &str,
        intent: &PlanIntent,
        human: bool,
    ) -> Result<PlanView, E> {
        let credential = self.task_action_credential(if human {
            None
        } else {
            Some(&intent.coordinator)
        })?;
        let command = intent.command();
        let key = format!("plan-tasks-{call}");
        if let Some(result) = self
            .application
            .plan_command_result(
                &credential,
                &key,
                &intent.plan.plan_id,
                intent.version()?,
                &command,
            )
            .map_err(app_error)?
        {
            self.recover_member_plan_command(
                &key,
                &intent.plan.plan_id,
                intent.version()?,
                command,
                if human {
                    None
                } else {
                    Some(&intent.coordinator)
                },
                Some(call),
            )?;
            return Ok(result);
        }
        self.coordinator_tool_admission(call, &intent.coordinator)?;
        if !human && self.state()?.mode != ControlMode::Automatic {
            return Err(E::AuthorizationRequired);
        }
        self.plan_team(&intent.plan)?;
        self.validate_plan_rules(&intent.plan, &intent.rule_refs)?;
        if self.state()?.require_dispatch_rule
            && intent.rule_refs.len() != intent.plan.definition.steps.len()
            && !(human && intent.rule_exception)
        {
            return Err(E::TaskRuleRequired);
        }
        if self
            .application
            .plan(&intent.plan.plan_id)
            .map_err(app_error)?
            != intent.plan
        {
            return Err(E::VersionConflict);
        }
        let result = self.change_plan_with_member_source(
            &key,
            &intent.plan.plan_id,
            intent.version()?,
            command,
            if human {
                None
            } else {
                Some(&intent.coordinator)
            },
            Some(call),
        )?;
        Ok(result)
    }

    pub(crate) fn bootstrap_member_plan_sources(&mut self) -> Result<(), E> {
        let records = {
            let mut statement = self
                .conversation
                .connection
                .prepare("SELECT id,request,result FROM tool_calls ORDER BY rowid")?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut saves = Vec::new();
        let mut materializations = Vec::new();
        for (call, request, result) in records {
            if let Ok((session, turn, name, args)) =
                serde_json::from_str::<(String, String, String, Value)>(&request)
                && name == "lab_save_plan"
            {
                let source = self.conversation.turn(&turn)?;
                if source.session_id != session {
                    return Err(E::CorruptStore);
                }
                if source.role != MessageAuthor::Coordinator {
                    continue;
                }
                let Ok(request) = serde_json::from_value::<SavePlan>(args) else {
                    continue;
                };
                let Ok((plan, version, command)) = request.command() else {
                    continue;
                };
                saves.push((plan, version, call, source.instance_id, command));
            } else if let Some(call) = call.strip_suffix("-plan-intent")
                && let Some(result) = result
            {
                let Some((source, args)) = self
                    .conversation
                    .native_member_source_call(call, "lab_create_plan_tasks")?
                else {
                    continue;
                };
                let Ok(native_request) = serde_json::from_value::<CreateTasks>(args) else {
                    continue;
                };
                if request != crate::store::encode(&(source.instance_id.as_str(), &native_request))?
                {
                    continue;
                }
                let intent: PlanIntent =
                    serde_json::from_str(&result).map_err(|_| E::CorruptStore)?;
                if intent.coordinator != source.instance_id
                    || intent.plan.plan_id != native_request.plan_id
                    || intent.plan.version != native_request.expected_version
                {
                    return Err(E::CorruptStore);
                }
                materializations.push((
                    intent.plan.plan_id.clone(),
                    intent.version()?,
                    call.to_owned(),
                    intent,
                ));
            }
        }
        saves.sort_by(|a, b| (&a.0, a.1, &a.2).cmp(&(&b.0, b.1, &b.2)));
        for (plan, version, call, coordinator, command) in saves {
            self.recover_member_plan_command(
                &call,
                &plan,
                version,
                command,
                Some(&coordinator),
                Some(&call),
            )?;
        }
        materializations.sort_by(|a, b| (&a.0, a.1, &a.2).cmp(&(&b.0, b.1, &b.2)));
        for (plan, version, call, intent) in materializations {
            let key = format!("plan-tasks-{call}");
            for coordinator in [None, Some(intent.coordinator.as_str())] {
                match self.recover_member_plan_command(
                    &key,
                    &plan,
                    version,
                    intent.command(),
                    coordinator,
                    Some(&call),
                ) {
                    Ok(true) => break,
                    Ok(false) | Err(E::IdempotencyConflict) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }

    pub(crate) fn plan_approval(
        &self,
        approval: &Approval,
    ) -> Result<(PlanView, Option<String>, bool), E> {
        let intent: PlanIntent = serde_json::from_value(approval.payload["intent"].clone())
            .map_err(|_| E::CorruptStore)?;
        let current = self
            .application
            .plan(&intent.plan.plan_id)
            .map_err(app_error)?;
        let call = approval.payload["call"].as_str().ok_or(E::CorruptStore)?;
        let credential = self.task_action_credential(None)?;
        let applied = self
            .application
            .plan_command_result(
                &credential,
                &format!("plan-tasks-{call}"),
                &intent.plan.plan_id,
                intent.version()?,
                &intent.command(),
            )
            .map_err(app_error)?
            .is_some();
        let blocker = if applied {
            None
        } else if current != intent.plan {
            Some("计划已修改，请拒绝旧请求，再按新版本确认。".into())
        } else if self.state()?.require_dispatch_rule
            && intent.rule_refs.len() != intent.plan.definition.steps.len()
            && !intent.rule_exception
        {
            Some("新任务规则强制已开启；请拒绝旧提案，再为步骤选择规则或重新提出明确的规则外例外确认。".into())
        } else if self.plan_team(&intent.plan).is_err() {
            Some("计划中的助手已不在获准团队中，请调整分工后重新提出。".into())
        } else if self.state()?.control != LabControl::Active {
            Some("对话已暂停，恢复推进后可确认计划。".into())
        } else if let Err(error) = self.coordinator_tool_admission(call, &intent.coordinator) {
            Some(error.to_string())
        } else {
            None
        };
        Ok((intent.plan, blocker, applied))
    }

    pub(crate) fn approve_plan(&mut self, command: &str, id: &str, allow: bool) -> Result<(), E> {
        self.approve_plan_with_context_action(
            command,
            id,
            allow,
            crate::PlanContextAction::KeepContext,
        )
    }

    pub(crate) fn approve_plan_with_context_action(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
        context_action: crate::PlanContextAction,
    ) -> Result<(), E> {
        let key = format!("plan-approval-{command}");
        match self.conversation.decision_replay(
            command,
            None,
            &("plan-approval", id, allow, context_action),
        ) {
            Ok(true) => return Ok(()),
            Err(E::IdempotencyConflict)
                if context_action == crate::PlanContextAction::KeepContext =>
            {
                if self.conversation.decision_replay(
                    command,
                    None,
                    &("plan-approval", id, allow),
                )? {
                    return Ok(());
                }
            }
            Err(error) => return Err(error),
            Ok(false) => {}
        }
        let legacy_tool_request = context_action == crate::PlanContextAction::KeepContext
            && self
                .conversation
                .tool_request::<Value>(&key)?
                .is_some_and(|request| request == json!([id, allow]));
        let existing_tool = if legacy_tool_request {
            self.conversation.begin_tool(&key, &(id, allow))?
        } else {
            self.conversation
                .begin_tool(&key, &(id, allow, context_action))?
        };
        if existing_tool.is_some() {
            return Ok(());
        }
        let approval = self
            .state()?
            .approvals
            .get(id)
            .cloned()
            .ok_or(E::NotFound)?;
        if approval.kind != "plan"
            || approval.payload["resolved"] == true
            || approval.payload["invalidated"] == true
            || approval.decision.is_some_and(|prior| prior != allow)
        {
            return Err(E::InvalidTransition);
        }
        let intent: PlanIntent = serde_json::from_value(approval.payload["intent"].clone())
            .map_err(|_| E::CorruptStore)?;
        if allow && context_action == crate::PlanContextAction::CompactContext {
            let state = self.state()?;
            if let Some(session) = state
                .coordinator
                .as_ref()
                .filter(|coordinator| coordinator.instance_id == intent.coordinator)
                .and_then(|coordinator| coordinator.session_id.as_ref())
                && state
                    .pending_compactions
                    .get(session)
                    .is_some_and(|pending| pending.approval_id.as_str() != id)
            {
                return Err(E::Busy);
            }
        }
        let call = approval.payload["call"].as_str().ok_or(E::CorruptStore)?;
        self.conversation.decision_replay(
            command,
            None,
            &("plan-approval", id, allow, context_action),
        )?;
        let result = if allow {
            Some(self.apply_plan_tasks(call, &intent, true)?)
        } else {
            let credential = self.task_action_credential(None)?;
            if self
                .application
                .plan_command_result(
                    &credential,
                    &format!("plan-tasks-{call}"),
                    &intent.plan.plan_id,
                    intent.version()?,
                    &intent.command(),
                )
                .map_err(app_error)?
                .is_some()
            {
                return Err(E::InvalidTransition);
            }
            None
        };
        self.conversation.decide(
            command,
            None,
            &("plan-approval", id, allow, context_action),
            |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                approval.decision = Some(allow);
                approval.payload["response_delivery"] = json!("not_queued");
                approval.payload["context_action"] = json!(context_action);
                if allow && context_action == crate::PlanContextAction::CompactContext {
                    if let Some(session_id) = state
                        .coordinator
                        .as_ref()
                        .filter(|coordinator| coordinator.instance_id == intent.coordinator)
                        .and_then(|coordinator| coordinator.session_id.clone())
                    {
                        state.pending_compactions.insert(
                            session_id.clone(),
                            crate::PendingContextCompaction {
                                approval_id: id.to_owned(),
                                session_id,
                                requested_at_ms: crate::activity_store::now_ms(),
                            },
                        );
                    } else {
                        approval.payload["context_action_result"] = json!("unsupported");
                        approval.payload["context_action_reason"] =
                            json!("没有已登记的主控会话，已保留当前上下文。");
                    }
                }
                if !allow {
                    approval.payload["decision_command"] = json!(command);
                }
                Ok(())
            },
        )?;
        let plan = result.as_ref().unwrap_or(&intent.plan);
        let mut decision = json!({"plan_decision":{
            "plan_id":plan.plan_id,"version":plan.version,"name":plan.definition.name,
            "confirmed":allow,"tasks":plan.tasks,
            "instructions":if allow {
                "请用 lab_task_status（传 task_ids 可一次读取多个任务）核对这些任务的要求、依赖和执行配置，再按当前控制模式派发，可用 lab_continue_batch 一次继续多个就绪任务；这次确认没有启动任务。"
            } else {
                "本请求没有生成任务。原计划草稿保留，请结合用户意见调整。"
            }
        }});
        if !allow && let Some(reason) = approval.payload["deny_reason"].as_str() {
            decision["plan_decision"]["reason"] = json!(reason);
        }
        let text = decision.to_string();
        self.conversation.append(ChatMessage {
            id: format!("{call}-plan-decision"),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Status,
            text,
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(intent.coordinator),
            source_outbox: None,
            target_run: None,
        })?;
        self.conversation
            .decide(&format!("{key}-delivered"), None, &(id, allow), |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                approval.payload["response_delivery"] = json!("queued");
                approval.payload["resolved"] = json!(true);
                Ok(())
            })?;
        self.conversation
            .finish_tool(&key, &json!({"recorded":true}))?;
        Ok(())
    }
}

pub(crate) fn plan_tool_descriptions(role: MessageAuthor) -> Vec<Value> {
    if role != MessageAuthor::Coordinator {
        return vec![];
    }
    let string = json!({"type":"string"});
    let strings = json!({"type":"array","items":string,"maxItems":100});
    let object = |properties: Value, required: Vec<&str>| json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
    let requirements = object(
        json!({"goal":string,"work_scope":string,"deliverables":strings,"acceptance_criteria":strings,"fine_rules":crate::fine_rules::tool_rule_schema()}),
        vec!["goal", "work_scope", "deliverables", "acceptance_criteria"],
    );
    let model = json!({"oneOf":[object(json!({"kind":{"const":"inherit"}}),vec!["kind"]),object(json!({"kind":{"const":"explicit"},"id":string}),vec!["kind","id"])]});
    let tools = json!({"oneOf":[object(json!({"kind":{"const":"inherit"}}),vec!["kind"]),object(json!({"kind":{"const":"selected"},"builtin_tools":strings,"mcp_servers":strings,"skills":strings}),vec!["kind","builtin_tools","mcp_servers","skills"]),object(json!({"kind":{"const":"inherit_plus_pinned"},"resources":{"type":"array","maxItems":100,"items":object(json!({"resource_id":string,"version":string,"kind":{"enum":["mcp","skill"]}}),vec!["resource_id","version","kind"])}}),vec!["kind","resources"])]});
    let execution = object(
        json!({"model":model,"tools":tools,"per_run_max_turns":{"type":["integer","null"],"minimum":1,"maximum":10000}}),
        vec!["model", "tools"],
    );
    let role_schema = object(
        json!({"role_id":string,"label":string,"instructions":string}),
        vec!["role_id", "label", "instructions"],
    );
    let step = object(
        json!({"step_id":string,"title":string,"role_id":string,"requirements":requirements,"depends_on":strings,"review_policy":{"enum":["coordinator_or_user","user_required"]},"execution":execution}),
        vec![
            "step_id",
            "title",
            "role_id",
            "requirements",
            "depends_on",
            "review_policy",
            "execution",
        ],
    );
    let definition = object(
        json!({"name":string,"description":string,"roles":{"type":"array","minItems":1,"maxItems":100,"items":role_schema},"steps":{"type":"array","minItems":1,"maxItems":100,"items":step}}),
        vec!["name", "description", "roles", "steps"],
    );
    vec![
        json!({"name":"lab_plan_status","description":"Read this conversation's recorded plans. Omit plan_id for a bounded summary list; supply it for the exact current definition, bindings, version and generated task IDs. Native todo text is not a recorded Lab plan.","inputSchema":object(json!({"plan_id":string}),vec![])}),
        json!({"name":"lab_save_plan","description":"Record or revise a plan draft in this conversation without creating or dispatching tasks. Use a stable plan_id and expected_version 0 for creation; read the current version before updating. role_bindings maps logical role IDs only to approved_executors; it may be empty while planning. Preserve the user's scope and review points. Once tasks are generated, revise the existing tasks instead of replacing the plan or their IDs.","inputSchema":object(json!({"plan_id":string,"expected_version":string,"definition":definition,"role_bindings":{"type":"object","additionalProperties":string}}),vec!["plan_id","expected_version","definition","role_bindings"])}),
        json!({"name":"lab_create_plan_tasks","description":"Create stable tasks from an exact plan. rule_refs maps step IDs to approved rule_id/version. When new tasks require rules, every step needs a rule or an explicit User exception. Plan confirmation does not start Runs or grant execution permission; governed tasks continue through rule dispatch.","inputSchema":object(json!({"plan_id":string,"expected_version":string,"rule_refs":{"type":"object","additionalProperties":{"type":"object","properties":{"rule_id":string,"version":string},"required":["rule_id","version"],"additionalProperties":false}}}),vec!["plan_id","expected_version"])}),
    ]
}

pub(crate) fn plan_permission_summary(kind: &str, payload: &Value) -> Option<String> {
    let name = kind.strip_prefix("mcp__prismlab__")?;
    match name {
        "lab_save_plan" => {
            let request: SavePlan = serde_json::from_value(payload.clone()).ok()?;
            request.definition.validate().ok()?;
            Some(format!(
                "记录计划草稿「{}」\n{}\n保存不生成任务或启动执行。",
                request.definition.name,
                serde_json::to_string_pretty(payload).ok()?
            ))
        }
        "lab_create_plan_tasks" => {
            let request: CreateTasks = serde_json::from_value(payload.clone()).ok()?;
            Some(format!(
                "按计划 {} 的 v{} 生成任务；精细模式另需确认完整计划。",
                request.plan_id, request.expected_version
            ))
        }
        "lab_plan_status" => Some(format!("读取本对话计划：{}", payload)),
        _ => None,
    }
}
