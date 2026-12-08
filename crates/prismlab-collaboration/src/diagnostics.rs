//! Only actionable native diagnostics enter the conversation. Informational
//! protocol observations are counted in memory, never copied into messages.

use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Notice {
    Authentication,
    Startup,
    AntigravityStartup,
    AntigravityVersion,
    AmpConfiguration,
    Recovery,
    RecoveryUnconfirmed,
    RecoveryMissing,
    RecoveryTransient,
    RecoveryExited,
    RecoveryInterrupted,
    LoadUnsupported,
    ResumeUnsupported,
    Protocol,
    Delivery,
    Permission,
    Stop,
    ResultLimit,
    Refusal,
    TokenLimit,
    TurnFailure,
    ToolIsolation,
    Reasoning,
    Model,
    ModelRegistration,
    PinnedResources,
}

impl Notice {
    fn message(self) -> &'static str {
        match self {
            Self::Authentication => "原生 Agent 需要登录；请在原生工具中完成认证后重试。",
            Self::Startup => "原生 Agent 未能完成启动或握手；请检查本机配置后重试。",
            Self::AntigravityStartup => {
                "Antigravity CLI 在 ACP 就绪前退出。请在原生终端核对 agy acp --help 和登录状态；旧版没有 acp 时，请按 Agent 目录中的官方安装指引更新后重新检测。"
            }
            Self::AntigravityVersion => {
                "Antigravity CLI 版本低于 1.5.1。请按 Agent 目录中的官方安装指引升级后重新检测。"
            }
            Self::AmpConfiguration => {
                "Amp 桥未确认本机执行和自动权限，已阻止新输入。请核对 amp-acp 是否支持会话配置，并确认 Amp CLI 已安装、可在终端启动且已登录；安装步骤见 Agent 目录。"
            }
            Self::Recovery => "原生会话未能按登记身份恢复；请核对原会话，不要自动新建替代。",
            Self::RecoveryUnconfirmed => {
                "原生工具返回了成功响应，但没有足够证据确认原会话已恢复；已阻止新输入，请核对原会话。"
            }
            Self::RecoveryMissing => {
                "原生工具报告登记会话不存在；请核对原会话，只有经用户确认后才能为同一实例新建会话。"
            }
            Self::RecoveryTransient => {
                "原生 Agent 明确将恢复请求标记为可重试的上游故障；任务输入已保留。"
            }
            Self::RecoveryExited => "原生恢复进程在投递新输入前退出。",
            Self::RecoveryInterrupted => "Lab 在登记会话恢复确认前中断。",
            Self::LoadUnsupported => {
                "当前原生 Agent 未提供 ACP 登记会话加载入口；请在恢复入口确认后续操作，原任务与输入已保留。"
            }
            Self::ResumeUnsupported => {
                "当前原生 Agent 未接受登记会话恢复；请在恢复入口确认后续操作，原任务与输入已保留。"
            }
            Self::Protocol => "原生通道的身份或协议状态待核对；请停止并核对原进程。",
            Self::Delivery => "原生输入或控制答复的投递结果待核对；请核对原进程，避免重复执行。",
            Self::Permission => "此原生权限请求无法按当前规则安全答复；请查看审批或原生工具状态。",
            Self::Stop => "原生停止或关闭尚未确认；请核对进程是否仍在运行。",
            Self::ResultLimit => "原生结果超过接收上限；请核对已保存的产物后再提交结果。",
            Self::Refusal => "原生 Agent 拒绝了本轮请求；请核对请求内容与权限。",
            Self::TokenLimit => "原生 Agent 达到本轮执行上限；请核对已有结果后再决定后续工作。",
            Self::TurnFailure => "原生 Agent 未能完成本轮请求；原因见该轮次的失败说明。",
            Self::ToolIsolation => {
                "原生 Agent 在禁工具轮次中报告了工具执行；请停止并核对隔离设置。"
            }
            Self::Reasoning => {
                "所选思考档位未获原生会话确认，已保留输入。请在模型设置中选择当前模型提供的档位，或沿用会话设置后恢复。"
            }
            Self::Model => {
                "原生 Agent 未确认所选模型，已阻止新输入。请核对模型 ID，或清除覆盖以使用配置模型后重试。"
            }
            Self::ModelRegistration => {
                "无法保存或核对本会话的模型登记，已阻止新输入。请核对 Lab 私有存储后重试；已有会话可在恢复入口经确认后新建并附交接材料。"
            }
            Self::PinnedResources => {
                "所选 Skill 的原生目录未能完整确认，已阻止新输入。请查看本次工具记录，核对缺失、禁用或查询失败的资源后再恢复。"
            }
        }
    }
}

