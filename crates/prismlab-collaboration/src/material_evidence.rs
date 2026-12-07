//! Exact material reads prepared outside the controller lock. A result is
//! published only while its original caller and control state remain valid.

use std::{fmt, future::Future, path::PathBuf};

use prismlab_application::{
    MaterialEvidenceOwner, MaterialEvidenceRef, MaterialRef, PdfExcerpt, PdfExcerptRequest,
    TextExcerpt, TextExcerptRequest,
};
use prismlab_domain::{TaskControl, TaskId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{CollaborationError as E, *};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialReadIdentity {
    owner: MaterialEvidenceOwner,
    store_id: String,
    material: MaterialRef,
}

/// Contains an already-opened captured file or authoritative inline record.
/// No path from a client is accepted. Expensive hashing belongs to prepare.
pub struct MaterialReadPlan {
    identity: MaterialReadIdentity,
    bytes: MaterialBytes,
}

impl fmt::Debug for MaterialReadPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MaterialReadPlan")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl MaterialReadPlan {
    pub fn identity(&self) -> MaterialReadIdentity {
        self.identity.clone()
    }
    pub fn into_parts(self) -> (MaterialEvidenceOwner, MaterialBytes) {
        (self.identity.owner, self.bytes)
    }
    pub fn prepare_text(
        mut self,
        request: TextExcerptRequest,
    ) -> Result<TextExcerpt, MaterialExcerptError> {
        if self.bytes.view.kind == "markdown" {
            self.bytes.expected_digest = self
                .bytes
                .text
                .as_deref()
                .map(crate::material_integrity::digest);
        }
        material_text_excerpt(self.identity.owner, self.bytes, request)
    }
    pub fn verify_text_reference(
        mut self,
        reference: &prismlab_application::MaterialEvidenceRef,
    ) -> Result<String, MaterialExcerptError> {
        if self.bytes.view.kind == "markdown" {
            self.bytes.expected_digest = self
                .bytes
                .text
                .as_deref()
                .map(crate::material_integrity::digest);
        }
        verify_material_text_reference(self.identity.owner, self.bytes, reference)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialExcerptCall {
    pub material_id: String,
    pub version: String,
    pub range: prismlab_application::TextLineRange,
    #[serde(default)]
    pub cursor: Option<prismlab_application::TextExcerptCursor>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialPdfExcerptCall {
    pub material_id: String,
    pub version: String,
    pub page: u32,
    #[serde(default)]
    pub cursor: Option<prismlab_application::PdfExcerptCursor>,
}

impl MaterialPdfExcerptCall {
    pub(crate) fn validate(&self) -> Result<(), E> {
        prismlab_application::validate_material_refs(&[MaterialRef {
            material_id: self.material_id.clone(),
            version: self.version.clone(),
        }])
        .map_err(app_error)?;
        if self.page == 0 {
            return Err(E::InvalidInput);
        }
        Ok(())
    }
    fn request(self) -> PdfExcerptRequest {
        PdfExcerptRequest {
            page: self.page,
            cursor: self.cursor,
        }
    }
}

impl MaterialExcerptCall {
    pub(crate) fn validate(&self) -> Result<(), E> {
        prismlab_application::validate_material_refs(&[MaterialRef {
            material_id: self.material_id.clone(),
            version: self.version.clone(),
        }])
        .map_err(app_error)?;
        if self.range.start_line == 0
            || self
                .range
                .end_line
                .is_some_and(|end| end < self.range.start_line)
        {
            return Err(E::InvalidInput);
        }
        Ok(())
    }
    fn request(&self) -> TextExcerptRequest {
        TextExcerptRequest {
            range: self.range.clone(),
            cursor: self.cursor.clone(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct EvidenceCaller {
    identity: MaterialReadIdentity,
    session_id: String,
    attempt_id: String,
    turn_id: String,
    instance_id: String,
    role: MessageAuthor,
    worker: Option<WorkerAssignment>,
}

/// Validated built-in browser tool invocation handed to the Web host's
/// `BrowserHub` outside the controller mutex.
pub struct BrowserToolPreparation {
    pub rpc_id: Value,
    pub project_id: String,
    pub conversation_id: String,
    pub workspace: PathBuf,
    pub private_state: PathBuf,
    pub actor_label: String,
    pub tool_name: String,
    pub arguments: Value,
}

/// Old bridge methods complete synchronously. Only bounded evidence work is
/// returned to the HTTP owner for lock-free preparation.
pub enum BridgePreparation {
    Immediate(Option<Value>),
    Material(Box<MaterialToolPreparation>),
    Pdf(Box<MaterialPdfToolPreparation>),
    /// A call to an on-demand MCP server: the host starts or reaches the
    /// server without the owner lock (`library`).
    Mcp(Box<crate::McpToolPreparation>),
    /// A call to PrismLab's built-in shared browser (`lab_browser_*`),
    /// executed by the Web host's `BrowserHub` outside the owner lock.
    Browser(Box<BrowserToolPreparation>),
}

struct MaterialToolCall {
    caller: EvidenceCaller,
    rpc_id: Value,
    call_id: String,
    request: Value,
}
pub struct MaterialToolPreparation {
    call: MaterialToolCall,
    arguments: MaterialExcerptCall,
    plan: MaterialReadPlan,
}
pub struct MaterialPdfToolPreparation {
    call: MaterialToolCall,
    arguments: MaterialPdfExcerptCall,
    plan: MaterialReadPlan,
}

#[derive(Serialize)]
#[serde(untagged)]
enum MaterialToolExcerpt {
    Text(TextExcerpt),
    Pdf(PdfExcerpt),
}
impl MaterialToolExcerpt {
    fn reference(&self) -> &MaterialEvidenceRef {
        match self {
            Self::Text(value) => &value.reference,
            Self::Pdf(value) => &value.reference,
        }
    }
}

pub struct PreparedMaterialTool {
    call: MaterialToolCall,
    result: Result<MaterialToolExcerpt, &'static str>,
}

impl MaterialToolPreparation {
    pub fn prepare(self) -> PreparedMaterialTool {
        let result = self
            .plan
            .prepare_text(self.arguments.request())
            .map(MaterialToolExcerpt::Text)
            .map_err(|error| error.code());
        PreparedMaterialTool {
            call: self.call,
            result,
        }
    }
}

impl MaterialPdfToolPreparation {
    /// The host owns the bounded, cancellable PDF helper. Its future executes
    /// outside the controller lock; publication still uses the frozen caller.
    pub async fn prepare<F, Fut>(self, extract: F) -> PreparedMaterialTool
    where
        F: FnOnce(MaterialEvidenceOwner, MaterialBytes, PdfExcerptRequest) -> Fut,
        Fut: Future<Output = Result<PdfExcerpt, &'static str>>,
    {
        let (owner, bytes) = self.plan.into_parts();
        let result = extract(owner, bytes, self.arguments.request())
            .await
            .map(MaterialToolExcerpt::Pdf);
        PreparedMaterialTool {
            call: self.call,
            result,
        }
    }

    pub(crate) fn unavailable(self) -> PreparedMaterialTool {
        PreparedMaterialTool {
            call: self.call,
            result: Err("pdf_helper_unavailable"),
        }
    }
}

// Requests and results may contain source text; Debug only exposes the phase.
impl fmt::Debug for BrowserToolPreparation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserToolPreparation")
            .field("project_id", &self.project_id)
            .field("conversation_id", &self.conversation_id)
            .field("tool_name", &self.tool_name)
            .finish_non_exhaustive()
    }
}
impl fmt::Debug for BridgePreparation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Immediate(_) => "BridgePreparation::Immediate(..)",
            Self::Material(_) => "BridgePreparation::Material(..)",
            Self::Pdf(_) => "BridgePreparation::Pdf(..)",
            Self::Mcp(_) => "BridgePreparation::Mcp(..)",
            Self::Browser(_) => "BridgePreparation::Browser(..)",
        })
    }
}
impl fmt::Debug for MaterialToolPreparation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MaterialToolPreparation")
            .field("call_id", &self.call.call_id)
            .finish_non_exhaustive()
    }
}
impl fmt::Debug for MaterialPdfToolPreparation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MaterialPdfToolPreparation")
            .field("call_id", &self.call.call_id)
            .finish_non_exhaustive()
    }
}
impl fmt::Debug for PreparedMaterialTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedMaterialTool")
            .field("call_id", &self.call.call_id)
            .field("prepared", &self.result.is_ok())
            .finish_non_exhaustive()
    }
}

