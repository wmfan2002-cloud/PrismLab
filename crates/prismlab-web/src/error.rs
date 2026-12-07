use std::{error::Error, fmt};

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use prismlab_application::ApplicationError;
use prismlab_domain::TaskError;
use prismlab_host::WorkspaceError;
use serde::Serialize;

/// Startup diagnostics never include user data, launch links or credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupError {
    InvalidArguments,
    InvalidWebDirectory,
    WebDirectoryOverlapsPrivateState,
    InvalidReadyFile,
    ReadyFileExists,
    ReadyFileWrite,
    RandomUnavailable,
    Listen,
    Serve,
    ShutdownSignal,
    NativeShutdown,
    Workspace(WorkspaceError),
    ProjectRegistration {
        code: &'static str,
        message: &'static str,
    },
    Storage(ApplicationError),
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidArguments => "use --workspace ABS --private-state ABS --project ID [--web-dir ABS] [--port 3847] [--ready-file ABS] [--parent-stdin] [--agent-config-root ABS]",
            Self::InvalidWebDirectory => "web-dir must contain a built index.html and be an absolute directory",
            Self::WebDirectoryOverlapsPrivateState => "web-dir must not overlap private state",
            Self::InvalidReadyFile => "ready-file must be a new absolute file inside the private state directory",
            Self::ReadyFileExists => "ready-file already exists; choose a new filename",
            Self::ReadyFileWrite => "could not publish the private launch information",
            Self::RandomUnavailable => "secure launch credential generation is unavailable",
            Self::Listen => "could not bind the loopback HTTP port",
            Self::Serve => "HTTP service stopped unexpectedly",
            Self::ShutdownSignal => "could not register the shutdown signal",
            Self::NativeShutdown => "native process closure could not be confirmed; saved attempts require reconciliation",
            Self::Workspace(error) => return error.fmt(f),
            Self::ProjectRegistration { code, message } => return write!(f, "[{code}]: {message}"),
            Self::Storage(error) => return error.fmt(f),
        })
    }
}

impl Error for StartupError {}
impl From<WorkspaceError> for StartupError {
    fn from(value: WorkspaceError) -> Self {
        Self::Workspace(value)
    }
}
impl From<ApplicationError> for StartupError {
    fn from(value: ApplicationError) -> Self {
        Self::Storage(value)
    }
}

impl StartupError {
    /// Registry startup failures already have a safe, actionable API message.
    /// Do not erase it behind an unrelated generic database error.
    pub(crate) fn project_registration(error: ApiError) -> Self {
        Self::ProjectRegistration {
            code: error.code,
            message: error.message,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: &'static str,
}

impl ApiError {
    pub const fn invalid() -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: "invalid_request",
            message: "请求格式或字段不符合要求。",
        }
    }
    pub const fn forbidden() -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "forbidden",
            message: "此请求来源或操作不被允许。",
        }
    }
    pub const fn authentication() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code: "authentication_required",
            message: "请使用本次启动链接中的连接密钥。",
        }
    }
    pub const fn not_found() -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            code: "not_found",
            message: "未找到此记录或接口。",
        }
    }
    pub const fn storage() -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "storage_error",
            message: "无法读取或保存状态，请检查服务后重试。",
        }
    }
    pub const fn busy() -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "busy",
            message: "状态暂时繁忙，请保留原请求并重试。",
        }
    }
    pub const fn requirements() -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "invalid_requirements",
            message: "目标、工作范围、交付物和验收标准须完整且不超过长度限制。",
        }
    }
}