/// An explicit allowlist prevents new informational protocol events from
/// becoming user-facing messages merely because a driver diagnoses them.
fn actionable(code: &str) -> Option<Notice> {
    Some(match code {
        "native_startup_closure_unconfirmed" => Notice::Stop,
        "native_startup_closed" => Notice::Startup,
        "native_resume_startup_closed" => Notice::Recovery,
        "acp_auth_required"
        | "antigravity_auth_method_unavailable"
        | "antigravity_api_key_missing" => Notice::Authentication,
        "acp_antigravity_startup_exited" => Notice::AntigravityStartup,
        "acp_antigravity_version_unsupported" => Notice::AntigravityVersion,
        "acp_session_options_unsupported"
        | "acp_session_options_rejected"
        | "acp_session_options_unconfirmed"
        | "acp_session_options_timeout" => Notice::AmpConfiguration,
        "acp_model_selection_unsupported"
        | "acp_model_configuration_invalid"
        | "acp_model_unavailable"
        | "acp_model_selection_rejected"
        | "acp_model_selection_unconfirmed"
        | "acp_model_selection_timeout" => Notice::Model,
        "acp_model_registration_failed" => Notice::ModelRegistration,
        "native_pinned_resources_unconfirmed" => Notice::PinnedResources,
        "acp_resume_unconfirmed" => Notice::RecoveryUnconfirmed,
        "acp_resume_not_found" => Notice::RecoveryMissing,
        "acp_resume_transient_failure" => Notice::RecoveryTransient,
        "native_resume_startup_exited" => Notice::RecoveryExited,
        "native_resume_startup_interrupted" => Notice::RecoveryInterrupted,
        "acp_load_unsupported" => Notice::LoadUnsupported,
        "acp_resume_unsupported" => Notice::ResumeUnsupported,
        "native_handshake_failed"
        | "native_thread_start_failed"
        | "native_request_failed"
        | "acp_handshake_timeout"
        | "acp_initialize_failed"
        | "acp_protocol_version_unsupported"
        | "acp_session_new_failed"
        | "pi_handshake_failed"
        | "pi_handshake_timeout" => Notice::Startup,
        "native_resume_requires_reconciliation"
        | "acp_resume_timeout"
        | "acp_resume_unexpected_history"
        | "acp_resume_failed"
        | "acp_resume_session_mismatch"
        | "acp_resume_record_missing"
        | "acp_replay_budget_exceeded"
        | "acp_replay_foreign_session"
        | "acp_replay_timeout"
        | "pi_resume_record_mismatch"
        | "pi_session_mismatch"
        | "pi_state_not_idle" => Notice::Recovery,
        "native_protocol_error"
        | "native_input_unowned"
        | "native_result_unowned"
        | "native_turn_unowned"
        | "native_turn_identity_missing"
        | "native_tool_identity_conflict"
        | "native_pending_events_full"
        | "native_request_id_exhausted"
        | "native_output_unreadable"
        | "acp_protocol_error"
        | "acp_unexpected_response"
        | "acp_foreign_session_update"
        | "pi_protocol_error"
        | "pi_unexpected_response"
        | "pi_pre_prompt_budget_exceeded"
        | "pi_prompt_handled_without_run"
        | "pi_prompt_queued_unexpected"
        | "pi_message_malformed"
        | "pi_tool_malformed"
        | "pi_tool_conflict"
        | "pi_unknown_tool" => Notice::Protocol,
        "native_control_rejected"
        | "native_control_write_failed"
        | "native_write_requires_reconciliation"
        | "native_unsupported_request_unresolved" => Notice::Delivery,
        "native_permission_unowned"
        | "native_terminal_permission_unresolved"
        | "native_mcp_approval_not_supported"
        | "native_mcp_approval_unresolved"
        | "acp_permission_allow_once_unavailable"
        | "acp_permission_foreign_session"
        | "acp_permission_invalid_options"
        | "acp_permission_no_fail_closed_option"
        | "acp_permission_unowned"
        | "acp_antigravity_question_invalid"
        | "acp_antigravity_question_unsafe"
        | "pi_extension_ui_rejected" => Notice::Permission,
        "native_exit_observation_failed"
        | "native_action_required_termination_failed"
        | "acp_process_tree_termination_failed"
        | "pi_process_tree_termination_failed"
        | "pi_abort_rejected" => Notice::Stop,
        "acp_final_result_too_large" | "pi_final_result_too_large" => Notice::ResultLimit,
        "acp_stop_refusal" => Notice::Refusal,
        "acp_stop_max_tokens" | "acp_stop_max_turn_requests" => Notice::TokenLimit,
        "native_turn_error"
        | "native_action_required"
        | "acp_turn_without_output"
        | "acp_prompt_rejected"
        | "acp_turn_completed_with_error"
        | "acp_stop_reason_unknown"
        | "pi_prompt_rejected"
        | "pi_turn_failed"
        | "pi_extension_error" => Notice::TurnFailure,
        "pi_summary_tool_observed" => Notice::ToolIsolation,
        "native_reasoning_default_unresolved"
        | "native_reasoning_default_unconfirmed"
        | "native_reasoning_effort_mismatch"
        | "pi_reasoning_unavailable"
        | "pi_reasoning_selection_rejected"
        | "pi_reasoning_selection_unconfirmed"
        | "acp_reasoning_not_advertised"
        | "acp_reasoning_configuration_invalid"
        | "acp_reasoning_unavailable"
        | "acp_reasoning_selection_rejected"
        | "acp_reasoning_selection_timeout"
        | "acp_reasoning_selection_unconfirmed" => Notice::Reasoning,
        _ => return None,
    })
}

pub(crate) fn startup_failure_message(code: &str) -> &'static str {
    actionable(code).unwrap_or(Notice::Startup).message()
}

/// Bounded state for the channel's current turn (or its idle handshake).
/// Attention notices are emitted once per category; all other diagnostics
/// only increment one aggregate counter, with no payload or new state rows.
#[derive(Default)]
pub(crate) struct ChannelDiagnostics {
    turn: Option<String>,
    notices: BTreeSet<Notice>,
    observed: u64,
}

impl ChannelDiagnostics {
    pub(crate) fn observe(&mut self, turn: Option<&str>, code: &str) -> Option<&'static str> {
        if self.turn.as_deref() != turn {
            self.turn = turn.map(str::to_owned);
            self.notices.clear();
            self.observed = 0;
        }
        self.observed = self.observed.saturating_add(1);
        let notice = actionable(code)?;
        self.notices.insert(notice).then(|| notice.message())
    }
}

#[cfg(test)]
#[path = "tests/diagnostics.rs"]
mod tests;
