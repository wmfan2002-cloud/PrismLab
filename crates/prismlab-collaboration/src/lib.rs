//! Durable project conversations, scoped collaboration tools and native scheduling.
//! Natural-language output is displayed, never interpreted as a dispatch or submission.

mod activity;
mod activity_store;
mod admission_pool;
mod approval_reason;
mod approvals;
mod background_work;
mod batch_tools;
mod budget;
mod context_compaction;
pub mod context_manifest;
mod conversations;
mod coordinator_retry;
mod customization;
mod diagnostics;
mod diagrams;
mod dispatch_guard;
mod engine;
mod execution_control_store;
mod execution_policy;
mod experiment_ledger;
mod feed_buffer;
mod files;
mod fine_rules;
mod gather;
mod handoff;
mod idle;
mod independent_review;
mod input_recovery;
mod library;
mod manual_input;
mod material_comments;
mod material_evidence;
mod material_evidence_store;
mod material_excerpt;
mod material_files;
mod material_integrity;
mod materials;
mod mention_dispatch;
mod message_delivery;
mod message_references;
mod model;
mod model_choice;
mod native_menus;
mod observation_store;
pub mod output_spill;
mod plan_tools;
mod pricing;
mod private_reads;
mod process_resources;
mod project_knowledge;
mod prompts;
mod publication_tools;
mod publications;
mod quota_windows;
mod recovery;
mod registry;
mod reground;
mod relocation;
mod resume_retry;
mod rule_enforcement;
mod run_admission;
mod scheduled_checks;
mod side_questions;
pub mod skill_curator;
mod stall;
mod startup_recovery;
mod stop_state;
mod store;
mod summary;
mod task_mutations;
mod task_reads;
mod task_stage;
mod tasks;
mod team;
mod templates;
mod tool_evidence;
mod tools;
mod turn_errors;
mod usage;
mod wake;
mod worker_progress;
mod working_set;
mod workspace_files;

pub mod time_travel;
pub mod write_scopes;

