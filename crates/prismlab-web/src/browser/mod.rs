//! Built-in shared Chromium/Edge browser backend for PrismLab.
//!
//! Provides pure safe-Rust, zero-new-crate CDP control, accessibility tree
//! pruning with generation-scoped refs, URL/SSRF hygiene, latest-value
//! screencast streaming, and unified human + agent (`lab_browser_*`) sessions.

pub(crate) mod action_ledger;
pub(crate) mod ax;
pub(crate) mod cdp;
pub(crate) mod discovery;
pub(crate) mod hub;
mod network;
pub(crate) mod policy;
pub(crate) mod process;
pub(crate) mod routes;
pub(crate) mod ws;

#[allow(unused_imports)]
pub(crate) use discovery::{BrowserExecutable, detect_browsers};
#[allow(unused_imports)]
pub(crate) use hub::{BrowserError, BrowserHub, ControlMode};
#[allow(unused_imports)]
pub(crate) use routes::{BrowserContext, routes};
