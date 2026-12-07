//! Offline Codex app-server protocol state, without process or filesystem access.
//!
//! One codec owns one connection and at most one native thread. A native thread
//! ID is the resume identity; the newer `thread.sessionId` tree-root field is not.
//! Callers authorize commands, establish Lab session ownership, persist outbound
//! messages, and validate event-to-run bindings separately.

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
};

use prismlab_domain::NativeSessionId;
use serde_json::{Value, json};

use crate::{NativeEventScope, NativeTurnId, ScopedNativeEvent};

mod mcp_startup;
mod user_input;
pub use mcp_startup::{McpStartupStatus, McpStartupUpdate};
pub use user_input::{UserInputAnswers, UserInputOption, UserInputQuestion, UserInputRequest};

/// A native JSON-RPC request ID; string and integer IDs remain distinct.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RequestId {
    String(String),
    Integer(i64),
}

impl fmt::Debug for RequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(_) => formatter.write_str("RequestId::String(<redacted>)"),
            Self::Integer(value) => formatter
                .debug_tuple("RequestId::Integer")
                .field(value)
                .finish(),
        }
    }
}

impl RequestId {
    fn parse(value: &Value) -> Result<Self, CodexError> {
        if let Some(value) = value.as_str() {
            return Ok(Self::String(value.to_owned()));
        }
        value
            .as_i64()
            .map(Self::Integer)
            .ok_or(CodexError::InvalidRequestId)
    }

    fn value(&self) -> Value {
        match self {
            Self::String(value) => json!(value),
            Self::Integer(value) => json!(value),
        }
    }
}

/// Integration metadata, not model, credentials, or runtime configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientInfo {
    pub name: String,
    pub title: Option<String>,
    pub version: String,
}

impl fmt::Debug for ClientInfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ClientInfo(<redacted>)")
    }
}

/// An outbound wire object. Creating it does not prove transport delivery.
#[derive(Clone, PartialEq, Eq)]
pub struct OutboundMessage(Value);

impl OutboundMessage {
    /// Explicit access to potentially sensitive input, for the transport only.
    pub fn as_value(&self) -> &Value {
        &self.0
    }

    pub fn into_value(self) -> Value {
        self.0
    }
}

impl fmt::Debug for OutboundMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OutboundMessage(<redacted>)")
    }
}

/// Original protocol data retained for explicit, access-controlled consumption.
#[derive(Clone, PartialEq, Eq)]
pub struct ProtocolPayload(Value);

impl ProtocolPayload {
    /// Raw native data can contain prompts, tool arguments, paths, or errors.
    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

impl fmt::Debug for ProtocolPayload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProtocolPayload(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Fresh,
    Initializing,
    AwaitingInitialized,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientRequestKind {
    Initialize,
    StartThread,
    ResumeThread,
    StartTurn,
    CompactThread,
    SteerTurn,
    Interrupt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalKind {
    CommandExecution,
    FileChange,
    /// Native MCP tool approval, not an arbitrary form or URL elicitation.
    McpElicitation,
}

/// An explicitly authorized decision; there is deliberately no default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Accept,
    AcceptForSession,
    Decline,
    Cancel,
}

impl ApprovalDecision {
    fn wire_value(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::AcceptForSession => "acceptForSession",
            Self::Decline => "decline",
            Self::Cancel => "cancel",
        }
    }
}

/// Native turn termination, never a formal Lab submission or acceptance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadState {
    NotLoaded,
    Idle,
    SystemError,
    Active,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    ThreadStarted,
    ThreadStatusChanged(ThreadState),
    TurnStarted,
    TurnCompleted(TurnOutcome),
    ItemStarted,
    ItemCompleted,
    AgentMessageDelta,
    ReasoningSummaryDelta,
    ReasoningSummaryPartAdded,
    /// Recognized so the host can discard raw reasoning without treating it
    /// as an unknown notification or exposing its payload for reconciliation.
    ReasoningTextDelta,
    PlanUpdated,
    TokenUsageUpdated,
    ContextCompacted,
    CommandOutputDelta,
    FileChangeOutputDelta,
    Error {
        will_retry: bool,
    },
}

/// Protocol observations. Raw content is available only through `payload()`.
#[derive(Clone, PartialEq, Eq)]
pub enum CodexEvent {
    InitializationAccepted {
        request_id: RequestId,
        payload: ProtocolPayload,
    },
    ThreadEstablished {
        request_id: RequestId,
        session_id: NativeSessionId,
        resumed: bool,
        active_turn: Option<NativeTurnId>,
        ended_turns: BTreeMap<NativeTurnId, TurnOutcome>,
        ready_for_new_turn: bool,
        payload: ProtocolPayload,
    },
    TurnStartAccepted {
        request_id: RequestId,
        scope: NativeEventScope,
        payload: ProtocolPayload,
    },
    CompactThreadAccepted {
        request_id: RequestId,
        scope: NativeEventScope,
        payload: ProtocolPayload,
    },
    TurnSteerAccepted {
        request_id: RequestId,
        scope: NativeEventScope,
        payload: ProtocolPayload,
    },
    InterruptAccepted {
        request_id: RequestId,
        scope: NativeEventScope,
        payload: ProtocolPayload,
    },
    RequestFailed {
        request_id: RequestId,
        operation: ClientRequestKind,
        scope: Option<NativeEventScope>,
        code: i64,
        payload: ProtocolPayload,
    },
    Notification {
        kind: NotificationKind,
        scope: NativeEventScope,
        payload: ProtocolPayload,
    },
    ApprovalRequested {
        request_id: RequestId,
        kind: ApprovalKind,
        scope: NativeEventScope,
        available_decisions: Option<Vec<ApprovalDecision>>,
        payload: ProtocolPayload,
    },
    UserInputRequested {
        request_id: RequestId,
        scope: NativeEventScope,
        input: UserInputRequest,
        payload: ProtocolPayload,
    },
    RequestResolved {
        request_id: RequestId,
        scope: NativeEventScope,
        payload: ProtocolPayload,
    },
    UnsupportedRequest {
        request_id: RequestId,
        payload: ProtocolPayload,
    },
    UnknownNotification {
        payload: ProtocolPayload,
    },
}

impl fmt::Debug for CodexEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InitializationAccepted { .. } => {
                formatter.write_str("CodexEvent::InitializationAccepted")
            }
            Self::ThreadEstablished {
                resumed,
                active_turn,
                ended_turns,
                ready_for_new_turn,
                ..
            } => formatter
                .debug_struct("CodexEvent::ThreadEstablished")
                .field("resumed", resumed)
                .field("has_active_turn", &active_turn.is_some())
                .field("ended_turn_count", &ended_turns.len())
                .field("ready_for_new_turn", ready_for_new_turn)
                .finish_non_exhaustive(),
            Self::TurnStartAccepted { .. } => formatter.write_str("CodexEvent::TurnStartAccepted"),
            Self::CompactThreadAccepted { .. } => {
                formatter.write_str("CodexEvent::CompactThreadAccepted")
            }
            Self::TurnSteerAccepted { .. } => formatter.write_str("CodexEvent::TurnSteerAccepted"),
            Self::InterruptAccepted { .. } => formatter.write_str("CodexEvent::InterruptAccepted"),
            Self::RequestFailed { operation, .. } => formatter
                .debug_struct("CodexEvent::RequestFailed")
                .field("operation", operation)
                .finish_non_exhaustive(),
            Self::Notification { kind, .. } => formatter
                .debug_struct("CodexEvent::Notification")
                .field("kind", kind)
                .finish_non_exhaustive(),
            Self::ApprovalRequested {
                kind,
                available_decisions,
                ..
            } => formatter
                .debug_struct("CodexEvent::ApprovalRequested")
                .field("kind", kind)
                .field(
                    "available_decision_count",
                    &available_decisions.as_ref().map(Vec::len),
                )
                .finish_non_exhaustive(),
            Self::RequestResolved { .. } => formatter.write_str("CodexEvent::RequestResolved"),
            Self::UserInputRequested { .. } => {
                formatter.write_str("CodexEvent::UserInputRequested")
            }
            Self::UnsupportedRequest { .. } => {
                formatter.write_str("CodexEvent::UnsupportedRequest")
            }
            Self::UnknownNotification { .. } => {
                formatter.write_str("CodexEvent::UnknownNotification")
            }
        }
    }
}