pub use admission_pool::{
    AdmissionUsage, ConcurrencyLimits, InstanceConcurrencyLimit, InstanceConcurrencyUsage,
    ReadinessAdmission, SharedAdmissionPool,
};
pub use approval_reason::MAX_APPROVAL_REASON_CHARS;
pub use approvals::{ApprovalConfiguration, approval_requires_user};
pub use background_work::{
    NativeBackgroundAttempt, NativeBackgroundEvidence, NativeBackgroundTask, NativeBackgroundView,
};
pub use budget::{
    BudgetBlocker, CoverageCount, ReportedBudgetLimits, ReportedBudgetStatus, ReportedBudgetUpdate,
    TokenBound, TokenCoverage, UnpricedSource, UsageMetering, Usd,
};
pub use context_compaction::{
    CompactionPreparation, PendingContextCompaction, PlanContextAction,
    prepare_compaction_with_spill,
};
pub use context_manifest::*;
pub use conversations::*;
pub use coordinator_retry::{CoordinatorRetry, CoordinatorRetryPhase};
pub use customization::*;
pub use diagrams::*;
pub use engine::*;
pub use execution_policy::*;
pub use experiment_ledger::{
    ExperimentLedgerAccept, ExperimentLedgerActor, ExperimentLedgerChange, ExperimentLedgerCreate,
    ExperimentLedgerDecision, ExperimentLedgerDecline, ExperimentLedgerDocument,
    ExperimentLedgerEntry, ExperimentLedgerList, ExperimentLedgerPending, ExperimentLedgerProposal,
    ExperimentLedgerPropose, ExperimentLedgerRead, ExperimentLedgerSource, ExperimentLedgerValues,
    ExperimentLedgerView, experiment_ledger_document, is_managed_experiment_ledger,
    validate_ordinary_ledger_write,
};
pub use gather::GATHER_QUIET_DEFAULT;
pub use handoff::*;
pub use idle::{IdleProcessCandidate, ParkedSession};
pub use independent_review::{
    IndependentReviewActor, IndependentReviewFinding, IndependentReviewItem,
    IndependentReviewMaterial, IndependentReviewRecommendation, IndependentReviewReport,
    IndependentReviewReportWrite, IndependentReviewRequest, IndependentReviewRequestWrite,
    IndependentReviewSetting, IndependentReviewSettingWrite, IndependentReviewSeverity,
    IndependentReviewSource, IndependentReviewerCandidate, IndependentReviews,
};
pub use library::{
    DispatchResources, LibraryEntry, LibraryMetadata, McpToolPreparation,
    ResourceExecutorCapabilities, RunResourceRoutingView, RunResourceUsageView,
    RunRoutedResourceView, SkillText, WorkerResourceSummary, search_library, suggest_library,
};
pub use manual_input::{
    CurrentInputMirrorView, CurrentInputNativeReceipt, CurrentInputState, CurrentInputView,
    CurrentInputWriteReceipt, CurrentTurnBinding, MessageTiming,
};
pub use material_comments::*;
pub use material_evidence::*;
pub use material_evidence_store::*;
pub use material_excerpt::*;
pub use materials::*;
pub use message_delivery::{
    ExitInputView, MessageDeliveryUpdate, MessageDeliveryView, MessageInputRetireReason,
    MessageInputRetirement, MessageInputRetirementTimeSource,
};
pub use message_references::*;
pub use model::*;
pub use model_choice::{MemberModelChoice, ModelChoice, ModelOffer, OfferedModel, RunModel};
pub use native_menus::ObservedNativeModelMenu;
pub use output_spill::*;
pub use pricing::{
    CostReservation, CostReservationRelease, CostReservationState, FrozenRunUsagePrice,
    FrozenUsagePrice, InstanceCostReservation, RuleCostReservation, UsagePriceKey,
    UsagePriceSource, UsagePricing, UsagePricingView, UsageReservationPolicy, UsageTokenPrices,
    UserUsagePrice,
};
pub use private_reads::{
    ReadOnlyPrivateDatabase, project_configuration_roots, read_private_database,
    read_private_snapshot, workspace_path_protected,
};
pub use process_resources::{
    ProcessResourceBinding, ProcessResourceBindingState, ProcessResourceScope,
};
pub use project_knowledge::*;
pub use publications::*;
pub use quota_windows::{
    NativeQuotaAttempt, NativeQuotaBucket, NativeQuotaEvidence, NativeQuotaOverage,
    NativeQuotaResetNotice, NativeQuotaView, NativeQuotaWindow,
};
pub use registry::*;
pub use reground::{
    ContextRegroundDelivery, ContextRegroundPending, ContextRegroundReason, REGROUND_HISTORY_CHARS,
    REGROUND_STATE_CHARS,
};
pub use relocation::*;
pub use resume_retry::SessionResumeRetry;
pub use scheduled_checks::{
    ScheduledCheckOverview, ScheduledCheckRequest, ScheduledCheckState, ScheduledCheckTarget,
    ScheduledCheckView,
};
pub use side_questions::{
    SideQuestionAvailability, SideQuestionExchange, SideQuestionRequest, SideQuestionStatus,
};
pub use skill_curator::*;
pub use stop_state::RunStopState;
pub use store::ConversationStore;
pub use summary::{SummaryDecisionState, SummaryReport, SummaryReportStatus};
pub use task_stage::{StageFacts, TaskStage, TaskStageView, WaitingOn};
pub use team::{PARALLEL_EXECUTORS, RecentFailures, Team, TeamMember};
pub use templates::*;
pub use time_travel::{
    FileDigestEntry, RestorePreview, RestoreReceipt, RestoreRequest, SnapshotLimits, SnapshotMeta,
    TimeTravelEntry, TimeTravelError, TimeTravelStore,
};
pub use tool_evidence::*;
pub use tools::tool_descriptions;
pub use turn_errors::{ExecutorRetry, TURN_ERROR_MESSAGE_MAX, TurnError};
pub use usage::{CostSource, TurnUsage, UsageScope, UsageSource};
pub use worker_progress::{ReturnFollowUp, WorkerProgress, WorkerResultReturn};
pub use workspace_files::{
    MAX_WORKSPACE_FILE_BYTES, WorkspaceFileBytes, WorkspaceFileReadError, read_workspace_file,
    resolve_workspace_file,
};
pub use write_scopes::{
    WriteScopeClaim, WriteScopeOverlapKind, WriteScopeParticipant, WriteScopeWarning,
    detect_write_scope_warnings, normalize_write_scope,
};

