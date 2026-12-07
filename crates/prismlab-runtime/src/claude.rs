//! Offline Claude Code stream-json control protocol.
//!
//! One codec belongs to one exclusive native stream and one prepared Lab run
//! input. It never launches a process, authorizes a tool, or records a Lab
//! submission. On resume, native output remains unassociated until the exact
//! prepared input is echoed by the native runtime.

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
};

use prismlab_domain::NativeSessionId;
use serde_json::{Value, json};

use crate::{NativeEventScope, ScopedNativeEvent};

/// JSON requiring explicit access before it can be inspected or transmitted.
///
/// Debug formatting never includes prompts, tool arguments, or native output.
/// Callers must apply their own data policy before persisting or exporting it.
#[derive(Clone, PartialEq, Eq)]
pub struct ClaudePayload(Value);

impl ClaudePayload {
    pub fn as_value(&self) -> &Value {
        &self.0
    }

    pub fn into_value(self) -> Value {
        self.0
    }
}

impl fmt::Debug for ClaudePayload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ClaudePayload(<redacted>)")
    }
}

/// Protocol errors contain field names, never untrusted wire values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeError {
    InvalidField(&'static str),
    InvalidSessionId,
    ForeignSession,
    InitializationAlreadyRequested,
    NotInitialized,
    InputAlreadyPrepared,
    InputNotFinished,
    DuplicateInput,
    NoActiveInput,
    InputNotAcknowledged,
    UnexpectedInput,
    DuplicateRequestId,
    UnknownRequestId,
    RequestAlreadyResolved,
    InterruptAlreadyPending,
}

impl fmt::Display for ClaudeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidField(field) => {
                write!(formatter, "invalid Claude protocol field: {field}")
            }
            Self::InvalidSessionId => formatter.write_str("Claude session ID must be a UUID"),
            Self::ForeignSession => {
                formatter.write_str("Claude event targets a different native session")
            }
            Self::InitializationAlreadyRequested => {
                formatter.write_str("Claude initialization was already requested")
            }
            Self::NotInitialized => formatter.write_str("Claude initialization is not confirmed"),
            Self::InputAlreadyPrepared => {
                formatter.write_str("this Claude stream already has a prepared run input")
            }
            Self::InputNotFinished => {
                formatter.write_str("the previous Claude input or control request is still active")
            }
            Self::DuplicateInput => formatter.write_str("the Claude input UUID was already used"),
            Self::NoActiveInput => formatter.write_str("Claude has no active prepared input"),
            Self::InputNotAcknowledged => {
                formatter.write_str("Claude has not echoed the prepared input")
            }
            Self::UnexpectedInput => {
                formatter.write_str("Claude echoed another input on the exclusive run stream")
            }
            Self::DuplicateRequestId => formatter.write_str("Claude request ID was already used"),
            Self::UnknownRequestId => formatter.write_str("Claude request ID is not registered"),
            Self::RequestAlreadyResolved => {
                formatter.write_str("Claude request is no longer pending")
            }
            Self::InterruptAlreadyPending => {
                formatter.write_str("Claude interrupt already has a pending response")
            }
        }
    }
}

impl Error for ClaudeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlOperation {
    Initialize,
    Interrupt,
    SetModel,
    ApplyFlagSettings,
    SetPermissionMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitializationState {
    New,
    Requested,
    Ready,
    Rejected,
}

/// A native result's outcome, not a Lab submission or acceptance decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOutcome {
    Success,
    Failure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnassociatedReason {
    AwaitingInputEcho,
    AfterNativeResult,
    OtherUserMessage,
}

/// A caller-supplied decision for one pending tool request.
///
/// Allowing retains the exact original input. Persistent permission updates
/// and native permission suggestions are deliberately not applied here.
#[derive(Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    AllowOriginalInput,
    Deny { message: String, interrupt: bool },
}

impl fmt::Debug for PermissionDecision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::AllowOriginalInput => "PermissionDecision::AllowOriginalInput",
            Self::Deny { .. } => "PermissionDecision::Deny(<redacted>)",
        })
    }
}