impl CodexEvent {
    pub fn payload(&self) -> &ProtocolPayload {
        match self {
            Self::InitializationAccepted { payload, .. }
            | Self::ThreadEstablished { payload, .. }
            | Self::TurnStartAccepted { payload, .. }
            | Self::CompactThreadAccepted { payload, .. }
            | Self::TurnSteerAccepted { payload, .. }
            | Self::InterruptAccepted { payload, .. }
            | Self::RequestFailed { payload, .. }
            | Self::Notification { payload, .. }
            | Self::ApprovalRequested { payload, .. }
            | Self::UserInputRequested { payload, .. }
            | Self::RequestResolved { payload, .. }
            | Self::UnsupportedRequest { payload, .. }
            | Self::UnknownNotification { payload } => payload,
        }
    }
}

impl ScopedNativeEvent for CodexEvent {
    fn scope(&self) -> Option<NativeEventScope> {
        match self {
            Self::ThreadEstablished { session_id, .. } => {
                Some(NativeEventScope::new(session_id.clone(), None))
            }
            Self::TurnStartAccepted { scope, .. }
            | Self::CompactThreadAccepted { scope, .. }
            | Self::TurnSteerAccepted { scope, .. }
            | Self::InterruptAccepted { scope, .. }
            | Self::Notification { scope, .. }
            | Self::ApprovalRequested { scope, .. }
            | Self::UserInputRequested { scope, .. }
            | Self::RequestResolved { scope, .. } => Some(scope.clone()),
            Self::RequestFailed { scope, .. } => scope.clone(),
            Self::InitializationAccepted { .. }
            | Self::UnsupportedRequest { .. }
            | Self::UnknownNotification { .. } => None,
        }
    }
}

/// Stable diagnostics deliberately exclude all native message content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexError {
    MalformedMessage,
    /// A scoped optional console update has an unsupported display shape.
    /// Dropping it must not invalidate the underlying native turn.
    InvalidDisplayData,
    InvalidRequestId,
    InvalidIdentity,
    InvalidInput,
    InvalidState,
    DuplicateRequestId,
    UnexpectedResponse,
    OperationPending,
    ThreadAlreadyBound,
    ThreadNotBound,
    ThreadMismatch,
    TurnNotActive,
    TurnAlreadyActive,
    ThreadNeedsReconciliation,
    TurnMismatch,
    TurnEnded,
    UnsupportedTurnStatus,
    ConflictingTurnOutcome,
    UnknownServerRequest,
    NotApprovalRequest,
    NotUserInputRequest,
    DecisionUnavailable,
}

impl fmt::Display for CodexError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MalformedMessage => "invalid Codex protocol message shape",
            Self::InvalidDisplayData => "unsupported Codex console display data",
            Self::InvalidRequestId => "Codex request ID must be a string or signed integer",
            Self::InvalidIdentity => "invalid native thread, turn, or item identity",
            Self::InvalidInput => "required Codex command input is empty or invalid",
            Self::InvalidState => "Codex connection handshake is not in the required state",
            Self::DuplicateRequestId => "Codex request ID was already used in this direction",
            Self::UnexpectedResponse => "Codex response has no matching pending request",
            Self::OperationPending => "a conflicting Codex request is still pending",
            Self::ThreadAlreadyBound => "this Codex connection already has a thread",
            Self::ThreadNotBound => "this Codex connection has no established thread",
            Self::ThreadMismatch => "Codex thread does not match this connection",
            Self::TurnNotActive => "this Codex connection has no observed active turn",
            Self::TurnAlreadyActive => "starting a new Codex turn would steer an active turn",
            Self::ThreadNeedsReconciliation => {
                "Codex thread must be observed idle before starting new work"
            }
            Self::TurnMismatch => "Codex turn does not match the observed active turn",
            Self::TurnEnded => "Codex operation refers to a turn that already ended",
            Self::UnsupportedTurnStatus => "unsupported Codex turn status",
            Self::ConflictingTurnOutcome => {
                "Codex turn termination conflicts with an earlier observation"
            }
            Self::UnknownServerRequest => "Codex server request is no longer pending",
            Self::NotApprovalRequest => "Codex request is not a supported approval request",
            Self::NotUserInputRequest => "Codex request is not a pending user input request",
            Self::DecisionUnavailable => "approval decision is not offered by Codex",
        })
    }
}

impl Error for CodexError {}

impl CodexError {
    /// Stable, content-free evidence for the owning session/attempt.
    pub fn diagnostic_code(self) -> &'static str {
        match self {
            Self::MalformedMessage => "codex_protocol_malformed_message",
            Self::InvalidDisplayData => "codex_protocol_invalid_display_data",
            Self::InvalidRequestId => "codex_protocol_invalid_request_id",
            Self::InvalidIdentity => "codex_protocol_invalid_identity",
            Self::InvalidInput => "codex_protocol_invalid_input",
            Self::InvalidState => "codex_protocol_invalid_state",
            Self::DuplicateRequestId => "codex_protocol_duplicate_request_id",
            Self::UnexpectedResponse => "codex_protocol_unexpected_response",
            Self::OperationPending => "codex_protocol_operation_pending",
            Self::ThreadAlreadyBound => "codex_protocol_thread_already_bound",
            Self::ThreadNotBound => "codex_protocol_thread_not_bound",
            Self::ThreadMismatch => "codex_protocol_thread_mismatch",
            Self::TurnNotActive => "codex_protocol_turn_not_active",
            Self::TurnAlreadyActive => "codex_protocol_turn_already_active",
            Self::ThreadNeedsReconciliation => "codex_protocol_thread_needs_reconciliation",
            Self::TurnMismatch => "codex_protocol_turn_mismatch",
            Self::TurnEnded => "codex_protocol_turn_ended",
            Self::UnsupportedTurnStatus => "codex_protocol_unsupported_turn_status",
            Self::ConflictingTurnOutcome => "codex_protocol_conflicting_turn_outcome",
            Self::UnknownServerRequest => "codex_protocol_unknown_server_request",
            Self::NotApprovalRequest => "codex_protocol_not_approval_request",
            Self::NotUserInputRequest => "codex_protocol_not_user_input_request",
            Self::DecisionUnavailable => "codex_protocol_decision_unavailable",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct PendingClient {
    kind: ClientRequestKind,
    scope: Option<NativeEventScope>,
    ended_during_request: BTreeSet<NativeTurnId>,
}

#[derive(Clone, PartialEq, Eq)]
struct PendingServer {
    scope: Option<NativeEventScope>,
    decisions: Option<Vec<ApprovalDecision>>,
    elicitation: bool,
    user_input: Option<UserInputRequest>,
}

/// In-memory protocol correlation only; not a durable outbox or process handle.
///
/// Every returned error leaves this value unchanged. Valid native error replies
/// are observations (`RequestFailed`) and consume their matching pending request.
/// A prepared message reserves its ID; failed/uncertain writes must not be retried
/// by preparing another command. The transport retains the exact message and
/// reconciles uncertain delivery before starting another connection or attempt.
#[derive(Clone, PartialEq, Eq)]
pub struct CodexProtocol {
    state: ConnectionState,
    thread: Option<NativeSessionId>,
    active_turn: Option<NativeTurnId>,
    ready_for_new_turn: bool,
    ended_turns: BTreeMap<NativeTurnId, TurnOutcome>,
    pending_client: BTreeMap<RequestId, PendingClient>,
    used_client_ids: BTreeSet<RequestId>,
    pending_server: BTreeMap<RequestId, PendingServer>,
    used_server_ids: BTreeSet<RequestId>,
}

impl fmt::Debug for CodexProtocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CodexProtocol")
            .field("state", &self.state)
            .field("has_thread", &self.thread.is_some())
            .field("has_active_turn", &self.active_turn.is_some())
            .field("ready_for_new_turn", &self.ready_for_new_turn)
            .field("ended_turn_count", &self.ended_turns.len())
            .field("pending_client_count", &self.pending_client.len())
            .field("used_client_id_count", &self.used_client_ids.len())
            .field("pending_server_count", &self.pending_server.len())
            .field("used_server_id_count", &self.used_server_ids.len())
            .finish_non_exhaustive()
    }
}

