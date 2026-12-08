//! Authenticated loopback Web and native-tool interfaces for local Projects.
//!
//! User decisions and native channel facts enter separate trusted boundaries.
//! Project dispatch and conversation require explicit configuration/model
//! authorization; task editing remains usable without starting an Agent.

mod agent_config;
mod agent_updates;
mod agents;
mod antigravity_login;
#[path = "api.rs"]
mod api_impl;
mod app_update;
mod api {
    pub(crate) fn routes(state: crate::server::AppState) -> axum::Router {
        super::api_impl::routes(state).merge(super::app_update::routes())
    }
}
mod attachments;
mod automations;
mod background_work;
mod bridge;
pub(crate) mod browser;
pub mod cli;
mod concurrency;
mod config;
mod config_restart;
mod context_audit;
mod conversations;
mod customization;
mod diagnostics;
mod diagrams;
mod directory_picker;
mod discovery;
mod drafts;
mod dto;
mod editor;
mod error;
mod events;
mod executable_picker;
mod execution_policy;
mod experiment_ledger;
mod feed;
mod feed_stream;
mod git_write;
mod html_sandbox;
mod independent_review;
mod launch_observation;
mod library;
mod local_backup;
mod login_status;
mod login_terminal;
mod material_comments;
mod materials;
mod message_references;
mod models;
mod native;
mod native_quota;
pub mod pdf_evidence;
mod process_resources;
mod project_knowledge;
mod project_relocation;
mod projects;
mod publications;
mod readiness;
mod research_api;
mod run_changes;
mod scheduled_checks;
mod search;
mod security;
mod server;
mod service;
mod storage_locations;
mod task_workflow;
mod team;
mod team_overview;
mod team_presets;
mod time_travel;
mod usage_pricing;
mod workspace_files;
mod workspace_index;

pub use bridge::{BridgeError, run_bridge, run_bridge_cli};
pub use config::{Config, parse_arguments};
pub use error::StartupError;
pub use local_backup::{
    LOCAL_BACKUP_ARGUMENT, run_local_backup_cli, run_local_backup_cli_with_args,
};
pub use server::LocalServer;

#[cfg(test)]
#[path = "tests/bridge_project.rs"]
mod bridge_project;
