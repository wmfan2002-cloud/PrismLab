//! JSON adapters for the curated research catalog and explicit ORX records.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Query, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use prismlab_domain::{
    CuratedSkillEntry, ExperimentArtifact, ExperimentMetricStream, ExperimentProgress,
    ExperimentStatus, MetricPoint, MetricSeries, ResearchSkillCategory,
    curated_research_skill_catalog, filter_curated_skills, validate_catalog_compliance,
};
use serde::{Deserialize, Serialize};

use crate::{error::ApiError, projects::Projects};

pub(crate) const MAX_ORX_PARSE_LINES: usize = 4_096;
const MAX_ORX_REQUEST_BYTES: usize = 4 * 1024 * 1024;

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::<Arc<Projects>>::new()
        .route("/api/v1/research/curated-skills", get(curated_skills))
        .route("/api/v1/research/orx/parse", post(parse_orx))
        .layer(DefaultBodyLimit::max(MAX_ORX_REQUEST_BYTES))
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct CuratedSkillsQuery {
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    q: Option<String>,
}

#[derive(Debug, Serialize)]
struct CuratedSkillsResponse {
    audit_policy: &'static str,
    count: usize,
    items: Vec<CuratedSkillDto>,
}

#[derive(Debug, Serialize)]
struct CuratedSkillDto {
    id: String,
    name: String,
    category: &'static str,
    spdx_license: String,
    source_repo: String,
    source_path: String,
    summary: String,
    tags: Vec<String>,
    excluded_subpaths: Vec<String>,
    verified_audit_date: String,
}