impl Default for CodexProtocol {
    fn default() -> Self {
        Self::new()
    }
}

impl CodexProtocol {
    pub fn new() -> Self {
        Self {
            state: ConnectionState::Fresh,
            thread: None,
            active_turn: None,
            ready_for_new_turn: false,
            ended_turns: BTreeMap::new(),
            pending_client: BTreeMap::new(),
            used_client_ids: BTreeSet::new(),
            pending_server: BTreeMap::new(),
            used_server_ids: BTreeSet::new(),
        }
    }

    pub fn state(&self) -> ConnectionState {
        self.state
    }

    pub fn native_session_id(&self) -> Option<&NativeSessionId> {
        self.thread.as_ref()
    }

    pub fn active_turn_id(&self) -> Option<&NativeTurnId> {
        self.active_turn.as_ref()
    }

    /// Whether a previously decoded server request still permits a response.
    /// A response, native resolution or terminal turn retires it. Callers that
    /// defer publishing a request must recheck this at the publication boundary.
    pub fn is_server_request_pending(&self, id: &RequestId) -> bool {
        self.pending_server.contains_key(id)
    }

    /// Prepares stable-API initialization without opting into experimental APIs.
    pub fn initialize(
        &mut self,
        id: RequestId,
        client: ClientInfo,
    ) -> Result<OutboundMessage, CodexError> {
        self.require_state(ConnectionState::Fresh)?;
        valid_input(&client.name)?;
        valid_input(&client.version)?;
        if let Some(title) = &client.title {
            valid_input(title)?;
        }
        let message = self.request(id, ClientRequestKind::Initialize, None, "initialize", json!({
            "clientInfo": {"name": client.name, "title": client.title, "version": client.version}
        }))?;
        self.state = ConnectionState::Initializing;
        Ok(message)
    }

    /// Completes the handshake only after its successful response was ingested.
    pub fn initialized(&mut self) -> Result<OutboundMessage, CodexError> {
        self.require_state(ConnectionState::AwaitingInitialized)?;
        self.state = ConnectionState::Ready;
        Ok(OutboundMessage(
            json!({"method": "initialized", "params": {}}),
        ))
    }

    /// Does not override the user's model, approval policy, or configuration.
    pub fn start_thread(
        &mut self,
        id: RequestId,
        cwd: &str,
    ) -> Result<OutboundMessage, CodexError> {
        self.require_unbound_thread()?;
        valid_input(cwd)?;
        self.request(
            id,
            ClientRequestKind::StartThread,
            None,
            "thread/start",
            json!({"cwd": cwd}),
        )
    }

    /// The caller must first validate the persisted Lab session registration.
    /// No latest-session, rollout-path, or history-based resume is provided.
    pub fn resume_thread(
        &mut self,
        id: RequestId,
        session_id: NativeSessionId,
    ) -> Result<OutboundMessage, CodexError> {
        self.require_unbound_thread()?;
        let params = json!({"threadId": session_id.as_str()});
        self.request(
            id,
            ClientRequestKind::ResumeThread,
            Some(NativeEventScope::new(session_id, None)),
            "thread/resume",
            params,
        )
    }

    /// Resumes the same registered thread without hydrating its historical
    /// turns/items into the response. Native thread identity and explicit idle
    /// status still determine readiness; an active or unknown status blocks
    /// new work. The original [`Self::resume_thread`] retains full snapshots.
    pub fn resume_thread_without_turns(
        &mut self,
        id: RequestId,
        session_id: NativeSessionId,
    ) -> Result<OutboundMessage, CodexError> {
        let mut message = self.resume_thread(id, session_id)?;
        message.0["params"]["excludeTurns"] = json!(true);
        Ok(message)
    }

    /// Starts a text turn; an already active turn is never silently steered.
    pub fn start_turn(&mut self, id: RequestId, text: &str) -> Result<OutboundMessage, CodexError> {
        self.start_turn_with_effort(id, text, None)
    }

    /// An explicit effort accompanies every new turn, including turns of a resumed thread.
    pub fn start_turn_with_effort(
        &mut self,
        id: RequestId,
        text: &str,
        effort: Option<&str>,
    ) -> Result<OutboundMessage, CodexError> {
        self.start_turn_with_skills(id, text, effort, &[])
    }

    /// Explicit typed skills are supplied only after the caller's approved catalog match.
    pub fn start_turn_with_skills(
        &mut self,
        id: RequestId,
        text: &str,
        effort: Option<&str>,
        skills: &[SkillInput],
    ) -> Result<OutboundMessage, CodexError> {
        self.start_turn_with_options(id, text, None, effort, None, skills)
    }

    /// Starts a turn with optional per-turn `model` and `effort` overrides on `turn/start`.
    pub fn start_turn_with_options(
        &mut self,
        id: RequestId,
        text: &str,
        model: Option<&str>,
        effort: Option<&str>,
        service_tier: Option<Option<&str>>,
        skills: &[SkillInput],
    ) -> Result<OutboundMessage, CodexError> {
        if skills.len() > 32 {
            return Err(CodexError::InvalidInput);
        }
        let mut paths = BTreeSet::new();
        for skill in skills {
            valid_input(&skill.name)?;
            valid_input(&skill.path)?;
            if skill.name.len() > 256
                || skill.path.len() > 4096
                || skill
                    .name
                    .chars()
                    .chain(skill.path.chars())
                    .any(char::is_control)
                || !std::path::Path::new(&skill.path).is_absolute()
                || std::path::Path::new(&skill.path)
                    .components()
                    .any(|part| matches!(part, std::path::Component::ParentDir))
                || !paths.insert(&skill.path)
            {
                return Err(CodexError::InvalidInput);
            }
        }
        if let Some(model) = model
            && (model.trim().is_empty() || model.len() > 512 || model.chars().any(char::is_control))
        {
            return Err(CodexError::InvalidInput);
        }
        if !crate::reasoning::valid_reasoning_effort("codex", effort) {
            return Err(CodexError::InvalidInput);
        }
        let thread = self.bound_thread()?.clone();
        valid_input(text)?;
        if self.active_turn.is_some() {
            return Err(CodexError::TurnAlreadyActive);
        }
        if !self.ready_for_new_turn {
            return Err(CodexError::ThreadNeedsReconciliation);
        }
        self.require_no_pending(ClientRequestKind::StartTurn)?;
        self.require_no_pending(ClientRequestKind::CompactThread)?;
        let mut params =
            json!({"threadId": thread.as_str(), "input": [{"type": "text", "text": text}]});
        for skill in skills {
            params["input"]
                .as_array_mut()
                .expect("input array")
                .push(json!({"type":"skill","name":skill.name,"path":skill.path}));
        }
        if let Some(model) = model {
            params["model"] = json!(model);
        }
        if let Some(effort) = effort {
            params["effort"] = json!(effort);
        }
        // turn/start distinguishes omission (keep tier) from null (clear).
        if let Some(tier) = service_tier {
            params["serviceTier"] = json!(tier);
        }
        self.request(
            id,
            ClientRequestKind::StartTurn,
            Some(NativeEventScope::new(thread.clone(), None)),
            "turn/start",
            params,
        )
    }

    /// Requests an inline native code review turn (`review/start`) on the
    /// bound idle thread. Its response carries a standard `turn` object and
    /// follows the normal `StartTurn` lifecycle.
    pub fn start_review(
        &mut self,
        id: RequestId,
        branch: Option<&str>,
    ) -> Result<OutboundMessage, CodexError> {
        let thread = self.bound_thread()?.clone();
        if self.active_turn.is_some() {
            return Err(CodexError::TurnAlreadyActive);
        }
        if !self.ready_for_new_turn {
            return Err(CodexError::ThreadNeedsReconciliation);
        }
        self.require_no_pending(ClientRequestKind::StartTurn)?;
        self.require_no_pending(ClientRequestKind::CompactThread)?;
        let target = match branch.map(str::trim).filter(|b| !b.is_empty()) {
            Some(branch) => {
                valid_input(branch)?;
                json!({"type": "baseBranch", "branch": branch})
            }
            None => json!({"type": "uncommittedChanges"}),
        };
        self.request(
            id,
            ClientRequestKind::StartTurn,
            Some(NativeEventScope::new(thread.clone(), None)),
            "review/start",
            json!({
                "threadId": thread.as_str(),
                "target": target,
                "delivery": "inline"
            }),
        )
    }

