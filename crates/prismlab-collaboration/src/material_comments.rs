//! Version-anchored discussions share the existing conversation journal and
//! native-message queue. A comment never revises or starts a Task.
use prismlab_application::{
    MaterialAuthor, MaterialEvidenceRef, MaterialOrigin, MaterialRef, SharedMaterialSource,
};
use serde::{Deserialize, Serialize};

use crate::{CollaborationError as E, MessageDelivery, MessageDeliveryView, valid_id};

mod controller;
mod store;
mod tools;

pub use controller::MaterialCommentPreparation;
pub use store::saved_material_comment_notice;
pub(crate) use tools::{material_comment_permission_summary, material_comment_tool_descriptions};

pub const MATERIAL_COMMENT_TEXT_BYTES: usize = 16_000;
pub const MATERIAL_COMMENT_THREAD_BYTES: usize = 256 * 1024;
pub const MATERIAL_COMMENT_RESOLUTION_BYTES: usize = 32 * 1024;
const THREAD_KIND: &str = "material_comment_thread";
const COMMAND_KIND: &str = "material_comment_command";
const ROUTE_KIND: &str = "material_comment_route";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[allow(clippy::large_enum_variant)]
pub enum MaterialCommentAnchor {
    Excerpt { reference: MaterialEvidenceRef },
    MaterialVersion { material: MaterialRef },
}

impl MaterialCommentAnchor {
    pub fn material(&self) -> &MaterialRef {
        match self {
            Self::Excerpt { reference } => &reference.material,
            Self::MaterialVersion { material } => material,
        }
    }
    pub(crate) fn validate(&self) -> Result<(), E> {
        prismlab_application::validate_material_refs(std::slice::from_ref(self.material()))
            .map_err(crate::app_error)?;
        if let Self::Excerpt { reference } = self {
            valid_id(&reference.owner.project_id)?;
            valid_id(&reference.owner.conversation_id)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialCommentCreate {
    pub anchor: MaterialCommentAnchor,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialCommentReply {
    pub thread_id: String,
    pub expected_version: String,
    pub text: String,
    pub suggest_resolve: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialCommentStatus {
    Open,
    Resolved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialCommentSetStatus {
    pub thread_id: String,
    pub expected_version: String,
    pub status: MaterialCommentStatus,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialCommentActor {
    pub role: String,
    pub instance_id: Option<String>,
    pub source_turn_id: Option<String>,
    pub origin: Option<MaterialOrigin>,
    pub at_ms: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialCommentSource {
    pub project_id: String,
    pub conversation_id: String,
    pub material: MaterialRef,
    pub title: String,
    pub author: MaterialAuthor,
    pub origin: Option<MaterialOrigin>,
    pub shared_source: Option<SharedMaterialSource>,
    pub producer_instance_id: Option<String>,
    pub producer_coordinator_id: Option<String>,
    pub content_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialCommentRoute {
    pub message_id: String,
    pub recipient: Option<String>,
    pub target_run: Option<String>,
    pub destination: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialCommentEvent {
    pub event_id: String,
    pub action: String,
    pub text: String,
    pub actor: MaterialCommentActor,
    pub routes: Vec<MaterialCommentRoute>,
}

/// The original queued message body. Consumers must match its source, event,
/// actor and route against the saved thread before projecting a readable row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialCommentNotice {
    pub kind: String,
    pub schema: u32,
    pub thread_id: String,
    pub thread_version: String,
    pub event_id: String,
    pub action: String,
    pub text: String,
    pub anchor: MaterialCommentAnchor,
    pub excerpt: Option<String>,
    pub location_label: String,
    pub source: MaterialCommentSource,
    pub actor: MaterialCommentActor,
    pub route: MaterialCommentRoute,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialCommentThread {
    pub thread_id: String,
    pub version: String,
    pub status: MaterialCommentStatus,
    pub anchor: MaterialCommentAnchor,
    pub excerpt: Option<String>,
    pub location_label: String,
    pub source: MaterialCommentSource,
    pub events: Vec<MaterialCommentEvent>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MaterialCommentDelivery {
    #[serde(flatten)]
    pub route: MaterialCommentRoute,
    pub delivery: MessageDelivery,
    pub turn_id: Option<String>,
    pub delivery_view: MessageDeliveryView,
}

#[derive(Debug, Clone, Serialize)]
pub struct MaterialCommentThreadView {
    pub thread: MaterialCommentThread,
    pub latest_material_version: String,
    pub can_reply: bool,
    pub can_resolve: bool,
    pub deliveries: Vec<MaterialCommentDelivery>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MaterialCommentPage {
    pub material: MaterialRef,
    pub latest_material_version: String,
    pub items: Vec<MaterialCommentThreadView>,
    pub total: usize,
    pub open: usize,
    pub next_after: Option<String>,
    pub max_text_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MaterialCommentPending {
    pub items: Vec<MaterialCommentThreadView>,
    pub total: u64,
    pub next_after: Option<String>,
    pub max_text_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CommentCommand {
    canonical: String,
    thread_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRoute {
    thread_id: String,
    event_id: String,
    route: MaterialCommentRoute,
}

fn text(value: &str, max: usize) -> Result<(), E> {
    if value.trim().is_empty() || value.len() > max || value.contains('\0') {
        Err(E::InvalidInput)
    } else {
        Ok(())
    }
}

fn version(value: &str) -> Result<u64, E> {
    let parsed = prismlab_application::customization_version(value).map_err(crate::app_error)?;
    if parsed.to_string() == value {
        Ok(parsed)
    } else {
        Err(E::InvalidInput)
    }
}

impl MaterialCommentCreate {
    pub(crate) fn validate(&self) -> Result<(), E> {
        self.anchor.validate()?;
        text(&self.text, MATERIAL_COMMENT_TEXT_BYTES)
    }
}
impl MaterialCommentReply {
    pub(crate) fn validate(&self) -> Result<(), E> {
        valid_id(&self.thread_id)?;
        version(&self.expected_version)?;
        text(&self.text, MATERIAL_COMMENT_TEXT_BYTES)
    }
}
impl MaterialCommentSetStatus {
    pub(crate) fn validate(&self) -> Result<(), E> {
        valid_id(&self.thread_id)?;
        version(&self.expected_version)?;
        text(&self.note, 4096)
    }
}