async fn curated_skills(
    State(_projects): State<Arc<Projects>>,
    query: Result<Query<CuratedSkillsQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<CuratedSkillsResponse>, ApiError> {
    let Query(query) = query.map_err(|_| ApiError::invalid())?;
    curated_skills_response(query.category.as_deref(), query.q.as_deref()).map(Json)
}

fn curated_skills_response(
    category: Option<&str>,
    query: Option<&str>,
) -> Result<CuratedSkillsResponse, ApiError> {
    let category = category.map(parse_category).transpose()?;
    let catalog = curated_research_skill_catalog();
    validate_catalog_compliance(&catalog).map_err(|_| ApiError {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        code: "research_catalog_policy_failed",
        message: "科研 Skill 目录未通过 SPDX 许可核验。",
    })?;
    let items: Vec<_> = filter_curated_skills(&catalog, category, query.unwrap_or_default())
        .into_iter()
        .map(CuratedSkillDto::from)
        .collect();
    Ok(CuratedSkillsResponse {
        audit_policy: "spdx_permissive_only",
        count: items.len(),
        items,
    })
}

fn parse_category(value: &str) -> Result<ResearchSkillCategory, ApiError> {
    match value {
        "literature" => Ok(ResearchSkillCategory::Literature),
        "experiment_design" => Ok(ResearchSkillCategory::ExperimentDesign),
        "data_and_figures" => Ok(ResearchSkillCategory::DataAndFigures),
        "paper_writing" => Ok(ResearchSkillCategory::PaperWriting),
        "peer_review" => Ok(ResearchSkillCategory::PeerReview),
        "reproducibility" => Ok(ResearchSkillCategory::Reproducibility),
        _ => Err(ApiError::invalid()),
    }
}

impl From<&CuratedSkillEntry> for CuratedSkillDto {
    fn from(entry: &CuratedSkillEntry) -> Self {
        Self {
            id: entry.id.clone(),
            name: entry.name.clone(),
            category: category_name(entry.category),
            spdx_license: entry.spdx_license.clone(),
            source_repo: entry.source_repo.clone(),
            source_path: entry.source_path.clone(),
            summary: entry.summary.clone(),
            tags: entry.tags.clone(),
            excluded_subpaths: entry.excluded_subpaths.clone(),
            verified_audit_date: entry.verified_audit_date.clone(),
        }
    }
}

fn category_name(category: ResearchSkillCategory) -> &'static str {
    match category {
        ResearchSkillCategory::Literature => "literature",
        ResearchSkillCategory::ExperimentDesign => "experiment_design",
        ResearchSkillCategory::DataAndFigures => "data_and_figures",
        ResearchSkillCategory::PaperWriting => "paper_writing",
        ResearchSkillCategory::PeerReview => "peer_review",
        ResearchSkillCategory::Reproducibility => "reproducibility",
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OrxParseRequest {
    lines: Vec<String>,
    #[serde(default)]
    observed_at_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
struct OrxParseResponse {
    events_parsed: usize,
    series: BTreeMap<String, MetricSeriesDto>,
    progress: Option<ExperimentProgressDto>,
    artifacts: Vec<ExperimentArtifactDto>,
    latest_status: Option<ExperimentStatusDto>,
}

#[derive(Debug, Serialize)]
struct MetricSeriesDto {
    name: String,
    points: Vec<MetricPointDto>,
    min: f64,
    max: f64,
    latest: f64,
    dropped_points: u64,
}

#[derive(Debug, Serialize)]
struct MetricPointDto {
    step: Option<u64>,
    value: f64,
    observed_at_ms: u64,
}

#[derive(Debug, Serialize)]
struct ExperimentProgressDto {
    done: f64,
    total: f64,
    unit: Option<String>,
    reported_eta_sec: Option<u64>,
    estimated_eta_sec: Option<u64>,
    observed_at_ms: u64,
}

#[derive(Debug, Serialize)]
struct ExperimentArtifactDto {
    path: String,
    kind: Option<String>,
    label: Option<String>,
    observed_at_ms: u64,
}

#[derive(Debug, Serialize)]
struct ExperimentStatusDto {
    phase: String,
    note: Option<String>,
    observed_at_ms: u64,
}

async fn parse_orx(
    State(_projects): State<Arc<Projects>>,
    body: Result<Json<OrxParseRequest>, JsonRejection>,
) -> Result<Json<OrxParseResponse>, ApiError> {
    let Json(request) = body.map_err(|_| ApiError::invalid())?;
    parse_orx_request(request).map(Json)
}

fn parse_orx_request(request: OrxParseRequest) -> Result<OrxParseResponse, ApiError> {
    if request.lines.len() > MAX_ORX_PARSE_LINES {
        return Err(ApiError::invalid());
    }

    let observed_at_ms = request.observed_at_ms.unwrap_or_else(now_ms);
    let mut stream = ExperimentMetricStream::default();
    let mut events_parsed = 0;
    for line in &request.lines {
        if stream.ingest_line(line, observed_at_ms).is_some() {
            events_parsed += 1;
        }
    }

    Ok(orx_response(stream, events_parsed))
}

fn orx_response(stream: ExperimentMetricStream, events_parsed: usize) -> OrxParseResponse {
    OrxParseResponse {
        events_parsed,
        series: stream
            .series
            .into_iter()
            .map(|(name, series)| (name, MetricSeriesDto::from(series)))
            .collect(),
        progress: stream.progress.map(ExperimentProgressDto::from),
        artifacts: stream
            .artifacts
            .into_iter()
            .map(ExperimentArtifactDto::from)
            .collect(),
        latest_status: stream.latest_status.map(ExperimentStatusDto::from),
    }
}

impl From<MetricSeries> for MetricSeriesDto {
    fn from(series: MetricSeries) -> Self {
        Self {
            name: series.name,
            points: series
                .points
                .into_iter()
                .map(MetricPointDto::from)
                .collect(),
            min: series.min,
            max: series.max,
            latest: series.latest,
            dropped_points: series.dropped_points,
        }
    }
}

impl From<MetricPoint> for MetricPointDto {
    fn from(point: MetricPoint) -> Self {
        Self {
            step: point.step,
            value: point.value,
            observed_at_ms: point.observed_at_ms,
        }
    }
}

impl From<ExperimentProgress> for ExperimentProgressDto {
    fn from(progress: ExperimentProgress) -> Self {
        Self {
            done: progress.done,
            total: progress.total,
            unit: progress.unit,
            reported_eta_sec: progress.reported_eta_sec,
            estimated_eta_sec: progress.estimated_eta_sec,
            observed_at_ms: progress.observed_at_ms,
        }
    }
}

impl From<ExperimentArtifact> for ExperimentArtifactDto {
    fn from(artifact: ExperimentArtifact) -> Self {
        Self {
            path: artifact.path,
            kind: artifact.kind,
            label: artifact.label,
            observed_at_ms: artifact.observed_at_ms,
        }
    }
}

impl From<ExperimentStatus> for ExperimentStatusDto {
    fn from(status: ExperimentStatus) -> Self {
        Self {
            phase: status.phase,
            note: status.note,
            observed_at_ms: status.observed_at_ms,
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use prismlab_domain::{
        SpdxLicenseStatus, curated_research_skill_catalog, validate_skill_license,
    };

    #[test]
    fn curated_skill_response_has_clean_json_and_only_compliant_spdx_entries() {
        let catalog = curated_research_skill_catalog();
        assert!(validate_catalog_compliance(&catalog).is_ok());

        let response = curated_skills_response(None, None).unwrap();
        assert_eq!(response.count, 9);
        assert!(response.items.iter().all(|item| {
            validate_skill_license(&item.spdx_license) == SpdxLicenseStatus::Allowed
        }));

        let json = serde_json::to_value(response).unwrap();
        assert_eq!(json["audit_policy"], "spdx_permissive_only");
        assert_eq!(json["count"], 9);
        assert_eq!(json["items"][0]["spdx_license"], "MIT");
        assert_eq!(json["items"][0]["verified_audit_date"], "2026-11-28");
    }

    #[test]
    fn curated_skill_query_filters_by_category_and_text() {
        let response = curated_skills_response(Some("peer_review"), Some("METHODOLOGY")).unwrap();
        assert_eq!(response.count, 1);
        assert_eq!(response.items[0].id, "prismlab-dual-review-pack");
        assert_eq!(response.items[0].category, "peer_review");
        assert_eq!(
            curated_skills_response(Some("unknown"), None)
                .unwrap_err()
                .status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn orx_response_serializes_all_facts_and_keeps_unavailable_eta_null() {
        let response = parse_orx_request(OrxParseRequest {
            lines: vec![
                "::orx:: metric loss=1.5 step=2".into(),
                "::orx:: progress done=2 total=10 eta_sec=90".into(),
                "::orx:: artifact path=figures/loss.png kind=figure".into(),
                "::orx:: status phase=training note=started".into(),
            ],
            observed_at_ms: Some(1_000),
        })
        .unwrap();
        let json = serde_json::to_value(response).unwrap();

        assert_eq!(json["events_parsed"], 4);
        assert_eq!(json["series"]["loss"]["latest"], 1.5);
        assert_eq!(json["progress"]["reported_eta_sec"], 90);
        assert_eq!(
            json["progress"]["estimated_eta_sec"],
            serde_json::Value::Null
        );
        assert_eq!(json["artifacts"][0]["path"], "figures/loss.png");
        assert_eq!(json["latest_status"]["phase"], "training");
    }

    #[test]
    fn parse_request_rejects_more_than_the_line_limit_with_bad_request() {
        let error = parse_orx_request(OrxParseRequest {
            lines: vec!["::orx:: status phase=testing".into(); MAX_ORX_PARSE_LINES + 1],
            observed_at_ms: None,
        })
        .unwrap_err();
        assert_eq!(error.status, StatusCode::BAD_REQUEST);
    }
}