    /// Requests active context compaction for the bound idle thread via
    /// `thread/compact/start`. Compaction runs as its own native turn; if the
    /// response carries a `turn` object it is adopted like `StartTurn`, and
    /// otherwise the subsequent `turn/started` notification adopts it.
    pub fn compact_thread(&mut self, id: RequestId) -> Result<OutboundMessage, CodexError> {
        let thread = self.bound_thread()?.clone();
        if self.active_turn.is_some() {
            return Err(CodexError::TurnAlreadyActive);
        }
        if !self.ready_for_new_turn {
            return Err(CodexError::ThreadNeedsReconciliation);
        }
        self.require_no_pending(ClientRequestKind::StartTurn)?;
        self.require_no_pending(ClientRequestKind::CompactThread)?;
        self.request(
            id,
            ClientRequestKind::CompactThread,
            Some(NativeEventScope::new(thread.clone(), None)),
            "thread/compact/start",
            json!({"threadId": thread.as_str()}),
        )
    }

    /// Inserts human input only into the exact already-active turn. This
    /// operation never falls back to starting a turn when it races completion.
    pub fn steer_turn(
        &mut self,
        id: RequestId,
        expected: &NativeTurnId,
        message_id: &str,
        text: &str,
    ) -> Result<OutboundMessage, CodexError> {
        let thread = self.bound_thread()?.clone();
        valid_input(message_id)?;
        valid_input(text)?;
        if self.active_turn.as_ref() != Some(expected) {
            return Err(CodexError::TurnMismatch);
        }
        if self.ended_turns.contains_key(expected) {
            return Err(CodexError::TurnEnded);
        }
        self.require_no_pending(ClientRequestKind::SteerTurn)?;
        self.request(id,ClientRequestKind::SteerTurn,Some(NativeEventScope::new(thread.clone(),Some(expected.clone()))),"turn/steer",
            json!({"threadId":thread.as_str(),"expectedTurnId":expected.as_str(),"clientUserMessageId":message_id,"input":[{"type":"text","text":text}]}))
    }

    /// The transport has positively reported NotWritten for this request.
    /// Its used ID remains reserved; the original native turn is unchanged.
    pub fn discard_unwritten_steer(&mut self, id: &RequestId) -> Result<(), CodexError> {
        if self
            .pending_client
            .get(id)
            .is_none_or(|pending| pending.kind != ClientRequestKind::SteerTurn)
        {
            return Err(CodexError::UnexpectedResponse);
        }
        self.pending_client.remove(id);
        Ok(())
    }

    /// Requests interruption; neither preparing nor acknowledging it ends a turn.
    pub fn interrupt(&mut self, id: RequestId) -> Result<OutboundMessage, CodexError> {
        let thread = self.bound_thread()?.clone();
        let turn = self.active_turn.clone().ok_or(CodexError::TurnNotActive)?;
        self.require_no_pending(ClientRequestKind::Interrupt)?;
        let params = json!({"threadId": thread.as_str(), "turnId": turn.as_str()});
        self.request(
            id,
            ClientRequestKind::Interrupt,
            Some(NativeEventScope::new(thread, Some(turn))),
            "turn/interrupt",
            params,
        )
    }