pub fn format_browser_tool_response(rpc_id: Value, result: Result<Value, String>) -> Value {
    match result {
        Ok(Value::String(text)) => json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "content": [{ "type": "text", "text": text }],
                "isError": false
            }
        }),
        Ok(val) => json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "content": [{ "type": "text", "text": val.to_string() }],
                "isError": false
            }
        }),
        Err(msg) => json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "content": [{ "type": "text", "text": msg }],
                "isError": true
            }
        }),
    }
}

pub(crate) fn evidence_rpc(id: &Value, result: Result<Value, Value>) -> Value {
    let (payload, error) = match result {
        Ok(value) => (value, false),
        Err(value) => (value, true),
    };
    json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":payload.to_string()}],"isError":error}})
}
fn control_error(error: E) -> Value {
    json!({"code":match error { E::IdempotencyConflict => "idempotency_conflict", E::AuthorizationRequired => "authorization_required", E::Forbidden => "forbidden", E::InvalidTransition => "invalid_transition", E::Busy => "busy", E::NotFound => "not_found", E::InvalidInput => "invalid_request", _ => "evidence_unavailable" },"message":error.to_string(),"lab_status":format!("{}:{}",if error.outcome_unknown(){"outcome_unknown"}else{"refused"},error.code())})
}

impl ProjectController {
    pub(crate) fn bridge_session(&self, token: &str) -> Result<String, E> {
        self.ensure_handoff_idle()?;
        self.channels
            .iter()
            .find(|(_, c)| {
                !c.closed
                    && !c.failed
                    && !c.stopping()
                    && crate::tools::constant_time_token_eq(&c.context.bridge_token, token)
            })
            .map(|(id, _)| id.clone())
            .ok_or(E::Forbidden)
    }