use std::{error::Error, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollaborationError {
    InvalidInput,
    NotFound,
    Forbidden,
    AuthorizationRequired,
    VersionConflict,
    IdempotencyConflict,
    ProjectWorkspaceConflict,
    ProjectRelocationPending,
    ProjectNotInactive,
    ProjectOriginalWorkspaceExists,
    ProjectRelocationPreviewChanged,
    ProjectRelocationBackupIncomplete,
    BridgeNameConflict,
    OpenCodeConfigurationInvalid,
    ResumeModelChanged,
    ResumeModelUnregistered,
    InvalidTransition,
    CoordinatorLocked,
    WorkerInstanceBusy,
    /// A native turn is running; an immediate restart would interrupt it.
    TurnActive,
    BudgetExhausted,
    ReportedBudgetExhausted,
    BudgetUsageUnknown,
    Unsupported,
    Storage,
    Busy,
    /// A native process was created during startup, but its owned group has
    /// not yet confirmed closure. The opaque owner ID is process-local.
    StartupClosureUnconfirmed(prismlab_host::StartupClosureId),
    CorruptStore,
    AlreadyOwned,
    InvalidPlan,
    DependencyUnsatisfied,
    HumanReviewRequired,
    IndependentReviewSourceChanged,
    IndependentReviewSourcePaused,
    IndependentReviewNotIndependent,
    IndependentReviewMaterialsChanged,
    IndependentReviewRevisionPending,
    ExecutionPolicyRequired,
    /// No member of the conversation's team can be started now.
    NoExecutorAvailable,
    /// The named member of an automatic team cannot be started now.
    ExecutorUnavailable,
    /// Work from a pointed message cannot change its assignment without the
    /// user's exact decision, even in Automatic mode.
    MemberAssignmentRequired,
    TaskRuleRequired,
    CurrentTurnUnavailable,
    CurrentMemberRangeChanged,
    CurrentInputUncertain,
    ScheduledCheckInputTooLong,
    MemberAssignmentSourcePending,
    MentionedExecutorUnavailable,
    /// A model or thinking level the coordinator named for a Run is outside
    /// what the user let it choose for that member (`model_choice`).
    ModelChoiceRefused,
    RetryLimitExhausted,
    SideEffectCheckRequired,
    ConfigurationConfirmationRequired,
    ConfigurationChanged,
    UnsupportedConfiguration,
    /// Explicit on-demand MCP selection cannot be delivered to this executor.
    ResourceBridgeUnavailable,
    WorkspaceParentNotFound,
    WorkspaceParentNotDirectory,
    WorkspaceTargetExists,
    WorkspaceNameInvalid,
    WorkspaceNotWritable,
    WorkspaceUnreadable,
    MaterialPathForbidden,
    MaterialSourceChanged,
    MaterialSourceUnreadable,
    MaterialContentUnavailable,
    ExperimentLedgerCapacity,
    ExperimentLedgerManaged,
    MaterialCommentCapacity,
    MaterialCommentReplyCapacity,
}

impl fmt::Display for CollaborationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidInput => "请求格式或字段不符合要求。",
            Self::NotFound => "未找到所指定的项目或记录。",
            Self::Forbidden => "此身份不能执行该操作。",
            Self::AuthorizationRequired => "需明确授权沿用原生配置及调用模型后才能启动。",
            Self::VersionConflict => "项目状态已变化，请重新载入并核对。",
            Self::IdempotencyConflict => "此命令标识已用于不同内容。",
            Self::ProjectWorkspaceConflict => "此 Project 已登记在另一个工作区。请返回原工作区，或将此副本作为新 Project 创建。",
            Self::ProjectRelocationPending => "此 Project 的目录迁址尚未完成；请重试原迁址命令或回退 Lab 登记后再打开。",
            Self::ProjectNotInactive => "此 Project 仍有执行、待答问题、待决审批或未处理输入；请先结束或核对这些工作后再迁址。",
            Self::ProjectOriginalWorkspaceExists => "原工作区仍存在；请先关闭 Project 并将原目录搬至目标位置后再迁址。",
            Self::ProjectRelocationPreviewChanged => "目录、Lab 登记或对话列表已变化；请重新预览迁址，已有文件不会被覆盖。",
            Self::ProjectRelocationBackupIncomplete => "原迁址备份或清单不完整；请保留原命令与备份目录，核对后再恢复。",
            Self::BridgeNameConflict => "Agent 的 MCP 配置里已有名为 prismlab 的服务（即使已停用），会与 Lab 工具桥冲突；请在 Agent 配置中改名或移除后重试。",
            Self::OpenCodeConfigurationInvalid => "OpenCode 的 OPENCODE_CONFIG_CONTENT 无效；请将其修正为 JSONC 对象，并确保 agent、agent.build、agent.plan 为对象后重试。Agent 未启动。",
            Self::InvalidTransition => "当前状态不允许此操作。",
            Self::CoordinatorLocked => "仍有进行中的工作，不能更换主控。",
            Self::WorkerInstanceBusy => "该执行者仍有进行中的任务，暂不能更改运行时基础配置。",
            Self::TurnActive => "当前轮次执行中，不能立即重启；请选择本轮结束后重启。",
            Self::BudgetExhausted => "已达到获准的原生轮次数，请核对并追加授权。",
            Self::ReportedBudgetExhausted => "已达到项目的已报告用量上限，请核对并调整授权。",
            Self::BudgetUsageUnknown => "已有轮次的用量缺失或计数回退，无法据此批准新轮次。请核对报告，或明确移除对应用量护栏。",
            Self::Unsupported => "当前运行时能力尚不支持该操作。",
            Self::Storage => "无法读取或保存协作状态。",
            Self::Busy => "协作状态暂时繁忙，请保留原请求并重试。",
            Self::StartupClosureUnconfirmed(_) => "原生启动失败后的进程关闭尚未确认；Lab 正在继续关闭原受管理进程，原会话和输入已保留。",
            Self::CorruptStore => "保存的协作状态未通过校验。",
            Self::AlreadyOwned => "另一个宿主正在管理此项目。",
            Self::InvalidPlan => "计划定义、依赖或角色映射无效。",
            Self::DependencyUnsatisfied => "上游当前修订尚未验收通过。",
            Self::HumanReviewRequired => "此任务的正式验收决定须由用户作出。",
            Self::IndependentReviewSourceChanged => "独立审查的源要求或提交已变化；原审查和意见保留，请为当前提交重新安排审查。",
            Self::IndependentReviewSourcePaused => "独立审查的源任务已暂停；原审查与输入保留，恢复源任务后再继续。",
            Self::IndependentReviewNotIndependent => "所选审查者参与了这次实现，或与已绑定审查者不同；请为当前提交选择未参与实现的实例。",
            Self::IndependentReviewMaterialsChanged => "审查任务的输入与已冻结材料版本不一致；请恢复准确输入版本后继续。",
            Self::IndependentReviewRevisionPending => "审查任务的新修订尚未送达本运行；请沿此审查任务的修订授权／送达入口继续。",
            Self::ExecutionPolicyRequired => "此任务已启用执行治理，请按已授权策略重新预览并确认派发。",
            Self::NoExecutorAvailable => "当前没有可启动的协作助手。请由用户在团队中添加助手，或处理现有助手的不可用原因；未派发任何工作。",
            Self::ExecutorUnavailable => "所指定的协作助手当前无法启动（运行时不可用，或不支持当前控制模式）。请改选 lab_team 列出的成员，或省略 instance_id 由 Lab 选择；未派发任何工作。",
            Self::MemberAssignmentRequired => "这项工作受原消息的 @ 点名限制。请先向用户确认准确的改派，不能省略成员或另建任务绕过限制。",
            Self::TaskRuleRequired => "此对话要求新任务引用已配置的派工规则；请选择规则，或由用户明确确认这一项规则外例外。",
            Self::CurrentTurnUnavailable => "当前轮已结束、正在停止或没有准确的原生插入入口；请明确选择下轮发送。",
            Self::CurrentMemberRangeChanged => "本条消息的 @ 点名范围与已经入场的当前轮不同；请明确选择下轮，让新范围单独生效。",
            Self::CurrentInputUncertain => "当前轮消息的原生接受结果尚待核对；保留原消息身份，不能将同一输入再发到下轮。",
            Self::ScheduledCheckInputTooLong => "本次检查内容加上原任务、修订和运行标识后超过 16 KiB；请删减检查内容后再保存预约。",
            Self::MemberAssignmentSourcePending => "这份计划或任务修订的派工来源尚待恢复。原任务和队列保留，来源绑定完成前不启动或投递工作。",
            Self::MentionedExecutorUnavailable => "原消息点名的协作助手当前无法启动。请先告知用户并询问如何处理，不自行替换；本次没有派发工作。",
            Self::ModelChoiceRefused => "所指定的模型或思考档不在用户为该成员开放的按任务选择范围内（或该成员未开放、其运行时不能按次应用、该模型不支持此思考档）。只能用 lab_team 中该成员 model_choice 列出的 models 与 thinking_levels，并同时给出它的 instance_id；或省略 model 与 thinking，沿用它自己的配置。未派发任何工作。",
            Self::RetryLimitExhausted => "已达到本任务的自动重试次数，请由用户核对并授权后续尝试。",
            Self::SideEffectCheckRequired => "请先核对上一运行的实际结束状态与副作用，再决定是否重试。",
            Self::ConfigurationConfirmationRequired => "请先核对并确认此任务的执行配置。",
            Self::ConfigurationChanged => "实例配置或执行模式已变化，请重新预览。",
            Self::UnsupportedConfiguration => "当前适配器无法可靠兑现所选执行配置。",
            Self::ResourceBridgeUnavailable => "所选执行器没有 Lab MCP 调用通道，无法提供手选 MCP；请选择具备 Lab 工具桥的执行器，或移除这些 MCP 后重新派发。",
            Self::ResumeModelChanged => "此 Agent 恢复会话时保留原模型，无法应用修改后的模型选择。请恢复该会话原来的模型选择，或在恢复入口确认为同一助手新建会话并附交接材料。",
            Self::ResumeModelUnregistered => "无法核对该原生会话最初的模型选择，尚未恢复。请核对 Lab 私有登记，或在恢复入口确认新建会话并附交接材料。",
            Self::WorkspaceParentNotFound => "父目录不存在，请选择已存在的文件夹。",
            Self::WorkspaceParentNotDirectory => "父路径不是目录，请选择文件夹。",
            Self::WorkspaceTargetExists => "目标已存在，请改用打开已有目录，或选择新名称。",
            Self::WorkspaceNameInvalid => "目录名称不合法，请使用单个有效文件夹名。",
            Self::WorkspaceNotWritable => "无法创建目录，请检查父目录写入权限。",
            Self::WorkspaceUnreadable => "无法读取目录，请检查本机目录权限。",
            Self::MaterialPathForbidden => "此文件路径、链接或私有配置不能登记为项目资料。",
            Self::MaterialSourceChanged => "文件在登记期间发生变化，请待写入结束后重新登记。",
            Self::MaterialSourceUnreadable => "无法读取所选文件，请检查文件状态与读取权限。",
            Self::MaterialContentUnavailable => "此资料版本没有可读取的快照内容，请核对来源或私有存储。",
            Self::ExperimentLedgerCapacity => "台账连同旧值和来源历史已达到 64 KiB 正文或 100 项资料关系上限；原台账保留，请分开创建新台账。",
            Self::ExperimentLedgerManaged => "此资料使用实验台账的版本历史；请通过台账追加或更正提案更新。",
            Self::MaterialCommentCapacity => "此讨论已达到保存容量，请保留原线程，另开一条评论继续。",
            Self::MaterialCommentReplyCapacity => "此讨论的回复容量已满，保留的空间用于显式解决；原线程保留，可另开评论继续。",
        })
    }
}
impl Error for CollaborationError {}
impl CollaborationError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidInput => "invalid_request",
            Self::NotFound => "not_found",
            Self::Forbidden => "forbidden",
            Self::AuthorizationRequired => "authorization_required",
            Self::VersionConflict => "version_conflict",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::ProjectWorkspaceConflict => "project_workspace_conflict",
            Self::ProjectRelocationPending => "project_relocation_pending",
            Self::ProjectNotInactive => "project_not_inactive",
            Self::ProjectOriginalWorkspaceExists => "project_original_workspace_exists",
            Self::ProjectRelocationPreviewChanged => "project_relocation_preview_changed",
            Self::ProjectRelocationBackupIncomplete => "project_relocation_backup_incomplete",
            Self::BridgeNameConflict => "bridge_name_conflict",
            Self::OpenCodeConfigurationInvalid => "opencode_configuration_invalid",
            Self::ResumeModelChanged => "resume_model_changed",
            Self::ResumeModelUnregistered => "resume_model_unregistered",
            Self::InvalidTransition => "invalid_transition",
            Self::CoordinatorLocked => "coordinator_locked",
            Self::WorkerInstanceBusy => "worker_instance_busy",
            Self::TurnActive => "turn_active",
            Self::BudgetExhausted => "budget_exhausted",
            Self::ReportedBudgetExhausted => "reported_budget_exhausted",
            Self::BudgetUsageUnknown => "budget_usage_unknown",
            Self::Unsupported => "unsupported",
            Self::Storage => "storage_error",
            Self::Busy => "busy",
            Self::StartupClosureUnconfirmed(_) => "native_startup_closure_unconfirmed",
            Self::CorruptStore => "corrupt_store",
            Self::AlreadyOwned => "already_owned",
            Self::InvalidPlan => "invalid_plan",
            Self::DependencyUnsatisfied => "dependency_unsatisfied",
            Self::HumanReviewRequired => "human_review_required",
            Self::IndependentReviewSourceChanged => "independent_review_source_changed",
            Self::IndependentReviewSourcePaused => "independent_review_source_paused",
            Self::IndependentReviewNotIndependent => "independent_review_not_independent",
            Self::IndependentReviewMaterialsChanged => "independent_review_materials_changed",
            Self::IndependentReviewRevisionPending => "revision_authorization",
            Self::ExecutionPolicyRequired => "execution_policy_required",
            Self::NoExecutorAvailable => "no_executor_available",
            Self::ExecutorUnavailable => "executor_unavailable",
            Self::MemberAssignmentRequired => "member_assignment_required",
            Self::TaskRuleRequired => "task_rule_required",
            Self::CurrentTurnUnavailable => "current_turn_unavailable",
            Self::CurrentMemberRangeChanged => "current_member_range_changed",
            Self::CurrentInputUncertain => "current_input_uncertain",
            Self::ScheduledCheckInputTooLong => "scheduled_check_input_too_long",
            Self::MemberAssignmentSourcePending => "member_source_pending",
            Self::MentionedExecutorUnavailable => "mentioned_executor_unavailable",
            Self::ModelChoiceRefused => "model_not_allowed",
            Self::RetryLimitExhausted => "retry_limit_exhausted",
            Self::SideEffectCheckRequired => "side_effect_check_required",
            Self::ConfigurationConfirmationRequired => "configuration_confirmation_required",
            Self::ConfigurationChanged => "configuration_changed",
            Self::UnsupportedConfiguration => "unsupported_configuration",
            Self::ResourceBridgeUnavailable => "resource_bridge_unavailable",
            Self::WorkspaceParentNotFound => "workspace_parent_not_found",
            Self::WorkspaceParentNotDirectory => "workspace_parent_not_directory",
            Self::WorkspaceTargetExists => "workspace_target_exists",
            Self::WorkspaceNameInvalid => "workspace_name_invalid",
            Self::WorkspaceNotWritable => "workspace_not_writable",
            Self::WorkspaceUnreadable => "workspace_unreadable",
            Self::MaterialPathForbidden => "material_path_forbidden",
            Self::MaterialSourceChanged => "material_source_changed",
            Self::MaterialSourceUnreadable => "material_source_unreadable",
            Self::MaterialContentUnavailable => "material_content_unavailable",
            Self::ExperimentLedgerCapacity => "ledger_capacity",
            Self::ExperimentLedgerManaged => "ledger_managed",
            Self::MaterialCommentCapacity => "material_comment_capacity",
            Self::MaterialCommentReplyCapacity => "material_comment_reply_capacity",
        }
    }

    /// A storage failure can follow a committed step of a multi-step tool.
    pub fn outcome_unknown(self) -> bool {
        matches!(
            self,
            Self::Busy | Self::Storage | Self::CorruptStore | Self::StartupClosureUnconfirmed(_)
        )
    }

    pub(crate) fn independent_review_hold_reason(self) -> Option<&'static str> {
        matches!(
            self,
            Self::IndependentReviewSourceChanged
                | Self::IndependentReviewSourcePaused
                | Self::IndependentReviewNotIndependent
                | Self::IndependentReviewMaterialsChanged
                | Self::IndependentReviewRevisionPending
        )
        .then(|| self.code())
    }
}
impl From<rusqlite::Error> for CollaborationError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                Self::Busy
            }
            _ => Self::Storage,
        }
    }
}