    /// Prepares one explicit response. Authorization is the caller's responsibility.
    /// Session-wide decisions require session-wide authorization by that caller.
    pub fn respond_approval(
        &mut self,
        id: &RequestId,
        decision: ApprovalDecision,
    ) -> Result<OutboundMessage, CodexError> {
        let pending = self
            .pending_server
            .get(id)
            .ok_or(CodexError::UnknownServerRequest)?;
        if pending.scope.is_none() || pending.user_input.is_some() {
            return Err(CodexError::NotApprovalRequest);
        }
        if pending
            .decisions
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(&decision))
        {
            return Err(CodexError::DecisionUnavailable);
        }
        let result = if pending.elicitation {
            json!({"action": decision.wire_value(), "content": null, "_meta": null})
        } else {
            json!({"decision": decision.wire_value()})
        };
        let message = OutboundMessage(json!({"id": id.value(), "result": result}));
        self.pending_server.remove(id);
        Ok(message)
    }

    /// Answers the exact native question set. `None` is explicit cancellation;
    /// an empty or partial answer map never silently becomes cancellation.
    pub fn respond_user_input(
        &mut self,
        id: &RequestId,
        answers: Option<UserInputAnswers>,
    ) -> Result<OutboundMessage, CodexError> {
        let input = self
            .pending_server
            .get(id)
            .ok_or(CodexError::UnknownServerRequest)?
            .user_input
            .as_ref()
            .ok_or(CodexError::NotUserInputRequest)?;
        if let Some(answers) = &answers {
            input.validate_answers(answers)?;
        }
        let answers = answers
            .unwrap_or_default()
            .into_iter()
            .map(|(id, answers)| (id, json!({"answers":answers})))
            .collect::<serde_json::Map<_, _>>();
        let message = OutboundMessage(json!({"id":id.value(),"result":{"answers":answers}}));
        self.pending_server.remove(id);
        Ok(message)
    }

    /// Explicitly rejects an unsupported server request instead of approving it.
    pub fn reject_unsupported(&mut self, id: &RequestId) -> Result<OutboundMessage, CodexError> {
        let pending = self
            .pending_server
            .get(id)
            .ok_or(CodexError::UnknownServerRequest)?;
        if pending.scope.is_some() {
            return Err(CodexError::NotApprovalRequest);
        }
        let message = OutboundMessage(
            json!({"id": id.value(), "error": {"code": -32601, "message": "Method not supported by PrismLab"}}),
        );
        self.pending_server.remove(id);
        Ok(message)
    }

    /// Validates one framed wire object, then atomically records its observation.
    /// Unknown methods remain visible and have no inferred run or turn scope.
    pub fn ingest(&mut self, value: Value) -> Result<CodexEvent, CodexError> {
        let event = self.decode(value)?;
        self.observe(&event);
        Ok(event)
    }

    fn request(
        &mut self,
        id: RequestId,
        kind: ClientRequestKind,
        scope: Option<NativeEventScope>,
        method: &str,
        params: Value,
    ) -> Result<OutboundMessage, CodexError> {
        if self.used_client_ids.contains(&id) {
            return Err(CodexError::DuplicateRequestId);
        }
        let message =
            OutboundMessage(json!({"id": id.value(), "method": method, "params": params}));
        self.used_client_ids.insert(id.clone());
        self.pending_client.insert(
            id,
            PendingClient {
                kind,
                scope,
                ended_during_request: BTreeSet::new(),
            },
        );
        Ok(message)
    }

    fn require_state(&self, expected: ConnectionState) -> Result<(), CodexError> {
        if self.state == expected {
            Ok(())
        } else {
            Err(CodexError::InvalidState)
        }
    }

    fn require_no_pending(&self, kind: ClientRequestKind) -> Result<(), CodexError> {
        if self
            .pending_client
            .values()
            .any(|pending| pending.kind == kind)
        {
            Err(CodexError::OperationPending)
        } else {
            Ok(())
        }
    }

    fn require_unbound_thread(&self) -> Result<(), CodexError> {
        self.require_state(ConnectionState::Ready)?;
        if self.thread.is_some() {
            return Err(CodexError::ThreadAlreadyBound);
        }
        self.require_no_pending(ClientRequestKind::StartThread)?;
        self.require_no_pending(ClientRequestKind::ResumeThread)
    }

    fn bound_thread(&self) -> Result<&NativeSessionId, CodexError> {
        self.require_state(ConnectionState::Ready)?;
        self.thread.as_ref().ok_or(CodexError::ThreadNotBound)
    }

    fn validate_thread(&self, thread: &NativeSessionId) -> Result<(), CodexError> {
        if self.bound_thread()? == thread {
            Ok(())
        } else {
            Err(CodexError::ThreadMismatch)
        }
    }

    fn validate_thread_status(&self, thread: &NativeSessionId) -> Result<(), CodexError> {
        self.require_state(ConnectionState::Ready)?;
        // Cold resume may broadcast a status before its response. Only the
        // exact registered resume identity can be observed before binding.
        let expected = self
            .thread
            .as_ref()
            .or_else(|| {
                self.pending_client
                    .values()
                    .find(|pending| pending.kind == ClientRequestKind::ResumeThread)
                    .and_then(|pending| pending.scope.as_ref())
                    .map(NativeEventScope::native_session_id)
            })
            .ok_or(CodexError::ThreadNotBound)?;
        if expected == thread {
            Ok(())
        } else {
            Err(CodexError::ThreadMismatch)
        }
    }

    fn validate_active_turn(&self, turn: &NativeTurnId) -> Result<(), CodexError> {
        if self
            .active_turn
            .as_ref()
            .is_some_and(|active| active != turn)
        {
            Err(CodexError::TurnMismatch)
        } else {
            Ok(())
        }
    }

    fn decode(&self, value: Value) -> Result<CodexEvent, CodexError> {
        let object = value.as_object().ok_or(CodexError::MalformedMessage)?;
        if let Some(version) = object.get("jsonrpc")
            && version != "2.0"
        {
            return Err(CodexError::MalformedMessage);
        }
        if object.contains_key("method") {
            if object.contains_key("result") || object.contains_key("error") {
                return Err(CodexError::MalformedMessage);
            }
            let method = required_str(&value, "method")?;
            if method.is_empty() {
                return Err(CodexError::MalformedMessage);
            }
            if let Some(id) = object.get("id") {
                return self.decode_server_request(RequestId::parse(id)?, method, &value);
            }
            return self.decode_notification(method, &value);
        }
        if object.contains_key("params")
            || object.contains_key("result") == object.contains_key("error")
        {
            return Err(CodexError::MalformedMessage);
        }
        let id = RequestId::parse(value.get("id").ok_or(CodexError::MalformedMessage)?)?;
        self.decode_response(id, value)
    }

    fn decode_response(&self, id: RequestId, value: Value) -> Result<CodexEvent, CodexError> {
        let pending = self
            .pending_client
            .get(&id)
            .ok_or(CodexError::UnexpectedResponse)?;
        if let Some(error) = value.get("error") {
            let code = error
                .get("code")
                .and_then(Value::as_i64)
                .ok_or(CodexError::MalformedMessage)?;
            required_str(error, "message")?;
            return Ok(CodexEvent::RequestFailed {
                request_id: id,
                operation: pending.kind,
                scope: pending.scope.clone(),
                code,
                payload: ProtocolPayload(value),
            });
        }
        let result = value
            .get("result")
            .filter(|result| result.is_object())
            .ok_or(CodexError::MalformedMessage)?;
        let event = match pending.kind {
            ClientRequestKind::Initialize => {
                required_str(result, "userAgent")?;
                CodexEvent::InitializationAccepted {
                    request_id: id,
                    payload: ProtocolPayload(value),
                }
            }
            ClientRequestKind::StartThread | ClientRequestKind::ResumeThread => {
                let thread = result.get("thread").ok_or(CodexError::MalformedMessage)?;
                let session_id = parse_thread(thread, "id")?;
                if pending
                    .scope
                    .as_ref()
                    .is_some_and(|scope| scope.native_session_id() != &session_id)
                {
                    return Err(CodexError::ThreadMismatch);
                }
                let resumed = pending.kind == ClientRequestKind::ResumeThread;
                let snapshot = thread_execution_state(thread, resumed)?;
                CodexEvent::ThreadEstablished {
                    request_id: id,
                    session_id,
                    resumed,
                    active_turn: snapshot.active_turn,
                    ended_turns: snapshot.ended_turns,
                    ready_for_new_turn: snapshot.ready_for_new_turn,
                    payload: ProtocolPayload(value),
                }
            }
            ClientRequestKind::StartTurn => {
                let turn = result.get("turn").ok_or(CodexError::MalformedMessage)?;
                let turn_id = parse_turn(turn, "id")?;
                require_in_progress(turn)?;
                if self.ended_turns.contains_key(&turn_id) {
                    if !pending.ended_during_request.contains(&turn_id) {
                        return Err(CodexError::TurnEnded);
                    }
                } else {
                    self.validate_active_turn(&turn_id)?;
                }
                let scope = NativeEventScope::new(
                    pending
                        .scope
                        .as_ref()
                        .ok_or(CodexError::InvalidState)?
                        .native_session_id()
                        .clone(),
                    Some(turn_id),
                );
                CodexEvent::TurnStartAccepted {
                    request_id: id,
                    scope,
                    payload: ProtocolPayload(value),
                }
            }
            ClientRequestKind::CompactThread => {
                let thread = pending
                    .scope
                    .as_ref()
                    .ok_or(CodexError::InvalidState)?
                    .native_session_id()
                    .clone();
                let turn_id = if let Some(turn) = result.get("turn").filter(|turn| !turn.is_null())
                {
                    let turn_id = parse_turn(turn, "id")?;
                    require_in_progress(turn)?;
                    if self.ended_turns.contains_key(&turn_id) {
                        if !pending.ended_during_request.contains(&turn_id) {
                            return Err(CodexError::TurnEnded);
                        }
                    } else {
                        self.validate_active_turn(&turn_id)?;
                    }
                    Some(turn_id)
                } else {
                    None
                };
                CodexEvent::CompactThreadAccepted {
                    request_id: id,
                    scope: NativeEventScope::new(thread, turn_id),
                    payload: ProtocolPayload(value),
                }
            }
            ClientRequestKind::SteerTurn => {
                let scope = pending.scope.clone().ok_or(CodexError::InvalidState)?;
                if scope.turn_id() != Some(&parse_turn(result, "turnId")?) {
                    return Err(CodexError::TurnMismatch);
                }
                CodexEvent::TurnSteerAccepted {
                    request_id: id,
                    scope,
                    payload: ProtocolPayload(value),
                }
            }
            ClientRequestKind::Interrupt => CodexEvent::InterruptAccepted {
                request_id: id,
                scope: pending.scope.clone().ok_or(CodexError::InvalidState)?,
                payload: ProtocolPayload(value),
            },
        };
        Ok(event)
    }

    fn decode_server_request(
        &self,
        id: RequestId,
        method: &str,
        value: &Value,
    ) -> Result<CodexEvent, CodexError> {
        self.require_state(ConnectionState::Ready)?;
        if self.used_server_ids.contains(&id) {
            return Err(CodexError::DuplicateRequestId);
        }
        if method == "item/tool/requestUserInput" {
            let params = value.get("params").ok_or(CodexError::MalformedMessage)?;
            let scope = self.server_scope(params)?;
            validate_item_id(params, "itemId")?;
            return Ok(CodexEvent::UserInputRequested {
                request_id: id,
                scope,
                input: UserInputRequest::parse(params)?,
                payload: ProtocolPayload(value.clone()),
            });
        }
        let kind = match method {
            "item/commandExecution/requestApproval" => ApprovalKind::CommandExecution,
            "item/fileChange/requestApproval" => ApprovalKind::FileChange,
            "mcpServer/elicitation/request" if is_mcp_tool_approval(&value["params"]) => {
                ApprovalKind::McpElicitation
            }
            _ => {
                return Ok(CodexEvent::UnsupportedRequest {
                    request_id: id,
                    payload: ProtocolPayload(value.clone()),
                });
            }
        };
        let params = value.get("params").ok_or(CodexError::MalformedMessage)?;
        let scope = self.server_scope(params)?;
        let available_decisions = if kind == ApprovalKind::McpElicitation {
            // There is no native itemId on this request. The channel must
            // uniquely correlate server/tool/arguments before presenting it.
            Some(vec![
                ApprovalDecision::Accept,
                ApprovalDecision::Decline,
                ApprovalDecision::Cancel,
            ])
        } else {
            validate_item_id(params, "itemId")?;
            offered_decisions(params)?
        };
        Ok(CodexEvent::ApprovalRequested {
            request_id: id,
            kind,
            scope,
            available_decisions,
            payload: ProtocolPayload(value.clone()),
        })
    }

    fn server_scope(&self, params: &Value) -> Result<NativeEventScope, CodexError> {
        let scope = direct_scope(params)?;
        self.validate_thread(scope.native_session_id())?;
        let turn = scope.turn_id().ok_or(CodexError::MalformedMessage)?;
        if self.ended_turns.contains_key(turn) {
            return Err(CodexError::TurnEnded);
        }
        self.validate_active_turn(turn)?;
        Ok(scope)
    }

    fn decode_notification(&self, method: &str, value: &Value) -> Result<CodexEvent, CodexError> {
        let params = value.get("params").unwrap_or(&Value::Null);
        let (kind, scope) = match method {
            "thread/started" => {
                let thread = params.get("thread").ok_or(CodexError::MalformedMessage)?;
                let thread = parse_thread(thread, "id")?;
                self.validate_thread(&thread)?;
                (
                    NotificationKind::ThreadStarted,
                    NativeEventScope::new(thread, None),
                )
            }
            "thread/status/changed" => {
                let thread = parse_thread(params, "threadId")?;
                self.validate_thread_status(&thread)?;
                let status =
                    parse_thread_state(params.get("status").ok_or(CodexError::MalformedMessage)?)?;
                (
                    NotificationKind::ThreadStatusChanged(status),
                    NativeEventScope::new(thread, None),
                )
            }
            "turn/started" | "turn/completed" => {
                let thread = parse_thread(params, "threadId")?;
                self.validate_thread(&thread)?;
                let turn = params.get("turn").ok_or(CodexError::MalformedMessage)?;
                let turn_id = parse_turn(turn, "id")?;
                let kind = if method == "turn/started" {
                    require_in_progress(turn)?;
                    if !self.ended_turns.contains_key(&turn_id) {
                        self.validate_active_turn(&turn_id)?;
                    }
                    NotificationKind::TurnStarted
                } else {
                    let outcome = turn_outcome(turn)?;
                    if self
                        .ended_turns
                        .get(&turn_id)
                        .is_some_and(|previous| previous != &outcome)
                    {
                        return Err(CodexError::ConflictingTurnOutcome);
                    }
                    NotificationKind::TurnCompleted(outcome)
                };
                (kind, NativeEventScope::new(thread, Some(turn_id)))
            }
            "item/started"
            | "item/completed"
            | "item/agentMessage/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/summaryPartAdded"
            | "item/reasoning/textDelta"
            | "turn/plan/updated"
            | "item/commandExecution/outputDelta"
            | "item/fileChange/outputDelta"
            | "thread/compacted"
            | "error" => {
                let scope = direct_scope(params)?;
                self.validate_thread(scope.native_session_id())?;
                let kind = match method {
                    "thread/compacted" => NotificationKind::ContextCompacted,
                    "item/started" | "item/completed" => {
                        let item = params.get("item").ok_or(CodexError::MalformedMessage)?;
                        validate_item_id(item, "id")?;
                        required_str(item, "type")?;
                        if item["type"] == "reasoning"
                            && let Some(summary) = item.get("summary")
                            && !summary
                                .as_array()
                                .is_some_and(|parts| parts.iter().all(Value::is_string))
                        {
                            return Err(CodexError::InvalidDisplayData);
                        }
                        if method == "item/started" {
                            NotificationKind::ItemStarted
                        } else {
                            NotificationKind::ItemCompleted
                        }
                    }
                    "error" => {
                        let error = params.get("error").ok_or(CodexError::MalformedMessage)?;
                        required_str(error, "message")?;
                        let will_retry = params
                            .get("willRetry")
                            .and_then(Value::as_bool)
                            .ok_or(CodexError::MalformedMessage)?;
                        NotificationKind::Error { will_retry }
                    }
                    "turn/plan/updated" => {
                        let steps = params["plan"]
                            .as_array()
                            .ok_or(CodexError::InvalidDisplayData)?;
                        for step in steps {
                            required_str(step, "step")
                                .map_err(|_| CodexError::InvalidDisplayData)?;
                            if !matches!(
                                step["status"].as_str(),
                                Some("pending" | "inProgress" | "completed")
                            ) {
                                return Err(CodexError::InvalidDisplayData);
                            }
                        }
                        NotificationKind::PlanUpdated
                    }
                    "item/reasoning/summaryPartAdded" => {
                        validate_item_id(params, "itemId")?;
                        required_index(params, "summaryIndex")?;
                        NotificationKind::ReasoningSummaryPartAdded
                    }
                    _ => {
                        validate_item_id(params, "itemId")?;
                        if matches!(
                            method,
                            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta"
                        ) {
                            required_str(params, "delta")
                                .map_err(|_| CodexError::InvalidDisplayData)?;
                        } else {
                            required_str(params, "delta")?;
                        }
                        match method {
                            "item/agentMessage/delta" => NotificationKind::AgentMessageDelta,
                            "item/reasoning/summaryTextDelta" => {
                                required_index(params, "summaryIndex")?;
                                NotificationKind::ReasoningSummaryDelta
                            }
                            "item/reasoning/textDelta" => {
                                required_index(params, "contentIndex")?;
                                NotificationKind::ReasoningTextDelta
                            }
                            "item/commandExecution/outputDelta" => {
                                NotificationKind::CommandOutputDelta
                            }
                            _ => NotificationKind::FileChangeOutputDelta,
                        }
                    }
                };
                (kind, scope)
            }
            "thread/tokenUsage/updated" => {
                let thread = parse_thread(params, "threadId")?;
                if self.thread.is_none()
                    && self.pending_client.values().any(|pending| {
                        pending.kind == ClientRequestKind::StartThread
                            || (pending.kind == ClientRequestKind::ResumeThread
                                && pending
                                    .scope
                                    .as_ref()
                                    .is_some_and(|scope| scope.native_session_id() == &thread))
                    })
                {
                    // Startup/history usage can precede the start/resume
                    // response. Do not bind its thread or poison the handshake.
                    return Err(CodexError::InvalidDisplayData);
                }
                self.validate_thread(&thread)?;
                // Native startup/recovery can publish usage with no turn.
                // This is optional display data, not a bad turn identity.
                if params["turnId"].is_null()
                    || params["turnId"]
                        .as_str()
                        .is_some_and(|id| id.trim().is_empty())
                {
                    return Err(CodexError::InvalidDisplayData);
                }
                let turn = parse_turn(params, "turnId")?;
                if !params["tokenUsage"].is_object() {
                    return Err(CodexError::InvalidDisplayData);
                }
                (
                    NotificationKind::TokenUsageUpdated,
                    NativeEventScope::new(thread, Some(turn)),
                )
            }
            "serverRequest/resolved" => {
                let thread = parse_thread(params, "threadId")?;
                self.validate_thread(&thread)?;
                let id = RequestId::parse(
                    params
                        .get("requestId")
                        .ok_or(CodexError::MalformedMessage)?,
                )?;
                return Ok(CodexEvent::RequestResolved {
                    request_id: id,
                    scope: NativeEventScope::new(thread, None),
                    payload: ProtocolPayload(value.clone()),
                });
            }
            _ => {
                return Ok(CodexEvent::UnknownNotification {
                    payload: ProtocolPayload(value.clone()),
                });
            }
        };
        Ok(CodexEvent::Notification {
            kind,
            scope,
            payload: ProtocolPayload(value.clone()),
        })
    }

    fn observe(&mut self, event: &CodexEvent) {
        match event {
            CodexEvent::InitializationAccepted { request_id, .. } => {
                self.pending_client.remove(request_id);
                self.state = ConnectionState::AwaitingInitialized;
            }
            CodexEvent::ThreadEstablished {
                request_id,
                session_id,
                active_turn,
                ended_turns,
                ready_for_new_turn,
                ..
            } => {
                self.pending_client.remove(request_id);
                self.thread = Some(session_id.clone());
                self.active_turn = active_turn.clone();
                self.ended_turns = ended_turns.clone();
                self.ready_for_new_turn = *ready_for_new_turn;
            }
            CodexEvent::TurnStartAccepted {
                request_id, scope, ..
            } => {
                self.pending_client.remove(request_id);
                self.observe_start(scope);
            }
            CodexEvent::CompactThreadAccepted {
                request_id, scope, ..
            } => {
                let ended_during = self
                    .pending_client
                    .remove(request_id)
                    .is_some_and(|pending| !pending.ended_during_request.is_empty());
                if scope.turn_id().is_some() {
                    self.observe_start(scope);
                } else if self.active_turn.is_none() && !ended_during {
                    self.ready_for_new_turn = false;
                }
            }
            CodexEvent::InterruptAccepted { request_id, .. }
            | CodexEvent::TurnSteerAccepted { request_id, .. } => {
                self.pending_client.remove(request_id);
            }
            CodexEvent::RequestFailed {
                request_id,
                operation,
                ..
            } => {
                self.pending_client.remove(request_id);
                if *operation == ClientRequestKind::Initialize {
                    self.state = ConnectionState::Fresh;
                }
            }
            CodexEvent::Notification {
                kind: NotificationKind::TurnStarted,
                scope,
                ..
            } => self.observe_start(scope),
            CodexEvent::Notification {
                kind: NotificationKind::ThreadStatusChanged(status),
                ..
            } => {
                // The resume response, not an earlier broadcast, establishes
                // the recovered thread and its execution state.
                if self.thread.is_some() {
                    self.ready_for_new_turn = *status == ThreadState::Idle;
                }
            }
            CodexEvent::Notification {
                kind: NotificationKind::TurnCompleted(outcome),
                scope,
                ..
            } => {
                if let Some(turn) = scope.turn_id() {
                    if self.ended_turns.insert(turn.clone(), *outcome).is_none() {
                        for pending in self.pending_client.values_mut() {
                            if matches!(
                                pending.kind,
                                ClientRequestKind::StartTurn | ClientRequestKind::CompactThread
                            ) {
                                pending.ended_during_request.insert(turn.clone());
                            }
                        }
                    }
                    if self.active_turn.as_ref() == Some(turn) {
                        self.active_turn = None;
                        self.ready_for_new_turn = true;
                    }
                    self.pending_server.retain(|_, pending| {
                        pending.scope.as_ref().and_then(NativeEventScope::turn_id) != Some(turn)
                    });
                }
            }
            CodexEvent::ApprovalRequested {
                request_id,
                kind,
                scope,
                available_decisions,
                ..
            } => {
                self.used_server_ids.insert(request_id.clone());
                self.pending_server.insert(
                    request_id.clone(),
                    PendingServer {
                        scope: Some(scope.clone()),
                        decisions: available_decisions.clone(),
                        elicitation: *kind == ApprovalKind::McpElicitation,
                        user_input: None,
                    },
                );
            }
            CodexEvent::UnsupportedRequest { request_id, .. } => {
                self.used_server_ids.insert(request_id.clone());
                self.pending_server.insert(
                    request_id.clone(),
                    PendingServer {
                        scope: None,
                        decisions: None,
                        elicitation: false,
                        user_input: None,
                    },
                );
            }
            CodexEvent::RequestResolved { request_id, .. } => {
                self.pending_server.remove(request_id);
                self.used_server_ids.insert(request_id.clone());
            }
            CodexEvent::UserInputRequested {
                request_id,
                scope,
                input,
                ..
            } => {
                self.used_server_ids.insert(request_id.clone());
                self.pending_server.insert(
                    request_id.clone(),
                    PendingServer {
                        scope: Some(scope.clone()),
                        decisions: None,
                        elicitation: false,
                        user_input: Some(input.clone()),
                    },
                );
            }
            CodexEvent::Notification { .. } | CodexEvent::UnknownNotification { .. } => {}
        }
    }

    fn observe_start(&mut self, scope: &NativeEventScope) {
        if let Some(turn) = scope.turn_id()
            && !self.ended_turns.contains_key(turn)
        {
            self.active_turn = Some(turn.clone());
            self.ready_for_new_turn = false;
        }
    }
}