    fn evidence_owner(&self) -> MaterialEvidenceOwner {
        MaterialEvidenceOwner {
            project_id: self.registration.project_id.clone(),
            conversation_id: self.conversation_registration.conversation_id.clone(),
        }
    }

    pub fn material_evidence_plan(&self, id: &str, version: &str) -> Result<MaterialReadPlan, E> {
        let reference = MaterialRef {
            material_id: id.into(),
            version: version.into(),
        };
        prismlab_application::validate_material_refs(std::slice::from_ref(&reference))
            .map_err(app_error)?;
        let bytes = self.material_evidence_bytes(id, version)?;
        Ok(MaterialReadPlan {
            identity: MaterialReadIdentity {
                owner: self.evidence_owner(),
                store_id: self.conversation.store_id().into(),
                material: reference,
            },
            bytes,
        })
    }

    /// User history remains readable while paused. Only the exact owner/store
    /// is rechecked; this does not create an Agent preparation/adoption fact.
    pub fn confirm_material_read(&self, identity: &MaterialReadIdentity) -> Result<(), E> {
        if identity.owner != self.evidence_owner()
            || identity.store_id != self.conversation.store_id()
        {
            return Err(E::Forbidden);
        }
        Ok(())
    }

    fn evidence_caller(&self, session: &str, material: MaterialRef) -> Result<EvidenceCaller, E> {
        self.ensure_handoff_idle()?;
        let state = self.state()?;
        if self.shutdown_requested || state.control != LabControl::Active {
            return Err(E::InvalidTransition);
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Err(E::AuthorizationRequired);
        }
        let c = self.channels.get(session).ok_or(E::Forbidden)?;
        let turn = c.turn.as_ref().ok_or(E::InvalidTransition)?;
        if c.closed
            || c.failed
            || c.closing
            || c.stopping()
            || c.interruption_requested()
            || c.context.summary_only
            || state.scoped_controls.values().flatten().any(|b| {
                b.session_id == session
                    && b.attempt_id == c.context.attempt_id
                    && b.turn_id == c.turn
            })
        {
            return Err(E::InvalidTransition);
        }
        let saved = self.conversation.turn(turn)?;
        if saved.attempt_id != c.context.attempt_id
            || saved.session_id != session
            || saved.instance_id != c.context.instance.instance_id
            || saved.role != c.role
            || saved.task_id != c.worker.as_ref().map(|w| w.task_id.clone())
            || saved.run_id != c.worker.as_ref().map(|w| w.run_id.clone())
            || saved.revision != c.worker.as_ref().map(|w| w.revision)
            || saved.summary_only
            || !matches!(
                saved.state,
                TurnState::Writing | TurnState::Accepted | TurnState::Running
            )
        {
            return Err(E::InvalidTransition);
        }
        if c.role == MessageAuthor::Coordinator
            && state.coordinator.as_ref().is_none_or(|coordinator| {
                coordinator.instance_id != c.context.instance.instance_id
                    || coordinator.session_id.as_deref() != Some(session)
            })
        {
            return Err(E::InvalidTransition);
        }
        if let Some(worker) = &c.worker {
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            if task.control() != TaskControl::Active
                || worker.instance_id != c.context.instance.instance_id
                || task.current_revision().number.get() != worker.revision
                || task
                    .runs()
                    .iter()
                    .find(|r| r.id.as_str() == worker.run_id)
                    .is_none_or(|r| {
                        !r.is_live()
                            || r.review_closed
                            || r.instance_id.as_str() != worker.instance_id
                            || r.revision_for_progress().get() != worker.revision
                    })
            {
                return Err(E::InvalidTransition);
            }
        }
        Ok(EvidenceCaller {
            identity: MaterialReadIdentity {
                owner: self.evidence_owner(),
                store_id: self.conversation.store_id().into(),
                material,
            },
            session_id: session.into(),
            attempt_id: c.context.attempt_id.clone(),
            turn_id: turn.clone(),
            instance_id: c.context.instance.instance_id.clone(),
            role: c.role,
            worker: c.worker.clone(),
        })
    }