pub(crate) fn valid_id(id: &str) -> Result<(), CollaborationError> {
    if id.len() > 512 || prismlab_domain::TaskId::new(id).is_err() {
        return Err(CollaborationError::InvalidInput);
    }
    Ok(())
}
pub(crate) fn valid_text(value: &str) -> Result<(), CollaborationError> {
    if value.trim().is_empty() || value.len() > 16 * 1024 {
        return Err(CollaborationError::InvalidInput);
    }
    Ok(())
}
pub fn fresh_id(prefix: &str) -> Result<String, CollaborationError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| CollaborationError::Storage)?;
    let mut id = prefix.to_owned();
    use fmt::Write as _;
    for byte in bytes {
        write!(id, "{byte:02x}").expect("String formatting is infallible");
    }
    Ok(id)
}

/// Short, unmistakable PrismLab conversation identifier (`pl-c-<12 lowercase base32 chars>`,
/// 17 ASCII chars, 60 bits of zero-bias entropy from `getrandom`, strictly `[a-z0-9-]`).
/// Safe for directory names, URLs, and unambiguous recognition when pasted into another chat.
pub fn fresh_conversation_id() -> Result<String, CollaborationError> {
    const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).map_err(|_| CollaborationError::Storage)?;
    let mut id = String::with_capacity(17);
    id.push_str("pl-c-");
    for byte in bytes {
        id.push(ALPHABET[(byte & 31) as usize] as char);
    }
    Ok(id)
}