/// Recognized protocol facts; raw content is retained behind redacted Debug.
///
/// Only input-correlated variants expose a scope. Session initialization and
/// control acknowledgements are not evidence that a Lab run has started.
#[derive(Clone, PartialEq, Eq)]
pub enum ClaudeEvent {
    ControlSucceeded {
        request_id: String,
        operation: ControlOperation,
        response: ClaudePayload,
    },
    ControlFailed {
        request_id: String,
        operation: ControlOperation,
        response: ClaudePayload,
    },
    SessionInitialized {
        session_id: NativeSessionId,
        payload: ClaudePayload,
    },
    InputAcknowledged {
        session_id: NativeSessionId,
        message_id: String,
    },
    Assistant {
        session_id: NativeSessionId,
        payload: ClaudePayload,
    },
    User {
        session_id: NativeSessionId,
        payload: ClaudePayload,
    },
    Stream {
        session_id: NativeSessionId,
        payload: ClaudePayload,
    },
    System {
        session_id: NativeSessionId,
        payload: ClaudePayload,
    },
    NativeResult {
        session_id: NativeSessionId,
        outcome: NativeOutcome,
        payload: ClaudePayload,
    },
    PermissionRequested {
        session_id: NativeSessionId,
        request_id: String,
        tool_use_id: String,
        tool_name: String,
        input: ClaudePayload,
        payload: ClaudePayload,
    },
    PermissionCancelled {
        session_id: NativeSessionId,
        request_id: String,
    },
    /// Native replay of the exact response it read. This is not tool completion.
    PermissionResponseEchoed {
        request_id: String,
    },
    UnsupportedControlRequest {
        request_id: String,
        payload: ClaudePayload,
        rejection: ClaudePayload,
    },
    Unassociated {
        reason: UnassociatedReason,
        payload: ClaudePayload,
    },
    Unknown {
        payload: ClaudePayload,
    },
}

impl fmt::Debug for ClaudeEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::ControlSucceeded { .. } => "ControlSucceeded",
            Self::ControlFailed { .. } => "ControlFailed",
            Self::SessionInitialized { .. } => "SessionInitialized",
            Self::InputAcknowledged { .. } => "InputAcknowledged",
            Self::Assistant { .. } => "Assistant",
            Self::User { .. } => "User",
            Self::Stream { .. } => "Stream",
            Self::System { .. } => "System",
            Self::NativeResult { .. } => "NativeResult",
            Self::PermissionRequested { .. } => "PermissionRequested",
            Self::PermissionCancelled { .. } => "PermissionCancelled",
            Self::PermissionResponseEchoed { .. } => "PermissionResponseEchoed",
            Self::UnsupportedControlRequest { .. } => "UnsupportedControlRequest",
            Self::Unassociated { .. } => "Unassociated",
            Self::Unknown { .. } => "Unknown",
        };
        write!(formatter, "ClaudeEvent::{name}(<redacted>)")
    }
}