impl From<ApplicationError> for ApiError {
    fn from(value: ApplicationError) -> Self {
        match value {
            ApplicationError::InvalidPlan => {
                prismlab_collaboration::CollaborationError::InvalidPlan.into()
            }
            ApplicationError::DependencyUnsatisfied => {
                prismlab_collaboration::CollaborationError::DependencyUnsatisfied.into()
            }
            ApplicationError::HumanReviewRequired => {
                prismlab_collaboration::CollaborationError::HumanReviewRequired.into()
            }
            ApplicationError::ExecutionPolicyRequired => {
                prismlab_collaboration::CollaborationError::ExecutionPolicyRequired.into()
            }
            ApplicationError::RetryLimitExhausted => {
                prismlab_collaboration::CollaborationError::RetryLimitExhausted.into()
            }
            ApplicationError::SideEffectCheckRequired => {
                prismlab_collaboration::CollaborationError::SideEffectCheckRequired.into()
            }
            ApplicationError::ConfigurationConfirmationRequired => {
                prismlab_collaboration::CollaborationError::ConfigurationConfirmationRequired.into()
            }
            ApplicationError::BudgetExhausted => {
                prismlab_collaboration::CollaborationError::BudgetExhausted.into()
            }
            ApplicationError::InvalidInput => Self::invalid(),
            ApplicationError::Forbidden
            | ApplicationError::PolicyDenied
            | ApplicationError::ProjectMismatch => Self::forbidden(),
            ApplicationError::NotFound => Self::not_found(),
            ApplicationError::VersionConflict => Self {
                status: StatusCode::CONFLICT,
                code: "version_conflict",
                message: "任务已被更新。请重新载入并核对后再提交。",
            },
            ApplicationError::IdempotencyConflict => Self {
                status: StatusCode::CONFLICT,
                code: "idempotency_conflict",
                message: "此命令标识已用于不同内容。请核对原请求。",
            },
            ApplicationError::Busy => Self::busy(),
            ApplicationError::Domain(
                TaskError::BlankText(_)
                | TaskError::MissingDeliverables
                | TaskError::MissingCriteria,
            ) => Self::requirements(),
            ApplicationError::Domain(_)
            | ApplicationError::InvalidTransition
            | ApplicationError::DeliveryBlocked
            | ApplicationError::BindingMismatch
            | ApplicationError::StaleClaim
            | ApplicationError::SessionNotConfirmed
            | ApplicationError::SessionNeedsReconciliation
            | ApplicationError::RunAlreadyBound => Self {
                status: StatusCode::CONFLICT,
                code: "invalid_transition",
                message: "当前任务状态不允许此操作，请重新载入状态。",
            },
            _ => Self::storage(),
        }
    }
}

impl From<prismlab_collaboration::MaterialExcerptError> for ApiError {
    fn from(value: prismlab_collaboration::MaterialExcerptError) -> Self {
        use prismlab_collaboration::MaterialExcerptError as E;
        let (status, message) = match value {
            E::InvalidReference | E::InvalidRange | E::InvalidCursor => (
                StatusCode::BAD_REQUEST,
                "资料版本、行段或续读位置无效，请重新选择。",
            ),
            E::DigestUnavailable => (
                StatusCode::CONFLICT,
                "此旧资料版本没有捕获时的内容摘要；可继续预览，重新登记后才能精确取证。",
            ),
            E::SourceChanged => (
                StatusCode::CONFLICT,
                "资料快照与捕获内容不一致，无法准备精确引用。",
            ),
            E::SourceTooLarge | E::ResponseTooLarge => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "此资料或选区超过取证大小限制。",
            ),
            E::NotText => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "此资料不是可按原文行段读取的 UTF-8 文本。",
            ),
            E::Unreadable => (StatusCode::CONFLICT, "无法读取此资料版本，请检查私有快照。"),
        };
        Self {
            status,
            code: value.code(),
            message,
        }
    }
}

