//! Close-dialog protocol and generation gate. Decisions are scoped to one native
//! request and document; shutdown remains the lifecycle supervisor's responsibility.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ownership {
    Owned,
    Attached,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenerationStamp {
    pub connection_generation: u64,
    pub document_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloseContext {
    pub generation: GenerationStamp,
    pub service_id: String,
    pub ownership: Ownership,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseRequest {
    pub request_id: String,
    pub ownership: Ownership,
    pub active_agents: u32,
    pub tray_available: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseAction {
    Tray,
    Quit,
    Cancel,
}

impl CloseAction {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "tray" => Some(Self::Tray),
            "quit" => Some(Self::Quit),
            "cancel" => Some(Self::Cancel),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseDecision {
    pub action: CloseAction,
    pub remember: bool,
}

impl CloseDecision {
    pub fn remembered_behavior(self) -> Option<crate::close_behavior::CloseBehavior> {
        use crate::close_behavior::CloseBehavior;
        match (self.remember, self.action) {
            (true, CloseAction::Tray) => Some(CloseBehavior::Tray),
            (true, CloseAction::Quit) => Some(CloseBehavior::Quit),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosePhase {
    AwaitingReply,
    Presented,
    Fallback,
    Decided,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeReply {
    Acknowledged,
    Decided(CloseDecision),
}

#[derive(Debug)]
pub struct CloseAttempt {
    pub generation: GenerationStamp,
    pub request: CloseRequest,
    pub phase: ClosePhase,
}

impl CloseAttempt {
    pub fn matches(&self, generation: GenerationStamp, request_id: &str) -> bool {
        self.generation == generation && self.request.request_id == request_id
    }

    pub fn observe(&mut self, reply: BridgeReply) -> Option<CloseDecision> {
        if matches!(self.phase, ClosePhase::Fallback | ClosePhase::Decided) {
            return None;
        }
        match reply {
            BridgeReply::Acknowledged => {
                self.phase = ClosePhase::Presented;
                None
            }
            BridgeReply::Decided(decision) => {
                self.phase = ClosePhase::Decided;
                Some(CloseDecision {
                    action: decision.action,
                    remember: decision.remember && decision.action != CloseAction::Cancel,
                })
            }
        }
    }

    pub fn ack_timeout(&mut self) -> bool {
        if self.phase != ClosePhase::AwaitingReply {
            return false;
        }
        self.phase = ClosePhase::Fallback;
        true
    }
}