impl ScopedNativeEvent for ClaudeEvent {
    fn scope(&self) -> Option<NativeEventScope> {
        let session_id = match self {
            Self::InputAcknowledged { session_id, .. }
            | Self::Assistant { session_id, .. }
            | Self::User { session_id, .. }
            | Self::Stream { session_id, .. }
            | Self::System { session_id, .. }
            | Self::NativeResult { session_id, .. }
            | Self::PermissionRequested { session_id, .. }
            | Self::PermissionCancelled { session_id, .. } => session_id,
            _ => return None,
        };
        Some(NativeEventScope::new(session_id.clone(), None))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ControlRequest {
    operation: ControlOperation,
    pending: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct PreparedInput {
    message_id: String,
    text: String,
    acknowledged: bool,
    result_observed: bool,
    /// Maintenance slash commands (such as `/compact`) may complete with a
    /// `result` frame and `<local-command-stdout>` replay without echoing the
    /// triggering user prompt UUID.
    echo_optional: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PermissionState {
    Pending,
    ResponsePrepared,
    ResponseEchoed,
    Cancelled,
    Unsupported,
}

#[derive(Clone, PartialEq, Eq)]
struct PermissionRequest {
    input: ClaudePayload,
    state: PermissionState,
    response: Option<ClaudePayload>,
}

/// Pure state machine for one exclusive stream and one Lab run input.
///
/// Outgoing methods prepare JSON; they never assert successful transmission.
/// Retain prepared frames until the transport records its own write outcome.
/// A failed write with unknown side effects requires transport reconciliation,
/// not rebuilding a new codec and blindly replaying the input.
#[derive(Clone, PartialEq, Eq)]
pub struct ClaudeCodec {
    session_id: NativeSessionId,
    initialization: InitializationState,
    controls: BTreeMap<String, ControlRequest>,
    permissions: BTreeMap<String, PermissionRequest>,
    input: Option<PreparedInput>,
    used_inputs: BTreeSet<String>,
}

impl fmt::Debug for ClaudeCodec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClaudeCodec")
            .field("initialization", &self.initialization)
            .field("control_requests", &self.controls.len())
            .field("permission_requests", &self.permissions.len())
            .field("input_prepared", &self.input.is_some())
            .finish_non_exhaustive()
    }
}

impl ClaudeCodec {
    /// The application must establish Lab ownership of this session first.
    pub fn new(session_id: NativeSessionId) -> Result<Self, ClaudeError> {
        validate_session(&session_id)?;
        Ok(Self {
            session_id,
            initialization: InitializationState::New,
            controls: BTreeMap::new(),
            permissions: BTreeMap::new(),
            input: None,
            used_inputs: BTreeSet::new(),
        })
    }

    pub fn initialization_state(&self) -> InitializationState {
        self.initialization
    }

    /// Whether any input (ordinary turn or maintenance `/compact`) has already
    /// been prepared on this stream.
    pub fn has_input(&self) -> bool {
        self.input.is_some()
    }

    pub fn initialize(&mut self, request_id: &str) -> Result<ClaudePayload, ClaudeError> {
        if self.initialization != InitializationState::New {
            return Err(ClaudeError::InitializationAlreadyRequested);
        }
        let payload = self.prepare_control(request_id, ControlOperation::Initialize)?;
        self.initialization = InitializationState::Requested;
        Ok(payload)
    }

    /// Prepares a UUID-tagged message for stream-json stdin.
    ///
    /// Preparing an input does not mean it was delivered, echoed, or executed.
    /// This codec must not be reused for another run or another input.
    pub fn user_input(
        &mut self,
        message_id: &str,
        text: &str,
    ) -> Result<ClaudePayload, ClaudeError> {
        self.require_initialized()?;
        if self.input.is_some() {
            return Err(ClaudeError::InputAlreadyPrepared);
        }
        if !is_uuid(message_id) {
            return Err(ClaudeError::InvalidField("uuid"));
        }
        if self.used_inputs.contains(message_id) {
            return Err(ClaudeError::DuplicateInput);
        }
        require_text(text, "message.content")?;
        let payload = ClaudePayload(json!({
            "type": "user",
            "session_id": self.session_id.as_str(),
            "parent_tool_use_id": null,
            "uuid": message_id,
            "message": {"role": "user", "content": text}
        }));
        let slash_command = text.trim_start().starts_with('/');
        self.input = Some(PreparedInput {
            message_id: message_id.to_owned(),
            text: text.to_owned(),
            acknowledged: false,
            result_observed: false,
            echo_optional: slash_command,
        });
        self.used_inputs.insert(message_id.to_owned());
        Ok(payload)
    }

    /// Prepares a maintenance `/compact` slash-command turn on an idle stream
    /// (both before the first user turn on a resumed session and after a
    /// completed prior turn). Because Claude Code's `/compact` may settle
    /// without echoing the triggering prompt UUID (instead emitting
    /// `<local-command-stdout>` / summary user frames), `echo_optional` permits
    /// associating the maintenance `system` and `result` frames safely.
    pub fn compact_input(&mut self, message_id: &str) -> Result<ClaudePayload, ClaudeError> {
        self.require_initialized()?;
        if self
            .input
            .as_ref()
            .is_some_and(|previous| !previous.result_observed)
            || self.controls.values().any(|request| {
                request.pending
                    && matches!(
                        request.operation,
                        ControlOperation::Initialize | ControlOperation::Interrupt
                    )
            })
            || self
                .permissions
                .values()
                .any(|request| request.state == PermissionState::Pending)
        {
            return Err(ClaudeError::InputNotFinished);
        }
        if !is_uuid(message_id) {
            return Err(ClaudeError::InvalidField("uuid"));
        }
        if self.used_inputs.contains(message_id) {
            return Err(ClaudeError::DuplicateInput);
        }
        let payload = ClaudePayload(json!({
            "type": "user",
            "session_id": self.session_id.as_str(),
            "parent_tool_use_id": null,
            "uuid": message_id,
            "message": {"role": "user", "content": "/compact"}
        }));
        self.input = Some(PreparedInput {
            message_id: message_id.to_owned(),
            text: "/compact".to_owned(),
            acknowledged: false,
            result_observed: false,
            echo_optional: true,
        });
        self.used_inputs.insert(message_id.to_owned());
        Ok(payload)
    }

    /// Explicit multi-turn continuation after the previous native result. The
    /// original `user_input` entry point retains its single-input contract.
    /// The owning conversation must persist a new delivery/turn before calling.
    pub fn next_user_input(
        &mut self,
        message_id: &str,
        text: &str,
    ) -> Result<ClaudePayload, ClaudeError> {
        self.require_initialized()?;
        let previous = self.input.as_ref().ok_or(ClaudeError::NoActiveInput)?;
        if !previous.result_observed
            || self.controls.values().any(|request| {
                request.pending
                    && matches!(
                        request.operation,
                        ControlOperation::Initialize | ControlOperation::Interrupt
                    )
            })
            || self
                .permissions
                .values()
                .any(|request| request.state == PermissionState::Pending)
        {
            return Err(ClaudeError::InputNotFinished);
        }
        let previous = self.input.take();
        match self.user_input(message_id, text) {
            Ok(payload) => Ok(payload),
            Err(error) => {
                self.input = previous;
                Err(error)
            }
        }
    }

    /// Prepares an interrupt request; its acknowledgement is not process exit.
    pub fn interrupt(&mut self, request_id: &str) -> Result<ClaudePayload, ClaudeError> {
        self.require_initialized()?;
        if self
            .input
            .as_ref()
            .is_none_or(|input| input.result_observed)
        {
            return Err(ClaudeError::NoActiveInput);
        }
        if self
            .controls
            .values()
            .any(|request| request.pending && request.operation == ControlOperation::Interrupt)
        {
            return Err(ClaudeError::InterruptAlreadyPending);
        }
        self.prepare_control(request_id, ControlOperation::Interrupt)
    }

    /// Prepares a live `set_model` control request (`"default"` restores native default).
    pub fn set_model(
        &mut self,
        request_id: &str,
        model: &str,
    ) -> Result<ClaudePayload, ClaudeError> {
        self.require_initialized()?;
        if model.trim().is_empty() || model.len() > 512 || model.chars().any(char::is_control) {
            return Err(ClaudeError::InvalidField("request.model"));
        }
        self.prepare_control_payload(
            request_id,
            ControlOperation::SetModel,
            json!({"subtype": "set_model", "model": model}),
        )
    }

    /// Prepares a live `apply_flag_settings` control request merging flag settings.
    pub fn apply_flag_settings(
        &mut self,
        request_id: &str,
        settings: Value,
    ) -> Result<ClaudePayload, ClaudeError> {
        self.require_initialized()?;
        if !settings.is_object() {
            return Err(ClaudeError::InvalidField("request.settings"));
        }
        self.prepare_control_payload(
            request_id,
            ControlOperation::ApplyFlagSettings,
            json!({"subtype": "apply_flag_settings", "settings": settings}),
        )
    }

    /// Prepares a live `set_permission_mode` request for the modes PrismLab
    /// can safely switch within an already-running session.
    pub fn set_permission_mode(
        &mut self,
        request_id: &str,
        mode: &str,
    ) -> Result<ClaudePayload, ClaudeError> {
        self.require_initialized()?;
        if !matches!(mode, "default" | "bypassPermissions") {
            return Err(ClaudeError::InvalidField("request.mode"));
        }
        self.prepare_control_payload(
            request_id,
            ControlOperation::SetPermissionMode,
            json!({"subtype": "set_permission_mode", "mode": mode}),
        )
    }

    /// Parses one complete JSON frame. Every `Err` leaves the codec unchanged.
    ///
    /// Unknown messages remain inspectable. Unsupported inbound control requests
    /// include an explicit error reply which the caller must transmit or fail
    /// the transport; they never receive an implicit permission grant.
    pub fn receive(&mut self, frame: Value) -> Result<ClaudeEvent, ClaudeError> {
        require_object(&frame, "frame")?;
        self.validate_wire_session(&frame, false)?;
        match required_string(&frame, "type")? {
            "control_response" => self.receive_control_response(frame),
            "control_request" => self.receive_control_request(frame),
            "control_cancel_request" => self.receive_control_cancel(frame),
            "user" => self.receive_user(frame),
            "system" => self.receive_system(frame),
            "assistant" => {
                self.validate_wire_session(&frame, true)?;
                validate_message(&frame, "assistant")?;
                Ok(
                    self.associated_or(frame, |session_id, payload| ClaudeEvent::Assistant {
                        session_id,
                        payload,
                    }),
                )
            }
            "stream_event" => {
                self.validate_wire_session(&frame, true)?;
                let event = required_object(&frame, "event")?;
                required_string(event, "type")?;
                Ok(
                    self.associated_or(frame, |session_id, payload| ClaudeEvent::Stream {
                        session_id,
                        payload,
                    }),
                )
            }
            "result" => self.receive_result(frame),
            _ => Ok(ClaudeEvent::Unknown {
                payload: ClaudePayload(frame),
            }),
        }
    }

    /// Prepares one answer without claiming that the native runtime received it.
    pub fn respond_permission(
        &mut self,
        request_id: &str,
        decision: PermissionDecision,
    ) -> Result<ClaudePayload, ClaudeError> {
        let request = self
            .permissions
            .get(request_id)
            .ok_or(ClaudeError::UnknownRequestId)?;
        if request.state != PermissionState::Pending {
            return Err(ClaudeError::RequestAlreadyResolved);
        }
        let response = match decision {
            PermissionDecision::AllowOriginalInput => {
                self.require_active_input()?;
                json!({"behavior": "allow", "updatedInput": request.input.as_value()})
            }
            PermissionDecision::Deny { message, interrupt } => {
                require_text(&message, "permission.message")?;
                json!({"behavior": "deny", "message": message, "interrupt": interrupt})
            }
        };
        let payload = ClaudePayload(json!({
            "type": "control_response",
            "response": {"subtype": "success", "request_id": request_id, "response": response}
        }));
        let request = self
            .permissions
            .get_mut(request_id)
            .expect("validated permission request");
        request.state = PermissionState::ResponsePrepared;
        request.response = Some(payload.clone());
        Ok(payload)
    }

    fn require_initialized(&self) -> Result<(), ClaudeError> {
        if self.initialization != InitializationState::Ready {
            return Err(ClaudeError::NotInitialized);
        }
        Ok(())
    }

    fn require_active_input(&self) -> Result<(), ClaudeError> {
        self.require_initialized()?;
        let input = self.input.as_ref().ok_or(ClaudeError::NoActiveInput)?;
        if input.result_observed {
            return Err(ClaudeError::NoActiveInput);
        }
        if !input.acknowledged {
            return Err(ClaudeError::InputNotAcknowledged);
        }
        Ok(())
    }

    fn prepare_control(
        &mut self,
        request_id: &str,
        operation: ControlOperation,
    ) -> Result<ClaudePayload, ClaudeError> {
        let subtype = match operation {
            ControlOperation::Initialize => "initialize",
            ControlOperation::Interrupt => "interrupt",
            ControlOperation::SetModel
            | ControlOperation::ApplyFlagSettings
            | ControlOperation::SetPermissionMode => {
                return Err(ClaudeError::InvalidField("request.subtype"));
            }
        };
        self.prepare_control_payload(request_id, operation, json!({"subtype": subtype}))
    }

    fn prepare_control_payload(
        &mut self,
        request_id: &str,
        operation: ControlOperation,
        request: Value,
    ) -> Result<ClaudePayload, ClaudeError> {
        validate_id(request_id, "request_id")?;
        if self.controls.contains_key(request_id) {
            return Err(ClaudeError::DuplicateRequestId);
        }
        let payload = ClaudePayload(json!({
            "type": "control_request", "request_id": request_id, "request": request
        }));
        self.controls.insert(
            request_id.to_owned(),
            ControlRequest {
                operation,
                pending: true,
            },
        );
        Ok(payload)
    }

    fn validate_wire_session(&self, frame: &Value, required: bool) -> Result<(), ClaudeError> {
        match frame.get("session_id") {
            Some(Value::String(value)) if value == self.session_id.as_str() => Ok(()),
            Some(Value::String(_)) => Err(ClaudeError::ForeignSession),
            None if !required => Ok(()),
            _ => Err(ClaudeError::InvalidField("session_id")),
        }
    }

    fn receive_control_response(&mut self, frame: Value) -> Result<ClaudeEvent, ClaudeError> {
        let response = required_object(&frame, "response")?;
        let id = required_id(response, "request_id")?;
        if let Some(request) = self.permissions.get_mut(id)
            && (request.response.as_ref().map(ClaudePayload::as_value) == Some(&frame)
                || !self.controls.contains_key(id))
        {
            if request.state != PermissionState::ResponsePrepared {
                return Err(ClaudeError::RequestAlreadyResolved);
            }
            if request.response.as_ref().map(ClaudePayload::as_value) != Some(&frame) {
                return Err(ClaudeError::InvalidField("permission.response_echo"));
            }
            request.state = PermissionState::ResponseEchoed;
            return Ok(ClaudeEvent::PermissionResponseEchoed {
                request_id: id.to_owned(),
            });
        }
        let request = self.controls.get(id).ok_or(ClaudeError::UnknownRequestId)?;
        if !request.pending {
            return Err(ClaudeError::RequestAlreadyResolved);
        }
        let operation = request.operation;
        let success = match required_string(response, "subtype")? {
            "success" => {
                if operation == ControlOperation::Initialize {
                    required_object(response, "response")?;
                } else if let Some(value) = response.get("response")
                    && !value.is_null()
                {
                    require_object(value, "response.response")?;
                }
                true
            }
            "error" => {
                if response
                    .get("error")
                    .is_some_and(|error| !error.is_string())
                {
                    return Err(ClaudeError::InvalidField("response.error"));
                }
                false
            }
            _ => return Err(ClaudeError::InvalidField("response.subtype")),
        };
        let request_id = id.to_owned();
        self.controls
            .get_mut(&request_id)
            .expect("validated control request")
            .pending = false;
        if operation == ControlOperation::Initialize {
            self.initialization = if success {
                InitializationState::Ready
            } else {
                InitializationState::Rejected
            };
        }
        let response = ClaudePayload(frame);
        Ok(if success {
            ClaudeEvent::ControlSucceeded {
                request_id,
                operation,
                response,
            }
        } else {
            ClaudeEvent::ControlFailed {
                request_id,
                operation,
                response,
            }
        })
    }

    fn receive_control_request(&mut self, frame: Value) -> Result<ClaudeEvent, ClaudeError> {
        let id = required_id(&frame, "request_id")?;
        let request = required_object(&frame, "request")?;
        let subtype = required_string(request, "subtype")?;
        if self.permissions.contains_key(id) {
            return Err(ClaudeError::DuplicateRequestId);
        }
        if subtype != "can_use_tool" {
            let request_id = id.to_owned();
            let rejection = ClaudePayload(json!({
                "type": "control_response",
                "response": {"subtype": "error", "request_id": request_id,
                    "error": "Unsupported Claude control request"}
            }));
            self.permissions.insert(
                request_id.clone(),
                PermissionRequest {
                    input: ClaudePayload(Value::Null),
                    state: PermissionState::Unsupported,
                    response: None,
                },
            );
            return Ok(ClaudeEvent::UnsupportedControlRequest {
                request_id,
                payload: ClaudePayload(frame),
                rejection,
            });
        }
        self.require_active_input()?;
        let tool_use_id = required_id(request, "tool_use_id")?.to_owned();
        let tool_name = required_id(request, "tool_name")?.to_owned();
        let input = ClaudePayload(required_object(request, "input")?.clone());
        if request
            .get("permission_suggestions")
            .is_some_and(|suggestions| !suggestions.is_array() && !suggestions.is_null())
        {
            return Err(ClaudeError::InvalidField("permission_suggestions"));
        }
        let request_id = id.to_owned();
        self.permissions.insert(
            request_id.clone(),
            PermissionRequest {
                input: input.clone(),
                state: PermissionState::Pending,
                response: None,
            },
        );
        Ok(ClaudeEvent::PermissionRequested {
            session_id: self.session_id.clone(),
            request_id,
            tool_use_id,
            tool_name,
            input,
            payload: ClaudePayload(frame),
        })
    }

    fn receive_control_cancel(&mut self, frame: Value) -> Result<ClaudeEvent, ClaudeError> {
        let id = required_id(&frame, "request_id")?;
        let request = self
            .permissions
            .get(id)
            .ok_or(ClaudeError::UnknownRequestId)?;
        if matches!(
            request.state,
            PermissionState::Cancelled | PermissionState::Unsupported
        ) {
            return Err(ClaudeError::RequestAlreadyResolved);
        }
        let request_id = id.to_owned();
        self.permissions
            .get_mut(&request_id)
            .expect("validated permission request")
            .state = PermissionState::Cancelled;
        Ok(ClaudeEvent::PermissionCancelled {
            session_id: self.session_id.clone(),
            request_id,
        })
    }

    fn receive_user(&mut self, frame: Value) -> Result<ClaudeEvent, ClaudeError> {
        self.validate_wire_session(&frame, true)?;
        let message = validate_message(&frame, "user")?;
        let is_replay = match frame.get("isReplay") {
            None => false,
            Some(Value::Bool(value)) => *value,
            _ => return Err(ClaudeError::InvalidField("isReplay")),
        };
        let message_id = match frame.get("uuid") {
            None => None,
            Some(Value::String(id)) if is_uuid(id) => Some(id.as_str()),
            _ => return Err(ClaudeError::InvalidField("uuid")),
        };
        let top_level = match frame.get("parent_tool_use_id") {
            None | Some(Value::Null) => true,
            Some(Value::String(id)) => {
                validate_id(id, "parent_tool_use_id")?;
                false
            }
            _ => return Err(ClaudeError::InvalidField("parent_tool_use_id")),
        };
        if is_replay && top_level {
            if let Some(input) = &self.input
                && !input.result_observed
            {
                if message_id == Some(input.message_id.as_str()) {
                    if !matches_input_content(&message["content"], &input.text) {
                        return Err(ClaudeError::InvalidField("message.content"));
                    }
                    let message_id = input.message_id.clone();
                    self.input
                        .as_mut()
                        .expect("validated prepared input")
                        .acknowledged = true;
                    return Ok(ClaudeEvent::InputAcknowledged {
                        session_id: self.session_id.clone(),
                        message_id,
                    });
                }
                if input.acknowledged && !input.echo_optional {
                    return Err(ClaudeError::UnexpectedInput);
                }
            }
            return Ok(ClaudeEvent::Unassociated {
                reason: UnassociatedReason::OtherUserMessage,
                payload: ClaudePayload(frame),
            });
        }
        Ok(
            self.associated_or(frame, |session_id, payload| ClaudeEvent::User {
                session_id,
                payload,
            }),
        )
    }

    fn receive_system(&self, frame: Value) -> Result<ClaudeEvent, ClaudeError> {
        self.validate_wire_session(&frame, true)?;
        if required_string(&frame, "subtype")? == "init" {
            return Ok(ClaudeEvent::SessionInitialized {
                session_id: self.session_id.clone(),
                payload: ClaudePayload(frame),
            });
        }
        Ok(
            self.associated_or(frame, |session_id, payload| ClaudeEvent::System {
                session_id,
                payload,
            }),
        )
    }

    fn receive_result(&mut self, frame: Value) -> Result<ClaudeEvent, ClaudeError> {
        self.validate_wire_session(&frame, true)?;
        let subtype = required_string(&frame, "subtype")?;
        let outcome = match frame.get("is_error") {
            Some(Value::Bool(true)) => NativeOutcome::Failure,
            Some(Value::Bool(false)) if subtype == "success" => NativeOutcome::Success,
            Some(Value::Bool(false)) => return Err(ClaudeError::InvalidField("result.subtype")),
            _ => return Err(ClaudeError::InvalidField("is_error")),
        };
        if frame
            .get("result")
            .is_some_and(|result| !result.is_string())
        {
            return Err(ClaudeError::InvalidField("result"));
        }
        if let Some(errors) = frame.get("errors")
            && !errors
                .as_array()
                .is_some_and(|errors| errors.iter().all(Value::is_string))
        {
            return Err(ClaudeError::InvalidField("errors"));
        }
        let event = self.associated_or(frame, |session_id, payload| ClaudeEvent::NativeResult {
            session_id,
            outcome,
            payload,
        });
        if matches!(event, ClaudeEvent::NativeResult { .. }) {
            self.input
                .as_mut()
                .expect("associated input")
                .result_observed = true;
        }
        Ok(event)
    }

    fn associated_or(
        &self,
        frame: Value,
        associated: impl FnOnce(NativeSessionId, ClaudePayload) -> ClaudeEvent,
    ) -> ClaudeEvent {
        let reason = match &self.input {
            Some(input) if input.result_observed => UnassociatedReason::AfterNativeResult,
            Some(input) if input.acknowledged || input.echo_optional => {
                return associated(self.session_id.clone(), ClaudePayload(frame));
            }
            _ => UnassociatedReason::AwaitingInputEcho,
        };
        ClaudeEvent::Unassociated {
            reason,
            payload: ClaudePayload(frame),
        }
    }
}

/// Produces only an exact native resume selector, never a picker or latest lookup.
///
/// The caller must validate the Lab registration, project, instance, and private
/// native-state directory before using these arguments in an actual process.
pub fn resume_arguments(session_id: &NativeSessionId) -> Result<Vec<String>, ClaudeError> {
    validate_session(session_id)?;
    Ok(vec!["--resume".to_owned(), session_id.as_str().to_owned()])
}

/// Produces an explicit session identity for a newly authorized Lab session.
pub fn new_session_arguments(session_id: &NativeSessionId) -> Result<Vec<String>, ClaudeError> {
    validate_session(session_id)?;
    Ok(vec![
        "--session-id".to_owned(),
        session_id.as_str().to_owned(),
    ])
}

/// Produces explicit fork arguments that branch a validated `source` session
/// into a distinct Lab-owned `new` UUID without mutating the source transcript.
pub fn fork_arguments(
    source: &NativeSessionId,
    new: &NativeSessionId,
) -> Result<Vec<String>, ClaudeError> {
    validate_session(source)?;
    validate_session(new)?;
    if source == new {
        return Err(ClaudeError::InvalidField("session_id"));
    }
    Ok(vec![
        "--resume".to_owned(),
        source.as_str().to_owned(),
        "--fork-session".to_owned(),
        "--session-id".to_owned(),
        new.as_str().to_owned(),
    ])
}

fn validate_session(session_id: &NativeSessionId) -> Result<(), ClaudeError> {
    if !is_uuid(session_id.as_str()) {
        return Err(ClaudeError::InvalidSessionId);
    }
    Ok(())
}

fn is_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn require_text<'a>(value: &'a str, field: &'static str) -> Result<&'a str, ClaudeError> {
    if value.trim().is_empty() {
        return Err(ClaudeError::InvalidField(field));
    }
    Ok(value)
}

fn validate_id<'a>(value: &'a str, field: &'static str) -> Result<&'a str, ClaudeError> {
    require_text(value, field)?;
    if value
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(ClaudeError::InvalidField(field));
    }
    Ok(value)
}

fn require_object<'a>(value: &'a Value, field: &'static str) -> Result<&'a Value, ClaudeError> {
    if !value.is_object() {
        return Err(ClaudeError::InvalidField(field));
    }
    Ok(value)
}

fn required_object<'a>(value: &'a Value, field: &'static str) -> Result<&'a Value, ClaudeError> {
    require_object(value.get(field).unwrap_or(&Value::Null), field)
}

fn required_string<'a>(value: &'a Value, field: &'static str) -> Result<&'a str, ClaudeError> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or(ClaudeError::InvalidField(field))
        .and_then(|value| require_text(value, field))
}