impl From<crate::pdf_evidence::PdfEvidenceError> for ApiError {
    fn from(value: crate::pdf_evidence::PdfEvidenceError) -> Self {
        use crate::pdf_evidence::PdfEvidenceError as E;
        let (status, message) = match value {
            E::InvalidReference | E::InvalidPage | E::InvalidCursor => (
                StatusCode::BAD_REQUEST,
                "PDF版本、物理页或续读位置无效，请重新选择。",
            ),
            E::DigestUnavailable => (
                StatusCode::CONFLICT,
                "此旧PDF版本没有捕获摘要；可继续预览，重新登记后才能精确取证。",
            ),
            E::SourceChanged => (
                StatusCode::CONFLICT,
                "PDF快照与捕获内容不一致，无法准备精确引用。",
            ),
            E::SourceTooLarge | E::PageLimit | E::OutputLimit => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "PDF输入、页数或提取结果超过本次取证限制。",
            ),
            E::NotPdf | E::Encrypted | E::InvalidPdf | E::ExtractionFailed => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "此PDF无法提取正文，请核对文档格式、加密或字体编码。",
            ),
            E::Cancelled => (StatusCode::CONFLICT, "此次PDF取证已取消。"),
            E::TimedOut => (StatusCode::GATEWAY_TIMEOUT, "PDF正文提取超过时间限制。"),
            E::Busy => (
                StatusCode::SERVICE_UNAVAILABLE,
                "PDF取证正在处理其他请求，请稍后重试。",
            ),
            E::LimitsUnavailable => (
                StatusCode::NOT_IMPLEMENTED,
                "当前平台无法落实PDF解析资源限制，可继续使用原文预览。",
            ),
            E::Unreadable => (StatusCode::CONFLICT, "无法读取此PDF版本，请检查私有快照。"),
            E::HelperUnavailable | E::HelperProtocol | E::HelperExited | E::CleanupFailed => (
                StatusCode::SERVICE_UNAVAILABLE,
                "PDF解析进程未能完成此次读取，请重试或查看原文。",
            ),
        };
        Self {
            status,
            code: value.code(),
            message,
        }
    }
}

