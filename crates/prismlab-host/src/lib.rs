//! Owned local host: explicit launch authority, private native profiles, durable
//! session provenance and bounded native event consumption. Opening a host never
//! spawns an Agent. Profile copying requires explicit configuration/credential
//! consent; conversation channels keep native turns separate from task runs.
//!
//! Policies are supplied by a trusted caller; no production allow-all policy is
//! provided. Native input acknowledgement, start, adoption, submission and exit
//! remain separate facts. This crate does not expose a network interface.

pub mod agent_config;
pub mod builtin_resources;
mod catalog_launch;
mod channel;
mod channel_header_capture;
mod channel_questions;
mod channel_skills;
mod channel_types;
mod fine_rules;
mod host;
mod login_status;
pub mod mcp_client;
mod native_profile;
mod plan;
pub mod proxy_tunnel;
mod skill_bundle;
mod version_cache;
mod workspace;

pub use catalog_launch::*;
pub use channel::*;
pub use channel_header_capture::*;
pub use channel_skills::*;
pub use channel_types::*;
pub use fine_rules::*;
pub use host::*;
pub use login_status::*;
pub use native_profile::*;
pub use plan::*;
pub use prismlab_runtime::process::{
    StartupClosureError, StartupClosureId, StartupClosureInventory, StartupClosureReport,
    reconcile_pending_startup_closures, reconcile_startup_closure, startup_closure_inventory,
};
pub use workspace::*;
