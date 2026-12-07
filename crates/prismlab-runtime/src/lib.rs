//! Native protocol codecs and owned subprocess transport for PrismLab.
//!
//! Encoding a command does not send it or authorize its execution. Native turn
//! completion is not a formal Lab submission, task acceptance, or process exit.
//! The process module provides explicit transport and lifecycle observations.
//! Durable delivery, runtime launch policy, credentials and authorization remain
//! application responsibilities. Codecs themselves perform no I/O.

mod binding;
pub mod claude;
pub mod codex;
mod framing;
pub mod process;
pub mod reasoning;

pub use binding::*;
pub use framing::*;