impl From<prismlab_collaboration::CollaborationError> for ApiError {
    fn from(value: prismlab_collaboration::CollaborationError) -> Self {
        use prismlab_collaboration::CollaborationError as E;
        let (status, code) = match value {
            E::WorkspaceParentNotFound => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "workspace_parent_not_found",
            ),
            E::WorkspaceParentNotDirectory => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "workspace_parent_not_directory",
            ),
            E::WorkspaceTargetExists => (StatusCode::CONFLICT, "workspace_target_exists"),
            E::ProjectWorkspaceConflict => (StatusCode::CONFLICT, "project_workspace_conflict"),
            E::ProjectRelocationPending => (StatusCode::CONFLICT, "project_relocation_pending"),
            E::ProjectNotInactive => (StatusCode::CONFLICT, "project_not_inactive"),
            E::ProjectOriginalWorkspaceExists => {
                (StatusCode::CONFLICT, "project_original_workspace_exists")
            }
            E::ProjectRelocationPreviewChanged => {
                (StatusCode::CONFLICT, "project_relocation_preview_changed")
            }
            E::ProjectRelocationBackupIncomplete => {
                (StatusCode::CONFLICT, "project_relocation_backup_incomplete")
            }
            E::BridgeNameConflict => (StatusCode::CONFLICT, "bridge_name_conflict"),
            E::ResourceBridgeUnavailable => (StatusCode::CONFLICT, "resource_bridge_unavailable"),
            E::ResumeModelChanged => (StatusCode::CONFLICT, "resume_model_changed"),
            E::ResumeModelUnregistered => (StatusCode::CONFLICT, "resume_model_unregistered"),
            E::OpenCodeConfigurationInvalid => (StatusCode::CONFLICT, "opencode_config_invalid"),
            E::WorkspaceNameInvalid => (StatusCode::UNPROCESSABLE_ENTITY, "workspace_name_invalid"),
            E::WorkspaceNotWritable => (StatusCode::FORBIDDEN, "workspace_not_writable"),
            E::WorkspaceUnreadable => (StatusCode::FORBIDDEN, "workspace_unreadable"),
            E::MaterialPathForbidden => {
                (StatusCode::UNPROCESSABLE_ENTITY, "material_path_forbidden")
            }
            E::MaterialSourceChanged => (StatusCode::CONFLICT, "material_source_changed"),
            E::MaterialSourceUnreadable => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "material_source_unreadable",
            ),
            E::MaterialContentUnavailable => (StatusCode::CONFLICT, "material_content_unavailable"),
            E::ExperimentLedgerCapacity => (StatusCode::UNPROCESSABLE_ENTITY, "ledger_capacity"),
            E::ExperimentLedgerManaged => (StatusCode::CONFLICT, "ledger_managed"),
            E::MaterialCommentCapacity => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "material_comment_capacity",
            ),
            E::MaterialCommentReplyCapacity => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "material_comment_reply_capacity",
            ),
            E::InvalidPlan => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_plan"),
            E::DependencyUnsatisfied => (StatusCode::CONFLICT, "dependency_unsatisfied"),
            E::HumanReviewRequired => (StatusCode::FORBIDDEN, "human_review_required"),
            E::IndependentReviewSourceChanged => {
                (StatusCode::CONFLICT, "independent_review_source_changed")
            }
            E::IndependentReviewSourcePaused => {
                (StatusCode::CONFLICT, "independent_review_source_paused")
            }
            E::IndependentReviewNotIndependent => {
                (StatusCode::CONFLICT, "independent_review_not_independent")
            }
            E::IndependentReviewMaterialsChanged => {
                (StatusCode::CONFLICT, "independent_review_materials_changed")
            }
            E::IndependentReviewRevisionPending => (StatusCode::CONFLICT, "revision_authorization"),
            E::ExecutionPolicyRequired => (StatusCode::CONFLICT, "execution_policy_required"),
            E::NoExecutorAvailable => (StatusCode::CONFLICT, "no_executor_available"),
            E::ExecutorUnavailable => (StatusCode::CONFLICT, "executor_unavailable"),
            E::MemberAssignmentRequired => (StatusCode::CONFLICT, "member_assignment_required"),
            E::TaskRuleRequired => (StatusCode::CONFLICT, "task_rule_required"),
            E::CurrentTurnUnavailable => (StatusCode::CONFLICT, "current_turn_unavailable"),
            E::CurrentMemberRangeChanged => (StatusCode::CONFLICT, "current_member_range_changed"),
            E::CurrentInputUncertain => (StatusCode::CONFLICT, "current_input_uncertain"),
            E::ScheduledCheckInputTooLong => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "scheduled_check_input_too_long",
            ),
            E::MemberAssignmentSourcePending => (StatusCode::CONFLICT, "member_source_pending"),
            E::MentionedExecutorUnavailable => {
                (StatusCode::CONFLICT, "mentioned_executor_unavailable")
            }
            E::ModelChoiceRefused => (StatusCode::CONFLICT, "model_not_allowed"),
            E::RetryLimitExhausted => (StatusCode::FORBIDDEN, "retry_limit_exhausted"),
            E::SideEffectCheckRequired => (StatusCode::CONFLICT, "side_effect_check_required"),
            E::ConfigurationConfirmationRequired => {
                (StatusCode::CONFLICT, "configuration_confirmation_required")
            }
            E::ConfigurationChanged => (StatusCode::CONFLICT, "configuration_changed"),
            E::UnsupportedConfiguration => (StatusCode::CONFLICT, "unsupported_configuration"),
            E::InvalidInput => (StatusCode::BAD_REQUEST, "invalid_request"),
            E::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            E::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            E::AuthorizationRequired => (StatusCode::FORBIDDEN, "authorization_required"),
            E::VersionConflict => (StatusCode::CONFLICT, "version_conflict"),
            E::IdempotencyConflict => (StatusCode::CONFLICT, "idempotency_conflict"),
            E::WorkerInstanceBusy => (StatusCode::CONFLICT, "worker_instance_busy"),
            E::InvalidTransition | E::CoordinatorLocked | E::AlreadyOwned => {
                (StatusCode::CONFLICT, "invalid_transition")
            }
            E::BudgetExhausted => (StatusCode::FORBIDDEN, "budget_exhausted"),
            E::ReportedBudgetExhausted => (StatusCode::FORBIDDEN, "reported_budget_exhausted"),
            E::BudgetUsageUnknown => (StatusCode::FORBIDDEN, "budget_usage_unknown"),
            E::TurnActive => (StatusCode::CONFLICT, "turn_active"),
            E::Unsupported => (StatusCode::CONFLICT, "unsupported_capability"),
            E::Busy => (StatusCode::SERVICE_UNAVAILABLE, "busy"),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "storage_error"),
        };
        let message = match value {
            E::WorkspaceParentNotFound => "父目录不存在，请选择已存在的文件夹。",
            E::WorkspaceParentNotDirectory => "父路径不是目录，请选择文件夹。",
            E::WorkspaceTargetExists => "目标已存在，请改用打开已有目录，或选择新名称。",
            E::ProjectWorkspaceConflict => {
                "此 Project 已登记在另一个工作区。请返回原工作区，或将此副本作为新 Project 创建。"
            }
            E::ProjectRelocationPending => {
                "此 Project 的目录迁址尚未完成；请重试原命令，或回退 Lab 登记后再打开。"
            }
            E::ProjectNotInactive => {
                "此 Project 仍有执行、待答问题、待决审批或未处理输入；请先结束或核对这些工作后再迁址。"
            }
            E::ProjectOriginalWorkspaceExists => {
                "原工作区仍存在；请先关闭 Project，并在搬移原目录后核对新的位置。"
            }
            E::ProjectRelocationPreviewChanged => {
                "目录、Lab 登记或对话列表已变化；请重新预览迁址。"
            }
            E::ProjectRelocationBackupIncomplete => {
                "迁址备份或清单不完整；请保留原命令与备份目录，核对后再恢复。"
            }
            E::BridgeNameConflict => {
                "Agent 的 MCP 配置里已有名为 prismlab 的服务（即使已停用），会与 Lab 工具桥冲突；请在 Agent 配置中改名或移除后重试。"
            }
            E::ResourceBridgeUnavailable => {
                "所选执行器没有 Lab MCP 调用通道，无法提供手选 MCP；请选择具备 Lab 工具桥的执行器，或移除这些 MCP 后重新派发。"
            }
            E::OpenCodeConfigurationInvalid => {
                "OpenCode 的 OPENCODE_CONFIG_CONTENT 无效；请将其修正为 JSONC 对象，并确保 agent、agent.build、agent.plan 为对象后重试。Agent 未启动。"
            }
            E::WorkspaceNameInvalid => "目录名称不合法，请使用单个有效文件夹名。",
            E::WorkspaceNotWritable => "无法创建目录，请检查父目录写入权限。",
            E::WorkspaceUnreadable => "无法读取目录，请检查本机目录权限。",
            E::MaterialPathForbidden => "此文件路径、链接或私有配置不能登记为项目资料。",
            E::MaterialSourceChanged => "文件在登记期间发生变化，请待写入结束后重新登记。",
            E::MaterialSourceUnreadable => "无法读取所选文件，请检查文件状态与读取权限。",
            E::MaterialContentUnavailable => {
                "此资料版本没有可读取的快照内容，请核对来源或私有存储。"
            }
            E::ExperimentLedgerCapacity => {
                "台账连同旧值和来源历史已达到 64 KiB 正文或 100 项资料关系上限；原台账保留，请分开创建新台账。"
            }
            E::ExperimentLedgerManaged => {
                "此资料使用实验台账的版本历史；请通过台账追加或更正提案更新。"
            }
            E::MaterialCommentCapacity => {
                "此讨论连同锚点、回复和决定已达到 256 KiB 保存上限；原线程保留，请另开一条评论继续。"
            }
            E::MaterialCommentReplyCapacity => {
                "此讨论的回复容量已满，保留的 32 KiB 用于显式解决；原线程保留，可另开评论继续。"
            }
            E::InvalidPlan => "计划定义、依赖或角色映射无效。",
            E::DependencyUnsatisfied => "上游当前修订尚未验收通过。",
            E::HumanReviewRequired => "此任务的正式验收决定须由用户作出。",
            E::IndependentReviewSourceChanged => {
                "独立审查的源要求或提交已变化；原审查和意见保留，请为当前提交重新安排审查。"
            }
            E::IndependentReviewSourcePaused => {
                "独立审查的源任务已暂停；原审查与输入保留，恢复源任务后再继续。"
            }
            E::IndependentReviewNotIndependent => {
                "所选审查者参与了这次实现，或与已绑定审查者不同；请为当前提交选择未参与实现的实例。"
            }
            E::IndependentReviewMaterialsChanged => {
                "审查任务的输入与已冻结材料版本不一致；请恢复准确输入版本后继续。"
            }
            E::IndependentReviewRevisionPending => {
                "审查任务的新修订尚未送达本运行；请沿此审查任务的修订授权／送达入口继续。"
            }
            E::ExecutionPolicyRequired => {
                "此任务已启用执行治理，请按已授权策略重新预览并确认派发。"
            }
            E::NoExecutorAvailable => {
                "当前没有可启动的协作助手。请添加助手，或处理现有助手的不可用原因。"
            }
            E::ExecutorUnavailable => {
                "所选协作助手当前无法启动。请改选其他助手，或处理它的不可用原因。"
            }
            E::MemberAssignmentRequired => "这项工作受原消息的 @ 点名限制。请先确认准确的改派。",
            E::TaskRuleRequired => "此对话要求新任务引用规则；请选用规则或明确确认这项规则外例外。",
            E::CurrentTurnUnavailable => {
                "当前轮已结束、正在停止或没有准确的原生插入入口；请明确选择下轮。"
            }
            E::CurrentMemberRangeChanged => {
                "新 @ 点名范围与当前轮不同；请选择下轮，让新范围单独生效。"
            }
            E::CurrentInputUncertain => {
                "当前轮消息接受结果待核对；保留原消息，不能重复发送到下轮。"
            }
            E::ScheduledCheckInputTooLong => {
                "本次检查内容加上原任务、修订和运行标识后超过 16 KiB；请删减检查内容后再保存预约。"
            }
            E::MemberAssignmentSourcePending => {
                "这份计划或修订的派工来源仍待恢复；任务和队列保留，来源绑定完成后才能继续。"
            }
            E::MentionedExecutorUnavailable => {
                "点名的协作助手当前无法启动。请先告知用户并询问，不自行替换。"
            }
            E::ModelChoiceRefused => "所选模型或思考档不在为该助手开放的按任务选择范围内。",
            E::RetryLimitExhausted => "已达到本任务的自动重试次数，请由用户核对并授权后续尝试。",
            E::SideEffectCheckRequired => {
                "请先核对上一运行的实际结束状态与副作用，再决定是否重试。"
            }
            E::ConfigurationConfirmationRequired => "请先核对并确认此任务的执行配置。",
            E::ConfigurationChanged => "实例配置或执行模式已变化，请重新预览。",
            E::UnsupportedConfiguration => "当前适配器无法可靠兑现所选执行配置。",
            E::ResumeModelChanged => {
                "此 Agent 恢复会话时保留原模型，无法应用修改后的模型选择。请恢复该会话原来的模型选择，或在恢复入口确认为同一助手新建会话并附交接材料。"
            }
            E::ResumeModelUnregistered => {
                "无法核对该原生会话最初的模型选择，尚未恢复。请核对 Lab 私有登记，或在恢复入口确认新建会话并附交接材料。"
            }
            E::AuthorizationRequired => "请先明确授权原生配置使用和模型调用。",
            E::BudgetExhausted => "已达到获准轮次数，请核对后追加授权。",
            E::ReportedBudgetExhausted => "已达到项目的已报告用量上限，请核对后调整授权。",
            E::BudgetUsageUnknown => {
                "已有轮次的用量缺失或计数回退；请核对报告，或明确移除对应用量护栏。提高上限不会消除未知用量。"
            }
            E::Unsupported => {
                "当前模式或配置尚不支持安全启动，请检查实例配置；未静默切换执行模式。"
            }
            E::CoordinatorLocked => "仍有进行中的工作，不能更换主控。",
            E::WorkerInstanceBusy => {
                "该执行者仍有进行中的任务，暂不能更改运行时基础配置。"
            }
            E::TurnActive => "当前轮次执行中，不能立即重启；请选择本轮结束后重启。",
            E::VersionConflict => "项目状态已更新，请重新载入核对。",
            E::IdempotencyConflict => "命令标识已用于不同内容。",
            E::InvalidInput => "请求格式或字段不符合要求。",
            E::NotFound => "未找到项目或记录。",
            E::Forbidden => "该身份或操作不被允许。",
            E::InvalidTransition => "当前状态不允许该操作。",
            E::AlreadyOwned => "另一个宿主正在管理此工作区。",
            E::Busy => "协作状态暂时繁忙，请重试原请求。",
            _ => "无法读取或保存协作状态。",
        };
        Self {
            status,
            code,
            message,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Body {
            error: Detail,
        }
        #[derive(Serialize)]
        struct Detail {
            code: &'static str,
            message: &'static str,
        }
        (
            self.status,
            Json(Body {
                error: Detail {
                    code: self.code,
                    message: self.message,
                },
            }),
        )
            .into_response()
    }
}