fn required_id<'a>(value: &'a Value, field: &'static str) -> Result<&'a str, ClaudeError> {
    validate_id(required_string(value, field)?, field)
}

fn validate_message<'a>(frame: &'a Value, role: &str) -> Result<&'a Value, ClaudeError> {
    let message = required_object(frame, "message")?;
    if required_string(message, "role")? != role {
        return Err(ClaudeError::InvalidField("message.role"));
    }
    if !message
        .get("content")
        .is_some_and(|value| value.is_string() || value.is_array())
    {
        return Err(ClaudeError::InvalidField("message.content"));
    }
    Ok(message)
}

fn matches_input_content(content: &Value, text: &str) -> bool {
    if content.as_str() == Some(text) {
        return true;
    }
    content.as_array().is_some_and(|blocks| {
        blocks.len() == 1
            && blocks[0].get("type").and_then(Value::as_str) == Some("text")
            && blocks[0].get("text").and_then(Value::as_str) == Some(text)
    })
}

#[cfg(test)]
mod fork_and_compact_tests {
    use super::*;

    const SOURCE: &str = "10000000-0000-4000-8000-000000000001";
    const TARGET: &str = "10000000-0000-4000-8000-000000000002";
    const INPUT_1: &str = "20000000-0000-4000-8000-000000000001";
    const INPUT_2: &str = "20000000-0000-4000-8000-000000000002";