    pub fn prepare_bridge(&mut self, token: &str, request: Value) -> Result<BridgePreparation, E> {
        let name = request["params"]["name"].as_str().unwrap_or_default();
        if request["method"] == "tools/call" && matches!(name, "lab_mcp_tools" | "lab_mcp_call") {
            return self.begin_mcp_tool(token, &request);
        }
        if request["method"] == "tools/call" && name.starts_with("lab_browser_") {
            return self.begin_browser_tool(token, &request, name);
        }
        if request["method"] != "tools/call"
            || !matches!(name, "lab_material_excerpt" | "lab_material_pdf_excerpt")
        {
            return self
                .bridge(token, request)
                .map(BridgePreparation::Immediate);
        }
        let session = self.bridge_session(token)?;
        let rpc_id = request.get("id").cloned().ok_or(E::InvalidInput)?;
        if request["jsonrpc"] != "2.0" || !(rpc_id.is_string() || rpc_id.is_i64()) {
            return Err(E::InvalidInput);
        }
        let args = request["params"]
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        match self.begin_material_tool(&session, rpc_id.clone(), name, args) {
            Ok(value) => Ok(value),
            Err(error) => Ok(BridgePreparation::Immediate(Some(evidence_rpc(
                &rpc_id,
                Err(control_error(error)),
            )))),
        }
    }