/// Native Skill selection, separate from ordinary text that happens to mention an id.
#[derive(Clone, PartialEq, Eq)]
pub struct SkillInput {
    pub name: String,
    pub path: String,
}
impl fmt::Debug for SkillInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SkillInput([REDACTED])")
    }
}

fn valid_input(value: &str) -> Result<(), CodexError> {
    if value.trim().is_empty() || value.contains('\0') {
        Err(CodexError::InvalidInput)
    } else {
        Ok(())
    }
}

fn required_str<'a>(value: &'a Value, key: &str) -> Result<&'a str, CodexError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or(CodexError::MalformedMessage)
}

fn parse_thread(value: &Value, key: &str) -> Result<NativeSessionId, CodexError> {
    NativeSessionId::new(required_str(value, key)?).map_err(|_| CodexError::InvalidIdentity)
}

fn parse_turn(value: &Value, key: &str) -> Result<NativeTurnId, CodexError> {
    NativeTurnId::new(required_str(value, key)?).map_err(|_| CodexError::InvalidIdentity)
}

fn validate_item_id(value: &Value, key: &str) -> Result<(), CodexError> {
    NativeSessionId::new(required_str(value, key)?)
        .map(|_| ())
        .map_err(|_| CodexError::InvalidIdentity)
}

