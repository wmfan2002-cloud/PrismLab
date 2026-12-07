//! Domain contracts for PrismLab's managed collaboration.
//!
//! These types validate local invariants. Authentication, durable transactions,
//! budget enforcement, native observations and delivery belong to outer layers.

pub mod curated_research_skills;
pub mod experiment_metrics;
mod identity;
pub mod mcp_router;
mod session;
pub mod skill_ssrf;
mod task;

pub use curated_research_skills::{
    CatalogPolicyViolation, CuratedSkillEntry, ResearchSkillCategory, SpdxLicenseStatus,
    VERIFIED_AUDIT_DATE, curated_research_skill_catalog, filter_curated_skills,
    validate_catalog_compliance, validate_skill_license,
};
pub use experiment_metrics::{
    DEFAULT_MAX_ARTIFACTS, DEFAULT_MAX_POINTS_PER_SERIES, DEFAULT_MAX_SERIES, ExperimentArtifact,
    ExperimentMetricStream, ExperimentProgress, ExperimentStatus, MAX_ORX_LINE_BYTES, MetricPoint,
    MetricSeries, OrxEvent, parse_orx_line,
};
pub use identity::*;
pub use mcp_router::{
    DEFAULT_MCP_ROUTER_THRESHOLD, McpRoutingDecision, McpRoutingMode, McpToolCatalogEntry,
    route_mcp_tools,
};
pub use session::*;
pub use skill_ssrf::{
    SkillInjectionAccounting, SkillUrlError, ValidatedSkillUrl, validate_public_skill_url,
    validate_resolved_ip, validate_resolved_ips,
};
pub use task::*;
