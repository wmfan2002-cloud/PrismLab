//! In-process application commands with a project-bound SQLite store.
//!
//! `Policy` is a mandatory trusted integration: credentials are opaque to this
//! library, and no default policy grants execution. This is not a network API.
//! Successful task operations are replayed through the domain's validated API;
//! snapshots never deserialize private `Task` fields. Delivery is deliberately
//! separate from command commit, pipe writes, and native acknowledgement.

mod application;
mod customization;
mod execution_policy;
mod feedback;
mod fine_rules;
mod handoff;
mod material_evidence;
mod material_pages;
mod materials;
mod outbox;
mod queries;
mod records;
mod session;
mod sqlite;
mod tool_resources;

pub use application::*;
pub use customization::*;
pub use execution_policy::*;
pub use feedback::*;
pub use fine_rules::*;
pub use handoff::*;
pub use material_evidence::*;
pub use material_pages::*;
pub use materials::*;
pub use outbox::*;
pub use queries::*;
pub use records::*;
pub use session::*;
pub use sqlite::read_only::{
    ProjectExecutionActivity, SessionExecutionActivity, read_project_activity,
    read_project_outbound,
};
pub use sqlite::{ApplicationError, Database, TaskView};
pub use tool_resources::*;