fn required_index(value: &Value, key: &str) -> Result<u64, CodexError> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(CodexError::InvalidDisplayData)
}

fn direct_scope(params: &Value) -> Result<NativeEventScope, CodexError> {
    Ok(NativeEventScope::new(
        parse_thread(params, "threadId")?,
        Some(parse_turn(params, "turnId")?),
    ))
}

fn require_in_progress(turn: &Value) -> Result<(), CodexError> {
    if required_str(turn, "status")? == "inProgress" {
        Ok(())
    } else {
        Err(CodexError::UnsupportedTurnStatus)
    }
}

fn turn_outcome(turn: &Value) -> Result<TurnOutcome, CodexError> {
    match required_str(turn, "status")? {
        "completed" => Ok(TurnOutcome::Completed),
        "interrupted" => Ok(TurnOutcome::Interrupted),
        "failed" => Ok(TurnOutcome::Failed),
        _ => Err(CodexError::UnsupportedTurnStatus),
    }
}

fn parse_thread_state(value: &Value) -> Result<ThreadState, CodexError> {
    match required_str(value, "type")? {
        "notLoaded" => Ok(ThreadState::NotLoaded),
        "idle" => Ok(ThreadState::Idle),
        "systemError" => Ok(ThreadState::SystemError),
        "active" => Ok(ThreadState::Active),
        _ => Err(CodexError::MalformedMessage),
    }
}

struct ThreadExecutionState {
    active_turn: Option<NativeTurnId>,
    ended_turns: BTreeMap<NativeTurnId, TurnOutcome>,
    ready_for_new_turn: bool,
}

fn thread_execution_state(
    thread: &Value,
    resumed: bool,
) -> Result<ThreadExecutionState, CodexError> {
    let mut active_turn = None;
    let mut ended_turns = BTreeMap::new();
    if let Some(turns) = thread.get("turns") {
        for turn in turns.as_array().ok_or(CodexError::MalformedMessage)? {
            let id = parse_turn(turn, "id")?;
            match required_str(turn, "status")? {
                "inProgress" => {
                    if active_turn.replace(id).is_some() {
                        return Err(CodexError::TurnMismatch);
                    }
                }
                _ => {
                    let outcome = turn_outcome(turn)?;
                    if ended_turns
                        .insert(id, outcome)
                        .is_some_and(|previous| previous != outcome)
                    {
                        return Err(CodexError::ConflictingTurnOutcome);
                    }
                }
            }
        }
    }
    if active_turn
        .as_ref()
        .is_some_and(|turn| ended_turns.contains_key(turn))
    {
        return Err(CodexError::ConflictingTurnOutcome);
    }
    let state = thread.get("status").map(parse_thread_state).transpose()?;
    if active_turn.is_some() && state == Some(ThreadState::Idle) {
        return Err(CodexError::MalformedMessage);
    }
    let ready = active_turn.is_none()
        && (state == Some(ThreadState::Idle) || (!resumed && state.is_none()));
    Ok(ThreadExecutionState {
        active_turn,
        ended_turns,
        ready_for_new_turn: ready,
    })
}