    fn ready_codec() -> ClaudeCodec {
        let mut codec = ClaudeCodec::new(NativeSessionId::new(SOURCE).unwrap()).unwrap();
        codec.initialize("init-1").unwrap();
        codec
            .receive(json!({
                "type": "control_response",
                "response": {"subtype": "success", "request_id": "init-1", "response": {}}
            }))
            .unwrap();
        codec
    }

    #[test]
    fn fork_arguments_builds_explicit_flags_and_rejects_invalid_or_identical_ids() {
        let source = NativeSessionId::new(SOURCE).unwrap();
        let target = NativeSessionId::new(TARGET).unwrap();
        assert_eq!(
            fork_arguments(&source, &target).unwrap(),
            vec!["--resume", SOURCE, "--fork-session", "--session-id", TARGET]
        );
        assert_eq!(
            fork_arguments(&source, &source),
            Err(ClaudeError::InvalidField("session_id"))
        );
        let invalid = NativeSessionId::new("not-a-uuid").unwrap();
        assert_eq!(
            fork_arguments(&invalid, &target),
            Err(ClaudeError::InvalidSessionId)
        );
        assert_eq!(
            fork_arguments(&source, &invalid),
            Err(ClaudeError::InvalidSessionId)
        );
    }

    #[test]
    fn compact_input_supports_cold_resume_echo_less_replay_and_next_turn() {
        let mut codec = ready_codec();
        assert!(!codec.has_input());
        let frame = codec.compact_input(INPUT_1).unwrap();
        assert!(codec.has_input());
        assert_eq!(
            frame.as_value(),
            &json!({
                "type": "user",
                "session_id": SOURCE,
                "parent_tool_use_id": null,
                "uuid": INPUT_1,
                "message": {"role": "user", "content": "/compact"}
            })
        );
        // Second compact while first has no result is rejected.
        assert_eq!(
            codec.compact_input(INPUT_2),
            Err(ClaudeError::InputNotFinished)
        );
        // Echo-less `/compact` may emit `<local-command-stdout>` user replay without matching uuid.
        let replay = codec
            .receive(json!({
                "type": "user",
                "session_id": SOURCE,
                "isReplay": true,
                "parent_tool_use_id": null,
                "message": {"role": "user", "content": "<local-command-stdout>Compacted</local-command-stdout>"}
            }))
            .unwrap();
        assert!(matches!(
            replay,
            ClaudeEvent::Unassociated {
                reason: UnassociatedReason::OtherUserMessage,
                ..
            }
        ));
        // Result settles the echo-less maintenance input.
        let result = codec
            .receive(json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "session_id": SOURCE,
                "result": ""
            }))
            .unwrap();
        assert!(matches!(
            result,
            ClaudeEvent::NativeResult {
                outcome: NativeOutcome::Success,
                ..
            }
        ));
        // Ordinary turn immediately follows via `next_user_input`.
        let next = codec.next_user_input(INPUT_2, "Proceed with plan").unwrap();
        assert_eq!(next.as_value()["message"]["content"], "Proceed with plan");
    }
}