    fn begin_browser_tool(
        &mut self,
        token: &str,
        request: &Value,
        name: &str,
    ) -> Result<BridgePreparation, E> {
        self.ensure_handoff_idle()?;
        let session = self.bridge_session(token)?;
        let rpc_id = request.get("id").cloned().ok_or(E::InvalidInput)?;
        if request["jsonrpc"] != "2.0" || !(rpc_id.is_string() || rpc_id.is_i64()) {
            return Err(E::InvalidInput);
        }
        let refuse = |msg: String| {
            Ok(BridgePreparation::Immediate(Some(
                format_browser_tool_response(rpc_id.clone(), Err(msg)),
            )))
        };
        if !crate::tools::is_browser_tool(name) {
            return refuse(format!("Unknown browser tool '{name}'."));
        }
        if self.shutdown_requested || self.state()?.control != LabControl::Active {
            return refuse(E::InvalidTransition.to_string());
        }
        let channel = self.channels.get(&session).ok_or(E::Forbidden)?;
        if channel.context.summary_only {
            return refuse(E::Forbidden.to_string());
        }
        let Some(turn_id) = channel.turn.clone() else {
            return refuse(E::InvalidTransition.to_string());
        };
        let attempt_id = channel.context.attempt_id.clone();
        let actor_label = if channel.context.instance.label.trim().is_empty() {
            channel.context.instance.instance_id.clone()
        } else {
            channel.context.instance.label.clone()
        };
        let worker = channel.worker.clone();
        if let Some(worker) = worker {
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            if task.control() != TaskControl::Active {
                return refuse(E::InvalidTransition.to_string());
            }
        }
        self.conversation.record_lab_bridge_call(
            &attempt_id,
            &turn_id,
            name,
            crate::activity_store::now_ms(),
        )?;
        let arguments = request["params"]
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        Ok(BridgePreparation::Browser(Box::new(
            BrowserToolPreparation {
                rpc_id,
                project_id: self.registration.project_id.clone(),
                conversation_id: self.conversation_registration.conversation_id.clone(),
                workspace: self.lease.workspace().to_path_buf(),
                private_state: self.registration.private_state.clone(),
                actor_label,
                tool_name: name.to_owned(),
                arguments,
            },
        )))
    }

    fn begin_material_tool(
        &mut self,
        session: &str,
        rpc_id: Value,
        name: &str,
        args: Value,
    ) -> Result<BridgePreparation, E> {
        enum Arguments {
            Text(MaterialExcerptCall),
            Pdf(MaterialPdfExcerptCall),
        }
        let (arguments, material) = if name == "lab_material_excerpt" {
            let value: MaterialExcerptCall =
                serde_json::from_value(args.clone()).map_err(|_| E::InvalidInput)?;
            value.validate()?;
            let material = MaterialRef {
                material_id: value.material_id.clone(),
                version: value.version.clone(),
            };
            (Arguments::Text(value), material)
        } else {
            let value: MaterialPdfExcerptCall =
                serde_json::from_value(args.clone()).map_err(|_| E::InvalidInput)?;
            value.validate()?;
            let material = MaterialRef {
                material_id: value.material_id.clone(),
                version: value.version.clone(),
            };
            (Arguments::Pdf(value), material)
        };
        let caller = self.evidence_caller(session, material.clone())?;
        let id = crate::tools::call_key(&caller.turn_id, &rpc_id)?;
        let request = json!([session, caller.turn_id, name, args]);
        // Control is checked before cached data is released, even after a
        // successful previous call whose source has subsequently disappeared.
        if let Some(result) = self.conversation.begin_tool(&id, &request)? {
            return Ok(BridgePreparation::Immediate(Some(evidence_rpc(
                &rpc_id,
                Ok(result),
            ))));
        }
        let plan = self.material_evidence_plan(&material.material_id, &material.version)?;
        self.conversation.record_lab_bridge_call(
            &caller.attempt_id,
            &caller.turn_id,
            name,
            crate::activity_store::now_ms(),
        )?;
        let call = MaterialToolCall {
            caller,
            rpc_id,
            call_id: id,
            request,
        };
        Ok(match arguments {
            Arguments::Text(arguments) => {
                BridgePreparation::Material(Box::new(MaterialToolPreparation {
                    call,
                    arguments,
                    plan,
                }))
            }
            Arguments::Pdf(arguments) => {
                BridgePreparation::Pdf(Box::new(MaterialPdfToolPreparation {
                    call,
                    arguments,
                    plan,
                }))
            }
        })
    }