fn is_mcp_tool_approval(params: &Value) -> bool {
    params["mode"] == "form"
        && params["requestedSchema"] == json!({"type": "object", "properties": {}})
        && params["_meta"]["codex_approval_kind"] == "mcp_tool_call"
        && params["_meta"]["tool_params"].is_object()
        && params["serverName"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
        && params["turnId"].as_str().is_some_and(|id| !id.is_empty())
        && params["message"].is_string()
}

fn offered_decisions(params: &Value) -> Result<Option<Vec<ApprovalDecision>>, CodexError> {
    let Some(decisions) = params
        .get("availableDecisions")
        .filter(|value| !value.is_null())
    else {
        return Ok(None);
    };
    let decisions = decisions.as_array().ok_or(CodexError::MalformedMessage)?;
    let mut supported = Vec::new();
    for decision in decisions {
        let parsed = match decision.as_str() {
            Some("accept") => Some(ApprovalDecision::Accept),
            Some("acceptForSession") => Some(ApprovalDecision::AcceptForSession),
            Some("decline") => Some(ApprovalDecision::Decline),
            Some("cancel") => Some(ApprovalDecision::Cancel),
            Some(_) => None,
            None if decision.is_object() => None,
            None => return Err(CodexError::MalformedMessage),
        };
        if let Some(decision) = parsed {
            supported.push(decision);
        }
    }
    Ok(Some(supported))
}

#[cfg(test)]
mod compaction_tests {
    use super::*;

    fn bound_protocol() -> CodexProtocol {
        let mut protocol = CodexProtocol::new();
        protocol
            .initialize(
                RequestId::Integer(1),
                ClientInfo {
                    name: "prismlab".into(),
                    title: Some("PrismLab".into()),
                    version: "0.1.0".into(),
                },
            )
            .unwrap();
        protocol
            .ingest(json!({"id": 1, "result": {"userAgent": "codex-test"}}))
            .unwrap();
        protocol.initialized().unwrap();
        protocol
            .start_thread(RequestId::Integer(2), "D:/workspace")
            .unwrap();
        protocol
            .ingest(json!({
                "id": 2,
                "result": {"thread": {"id": "thread-1", "status": {"type": "idle"}}}
            }))
            .unwrap();
        protocol
    }

    #[test]
    fn compact_thread_encodes_request_and_adopts_returned_turn() {
        let mut protocol = bound_protocol();
        let frame = protocol.compact_thread(RequestId::Integer(3)).unwrap();
        assert_eq!(
            frame.as_value(),
            &json!({
                "id": 3,
                "method": "thread/compact/start",
                "params": {"threadId": "thread-1"}
            })
        );
        // While compaction request is pending, neither a second compaction nor a turn can start.
        assert_eq!(
            protocol.compact_thread(RequestId::Integer(4)),
            Err(CodexError::OperationPending)
        );
        assert_eq!(
            protocol.start_turn(RequestId::Integer(4), "hello"),
            Err(CodexError::OperationPending)
        );

        let accepted = protocol
            .ingest(json!({
                "id": 3,
                "result": {"turn": {"id": "compact-turn-1", "status": "inProgress"}}
            }))
            .unwrap();
        assert!(matches!(
            accepted,
            CodexEvent::CompactThreadAccepted {
                request_id: RequestId::Integer(3),
                ref scope,
                ..
            } if scope.native_session_id().as_str() == "thread-1"
                && scope.turn_id().map(|id| id.as_str()) == Some("compact-turn-1")
        ));
        assert_eq!(
            protocol.active_turn_id().map(|id| id.as_str()),
            Some("compact-turn-1")
        );
        assert_eq!(
            protocol.start_turn(RequestId::Integer(4), "hello"),
            Err(CodexError::TurnAlreadyActive)
        );

        let started = protocol
            .ingest(json!({
                "method": "turn/started",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-turn-1", "status": "inProgress"}
                }
            }))
            .unwrap();
        assert!(matches!(
            started,
            CodexEvent::Notification {
                kind: NotificationKind::TurnStarted,
                ..
            }
        ));
        let compacted = protocol
            .ingest(json!({
                "method": "thread/compacted",
                "params": {"threadId": "thread-1", "turnId": "compact-turn-1"}
            }))
            .unwrap();
        assert!(matches!(
            compacted,
            CodexEvent::Notification {
                kind: NotificationKind::ContextCompacted,
                ..
            }
        ));
        let completed = protocol
            .ingest(json!({
                "method": "turn/completed",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-turn-1", "status": "completed"}
                }
            }))
            .unwrap();
        assert!(matches!(
            completed,
            CodexEvent::Notification {
                kind: NotificationKind::TurnCompleted(TurnOutcome::Completed),
                ..
            }
        ));
        assert!(protocol.active_turn_id().is_none());
        // Idle again: subsequent ordinary turn succeeds.
        assert!(
            protocol
                .start_turn(RequestId::Integer(4), "continue")
                .is_ok()
        );

        let review = protocol
            .start_review(RequestId::Integer(5), Some("main"))
            .unwrap_err();
        assert_eq!(review, CodexError::OperationPending);
    }

    #[test]
    fn start_review_encodes_uncommitted_and_branch_targets() {
        let mut protocol = bound_protocol();
        let frame = protocol
            .start_review(RequestId::Integer(3), None)
            .unwrap()
            .into_value();
        assert_eq!(frame["method"], "review/start");
        assert_eq!(frame["params"]["target"]["type"], "uncommittedChanges");
        assert_eq!(frame["params"]["delivery"], "inline");

        let mut protocol2 = bound_protocol();
        let frame2 = protocol2
            .start_review(RequestId::Integer(3), Some("main"))
            .unwrap()
            .into_value();
        assert_eq!(frame2["method"], "review/start");
        assert_eq!(frame2["params"]["target"]["type"], "baseBranch");
        assert_eq!(frame2["params"]["target"]["branch"], "main");
    }

    #[test]
    fn compact_thread_handles_empty_response_out_of_order_turn_and_rejection() {
        // Case 1: standard Codex v2 empty `{}` response followed by turn/started -> turn/completed.
        let mut protocol = bound_protocol();
        protocol.compact_thread(RequestId::Integer(3)).unwrap();
        let accepted = protocol.ingest(json!({"id": 3, "result": {}})).unwrap();
        assert!(matches!(
            accepted,
            CodexEvent::CompactThreadAccepted { ref scope, .. } if scope.turn_id().is_none()
        ));
        // Still not ready for a new turn until the standalone compaction turn completes.
        assert_eq!(
            protocol.start_turn(RequestId::Integer(4), "too early"),
            Err(CodexError::ThreadNeedsReconciliation)
        );
        protocol
            .ingest(json!({
                "method": "turn/started",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-turn-2", "status": "inProgress"}
                }
            }))
            .unwrap();
        assert_eq!(
            protocol.active_turn_id().map(|id| id.as_str()),
            Some("compact-turn-2")
        );
        protocol
            .ingest(json!({
                "method": "turn/completed",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-turn-2", "status": "completed"}
                }
            }))
            .unwrap();
        assert!(protocol.start_turn(RequestId::Integer(4), "after").is_ok());

        // Case 2: compaction turn completes before `{}` response arrives.
        let mut protocol = bound_protocol();
        protocol.compact_thread(RequestId::Integer(3)).unwrap();
        protocol
            .ingest(json!({
                "method": "turn/started",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-turn-3", "status": "inProgress"}
                }
            }))
            .unwrap();
        protocol
            .ingest(json!({
                "method": "turn/completed",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-turn-3", "status": "completed"}
                }
            }))
            .unwrap();
        protocol.ingest(json!({"id": 3, "result": {}})).unwrap();
        assert!(protocol.start_turn(RequestId::Integer(4), "ready").is_ok());

        // Case 3: JSON-RPC error clears pending compaction without breaking the thread.
        let mut protocol = bound_protocol();
        protocol.compact_thread(RequestId::Integer(3)).unwrap();
        let failed = protocol
            .ingest(json!({
                "id": 3,
                "error": {"code": -32600, "message": "nothing to compact"}
            }))
            .unwrap();
        assert!(matches!(
            failed,
            CodexEvent::RequestFailed {
                operation: ClientRequestKind::CompactThread,
                code: -32600,
                ..
            }
        ));
        assert!(
            protocol
                .start_turn(RequestId::Integer(4), "still works")
                .is_ok()
        );

        // Case 4: busy thread refuses compaction.
        protocol
            .ingest(json!({
                "id": 4,
                "result": {"turn": {"id": "normal-turn", "status": "inProgress"}}
            }))
            .unwrap();
        assert_eq!(
            protocol.compact_thread(RequestId::Integer(5)),
            Err(CodexError::TurnAlreadyActive)
        );
    }
}