    pub fn finish_material_tool(&mut self, prepared: PreparedMaterialTool) -> Result<Value, E> {
        let original = &prepared.call.caller;
        match self.evidence_caller(&original.session_id, original.identity.material.clone()) {
            Ok(current) if &current == original => {}
            Ok(_) => {
                return Ok(evidence_rpc(
                    &prepared.call.rpc_id,
                    Err(control_error(E::InvalidTransition)),
                ));
            }
            Err(error) => {
                return Ok(evidence_rpc(
                    &prepared.call.rpc_id,
                    Err(control_error(error)),
                ));
            }
        }
        if let Err(error) = &prepared.result {
            return Ok(evidence_rpc(
                &prepared.call.rpc_id,
                Err(json!({"code":error,"status":"preparation_failed"})),
            ));
        }
        let result = self.commit_material_tool(&prepared).map_err(control_error);
        Ok(evidence_rpc(&prepared.call.rpc_id, result))
    }

    fn commit_material_tool(&mut self, prepared: &PreparedMaterialTool) -> Result<Value, E> {
        let original = &prepared.call.caller;
        let excerpt = prepared.result.as_ref().map_err(|_| E::InvalidInput)?;
        if excerpt.reference().owner != original.identity.owner
            || excerpt.reference().material != original.identity.material
        {
            return Err(E::Forbidden);
        }
        let payload = json!({"status":"result_prepared","transport":"unknown","evidence_id":prepared.call.call_id,"excerpt":excerpt});
        if serde_json::to_vec(&evidence_rpc(&prepared.call.rpc_id, Ok(payload.clone())))
            .map_err(|_| E::InvalidInput)?
            .len()
            > MAX_EXCERPT_WIRE_BYTES
        {
            return Err(E::InvalidInput);
        }
        let fact = MaterialEvidenceFact {
            evidence_id: prepared.call.call_id.clone(),
            owner: original.identity.owner.clone(),
            session_id: original.session_id.clone(),
            attempt_id: original.attempt_id.clone(),
            turn_id: original.turn_id.clone(),
            instance_id: original.instance_id.clone(),
            role: original.role,
            task_id: original.worker.as_ref().map(|w| w.task_id.clone()),
            run_id: original.worker.as_ref().map(|w| w.run_id.clone()),
            revision: original.worker.as_ref().map(|w| w.revision),
            reference: excerpt.reference().clone(),
            request_digest: crate::material_integrity::digest(
                &serde_json::to_vec(&prepared.call.request).map_err(|_| E::InvalidInput)?,
            ),
            result_digest: crate::material_integrity::digest(
                &serde_json::to_vec(excerpt).map_err(|_| E::InvalidInput)?,
            ),
            prepared_at_ms: crate::materials::now_ms()?.to_string(),
            status: EvidencePreparationStatus::ResultPrepared,
            transport: EvidenceTransportStatus::Unknown,
        };
        self.conversation.finish_evidence_tool(
            &prepared.call.call_id,
            &prepared.call.request,
            &fact,
            &payload,
        )
    }
}
