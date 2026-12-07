//! Bounded, factual parsing for structured experiment output.
//!
//! The parser accepts only explicit `::orx::` records. ETA estimates are
//! derived from two observed progress records and are kept separate from an
//! ETA reported by the experiment itself.

use std::collections::{BTreeMap, BTreeSet};

pub const MAX_ORX_LINE_BYTES: usize = 4_096;
pub const DEFAULT_MAX_SERIES: usize = 64;
pub const DEFAULT_MAX_POINTS_PER_SERIES: usize = 512;
pub const DEFAULT_MAX_ARTIFACTS: usize = 128;

/// One explicitly declared experiment event.
#[derive(Debug, Clone, PartialEq)]
pub enum OrxEvent {
    Metric {
        step: Option<u64>,
        metrics: BTreeMap<String, f64>,
    },
    Progress {
        done: f64,
        total: f64,
        unit: Option<String>,
        eta_sec: Option<u64>,
    },
    Artifact {
        path: String,
        kind: Option<String>,
        label: Option<String>,
    },
    Status {
        phase: String,
        note: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricPoint {
    pub step: Option<u64>,
    pub value: f64,
    pub observed_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricSeries {
    pub name: String,
    pub points: Vec<MetricPoint>,
    pub min: f64,
    pub max: f64,
    pub latest: f64,
    pub dropped_points: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExperimentProgress {
    pub done: f64,
    pub total: f64,
    pub unit: Option<String>,
    pub reported_eta_sec: Option<u64>,
    pub estimated_eta_sec: Option<u64>,
    pub observed_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentArtifact {
    /// Normalized, workspace-relative path using `/` separators.
    pub path: String,
    pub kind: Option<String>,
    pub label: Option<String>,
    pub observed_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentStatus {
    pub phase: String,
    pub note: Option<String>,
    pub observed_at_ms: u64,
}

/// A bounded rolling view of explicit experiment events.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExperimentMetricStream {
    /// Sorted by metric name for deterministic serialization and display.
    pub series: BTreeMap<String, MetricSeries>,
    pub progress: Option<ExperimentProgress>,
    /// Artifacts retain first-seen ordering; repeated paths update in place.
    pub artifacts: Vec<ExperimentArtifact>,
    pub latest_status: Option<ExperimentStatus>,
    /// Number of new metric series ignored after the series limit was reached.
    pub dropped_series: u64,
    previous_progress: Option<ProgressObservation>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ProgressObservation {
    done: f64,
    observed_at_ms: u64,
}

/// Parse one line from the explicit whitespace-delimited `::orx::` protocol.
///
/// The line is limited to 4 KiB before trimming. Unknown event and field names,
/// duplicate fields, malformed quoting, and non-finite numbers are rejected.
pub fn parse_orx_line(line: &str) -> Option<OrxEvent> {
    if line.len() > MAX_ORX_LINE_BYTES {
        return None;
    }

    let text = line.trim();
    let body = text.strip_prefix("::orx::")?.trim_start();
    let event_end = body.find(char::is_whitespace).unwrap_or(body.len());
    let event_name = &body[..event_end];
    let fields = body[event_end..].trim_start();
    let assignments = tokenize_assignments(fields)?;

    match event_name {
        "metric" => parse_metric(assignments),
        "progress" => parse_progress(assignments),
        "artifact" => parse_artifact(assignments),
        "status" => parse_status(assignments),
        _ => None,
    }
}

impl ExperimentMetricStream {
    /// Parse, record and return one event when the line is valid.
    pub fn ingest_line(&mut self, line: &str, observed_at_ms: u64) -> Option<OrxEvent> {
        let event = parse_orx_line(line)?;
        match &event {
            OrxEvent::Metric { step, metrics } => {
                for (name, value) in metrics {
                    self.record_metric(name, *step, *value, observed_at_ms);
                }
            }
            OrxEvent::Progress {
                done,
                total,
                unit,
                eta_sec,
            } => self.record_progress(*done, *total, unit.clone(), *eta_sec, observed_at_ms),
            OrxEvent::Artifact { path, kind, label } => {
                self.record_artifact(path, kind.clone(), label.clone(), observed_at_ms)
            }
            OrxEvent::Status { phase, note } => {
                self.latest_status = Some(ExperimentStatus {
                    phase: phase.clone(),
                    note: note.clone(),
                    observed_at_ms,
                });
            }
        }
        Some(event)
    }

    /// Ingest every line in a chunk and return each valid event in input order.
    pub fn ingest_chunk(&mut self, chunk: &str, observed_at_ms: u64) -> Vec<OrxEvent> {
        chunk
            .lines()
            .filter_map(|line| self.ingest_line(line, observed_at_ms))
            .collect()
    }

    fn record_metric(&mut self, name: &str, step: Option<u64>, value: f64, observed_at_ms: u64) {
        if !self.series.contains_key(name) {
            if self.series.len() >= DEFAULT_MAX_SERIES {
                self.dropped_series = self.dropped_series.saturating_add(1);
                return;
            }
            self.series.insert(
                name.to_owned(),
                MetricSeries {
                    name: name.to_owned(),
                    points: Vec::new(),
                    min: value,
                    max: value,
                    latest: value,
                    dropped_points: 0,
                },
            );
        }

        let series = self.series.get_mut(name).expect("series inserted above");
        if series.points.len() >= DEFAULT_MAX_POINTS_PER_SERIES {
            series.points.remove(0);
            series.dropped_points = series.dropped_points.saturating_add(1);
        }
        series.points.push(MetricPoint {
            step,
            value,
            observed_at_ms,
        });
        series.min = series.min.min(value);
        series.max = series.max.max(value);
        series.latest = value;
    }

    fn record_progress(
        &mut self,
        done: f64,
        total: f64,
        unit: Option<String>,
        reported_eta_sec: Option<u64>,
        observed_at_ms: u64,
    ) {
        let estimated_eta_sec = if done >= total {
            Some(0)
        } else {
            self.previous_progress
                .and_then(|previous| estimate_eta(previous, done, total, observed_at_ms))
        };

        self.previous_progress = Some(ProgressObservation {
            done,
            observed_at_ms,
        });
        self.progress = Some(ExperimentProgress {
            done,
            total,
            unit,
            reported_eta_sec,
            estimated_eta_sec,
            observed_at_ms,
        });
    }

    fn record_artifact(
        &mut self,
        path: &str,
        kind: Option<String>,
        label: Option<String>,
        observed_at_ms: u64,
    ) {
        let artifact = ExperimentArtifact {
            path: path.to_owned(),
            kind,
            label,
            observed_at_ms,
        };
        if let Some(existing) = self
            .artifacts
            .iter_mut()
            .find(|existing| existing.path == artifact.path)
        {
            *existing = artifact;
            return;
        }

        if self.artifacts.len() >= DEFAULT_MAX_ARTIFACTS {
            self.artifacts.remove(0);
        }
        self.artifacts.push(artifact);
    }
}

fn estimate_eta(
    previous: ProgressObservation,
    done: f64,
    total: f64,
    observed_at_ms: u64,
) -> Option<u64> {
    if done <= previous.done || observed_at_ms <= previous.observed_at_ms || done >= total {
        return None;
    }

    let delta_done = done - previous.done;
    let delta_ms = observed_at_ms - previous.observed_at_ms;
    let seconds = ((total - done) / delta_done) * (delta_ms as f64 / 1_000.0);
    if !seconds.is_finite() || seconds < 0.0 || seconds > u64::MAX as f64 {
        return None;
    }
    let rounded_seconds = seconds.ceil();
    if rounded_seconds >= u64::MAX as f64 {
        return None;
    }
    Some(rounded_seconds as u64)
}

fn tokenize_assignments(input: &str) -> Option<Vec<(String, String)>> {
    let characters: Vec<char> = input.chars().collect();
    let mut index = 0;
    let mut assignments = Vec::new();

    while index < characters.len() {
        while characters
            .get(index)
            .is_some_and(|character| character.is_whitespace())
        {
            index += 1;
        }
        if index == characters.len() {
            break;
        }

        let key_start = index;
        while characters
            .get(index)
            .is_some_and(|character| *character != '=' && !character.is_whitespace())
        {
            index += 1;
        }
        if characters.get(index) != Some(&'=') {
            return None;
        }
        let key: String = characters[key_start..index].iter().collect();
        if !is_identifier(&key, 64) {
            return None;
        }
        index += 1;

        let mut value = String::new();
        if characters.get(index) == Some(&'"') {
            index += 1;
            let mut closed = false;
            while let Some(character) = characters.get(index).copied() {
                index += 1;
                match character {
                    '"' => {
                        closed = true;
                        break;
                    }
                    '\\' => {
                        let escaped = characters.get(index).copied()?;
                        index += 1;
                        match escaped {
                            '"' | '\\' => value.push(escaped),
                            _ => return None,
                        }
                    }
                    character if character.is_control() => return None,
                    character => value.push(character),
                }
            }
            if !closed
                || characters
                    .get(index)
                    .is_some_and(|character| !character.is_whitespace())
            {
                return None;
            }
        } else {
            while let Some(character) = characters.get(index).copied() {
                if character.is_whitespace() {
                    break;
                }
                if character == '"' || character.is_control() {
                    return None;
                }
                value.push(character);
                index += 1;
            }
        }

        assignments.push((key, value));
    }

    Some(assignments)
}

fn parse_metric(assignments: Vec<(String, String)>) -> Option<OrxEvent> {
    let mut step = None;
    let mut saw_step = false;
    let mut metrics = BTreeMap::new();
    for (key, value) in assignments {
        if key == "step" {
            if saw_step {
                return None;
            }
            saw_step = true;
            step = Some(value.parse().ok()?);
            continue;
        }
        if !is_identifier(&key, 64) || metrics.contains_key(&key) {
            return None;
        }
        let value = parse_finite_f64(&value)?;
        metrics.insert(key, value);
    }
    (!metrics.is_empty()).then_some(OrxEvent::Metric { step, metrics })
}

fn parse_progress(assignments: Vec<(String, String)>) -> Option<OrxEvent> {
    let mut done = None;
    let mut total = None;
    let mut unit = None;
    let mut eta_sec = None;
    let mut seen = BTreeSet::new();

    for (key, value) in assignments {
        if !seen.insert(key.clone()) {
            return None;
        }
        match key.as_str() {
            "done" => done = Some(parse_finite_f64(&value).filter(|value| *value >= 0.0)?),
            "total" => total = Some(parse_finite_f64(&value).filter(|value| *value > 0.0)?),
            "unit" => {
                if value.is_empty() {
                    return None;
                }
                unit = Some(value);
            }
            "eta_sec" => eta_sec = Some(value.parse().ok()?),
            _ => return None,
        }
    }

    Some(OrxEvent::Progress {
        done: done?,
        total: total?,
        unit,
        eta_sec,
    })
}

fn parse_artifact(assignments: Vec<(String, String)>) -> Option<OrxEvent> {
    let mut path = None;
    let mut kind = None;
    let mut label = None;
    let mut seen = BTreeSet::new();

    for (key, value) in assignments {
        if !seen.insert(key.clone()) {
            return None;
        }
        match key.as_str() {
            "path" => path = Some(normalize_relative_path(&value)?),
            "kind" => {
                if !is_token(&value) {
                    return None;
                }
                kind = Some(value);
            }
            "label" => {
                if value.is_empty() {
                    return None;
                }
                label = Some(value);
            }
            _ => return None,
        }
    }

    Some(OrxEvent::Artifact {
        path: path?,
        kind,
        label,
    })
}

fn parse_status(assignments: Vec<(String, String)>) -> Option<OrxEvent> {
    let mut phase = None;
    let mut note = None;
    let mut seen = BTreeSet::new();

    for (key, value) in assignments {
        if !seen.insert(key.clone()) {
            return None;
        }
        match key.as_str() {
            "phase" => {
                if !is_token(&value) {
                    return None;
                }
                phase = Some(value);
            }
            "note" => {
                if value.is_empty() {
                    return None;
                }
                note = Some(value);
            }
            _ => return None,
        }
    }

    Some(OrxEvent::Status {
        phase: phase?,
        note,
    })
}

fn parse_finite_f64(value: &str) -> Option<f64> {
    value.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn is_identifier(value: &str, max_chars: usize) -> bool {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    value.chars().count() <= max_chars
        && (first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn is_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/'))
}

fn normalize_relative_path(value: &str) -> Option<String> {
    if value.is_empty() || value.chars().any(char::is_control) {
        return None;
    }
    let normalized = value.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let first_component = normalized.split('/').next()?;
    if first_component.len() >= 2
        && first_component.as_bytes()[0].is_ascii_alphabetic()
        && first_component.as_bytes()[1] == b':'
    {
        return None;
    }

    let mut components = Vec::new();
    for component in normalized.split('/') {
        match component {
            "" | "." => {}
            ".." => return None,
            _ => components.push(component),
        }
    }
    (!components.is_empty()).then(|| components.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sorted_finite_metrics_and_optional_step() {
        let Some(OrxEvent::Metric { step, metrics }) =
            parse_orx_line("  ::orx:: metric zeta=2.5 step=42 loss=0.25  ")
        else {
            panic!("expected metric event");
        };
        assert_eq!(step, Some(42));
        assert_eq!(
            metrics.keys().map(String::as_str).collect::<Vec<_>>(),
            vec!["loss", "zeta"]
        );
        assert_eq!(metrics["loss"], 0.25);

        assert!(matches!(
            parse_orx_line("::orx:: metric accuracy=0.9"),
            Some(OrxEvent::Metric { step: None, .. })
        ));
    }

    #[test]
    fn rejects_non_finite_metrics_invalid_keys_and_missing_metrics() {
        for value in ["NaN", "nan", "inf", "-inf", "Infinity"] {
            assert!(parse_orx_line(&format!("::orx:: metric loss={value}")).is_none());
        }
        assert!(parse_orx_line("::orx:: metric 1loss=2").is_none());
        assert!(parse_orx_line(&format!("::orx:: metric {}=2", "a".repeat(65))).is_none());
        assert!(parse_orx_line("::orx:: metric step=1").is_none());
        assert!(parse_orx_line("::orx:: metric loss=2 loss=3").is_none());
    }

    #[test]
    fn parses_quoted_values_and_rejects_malformed_protocol_lines() {
        assert_eq!(
            parse_orx_line(r#"::orx:: status phase=training note="saved \"best\" to C:\\tmp""#),
            Some(OrxEvent::Status {
                phase: "training".into(),
                note: Some(r#"saved "best" to C:\tmp"#.into()),
            })
        );
        assert!(parse_orx_line("ordinary output ::orx:: metric x=1").is_none());
        assert!(parse_orx_line("::ORX:: metric x=1").is_none());
        assert!(parse_orx_line("::orx:: metric x=\"unterminated").is_none());
        assert!(parse_orx_line("::orx:: metric x=\"quoted\"tail").is_none());
        assert!(parse_orx_line(&format!("::orx:: metric x=1{}", " ".repeat(4_100))).is_none());
    }

    #[test]
    fn parses_progress_with_explicit_eta_only() {
        assert_eq!(
            parse_orx_line("::orx:: progress done=3 total=10 unit=steps eta_sec=17"),
            Some(OrxEvent::Progress {
                done: 3.0,
                total: 10.0,
                unit: Some("steps".into()),
                eta_sec: Some(17),
            })
        );
        assert_eq!(
            parse_orx_line("::orx:: progress done=3 total=10 unit=\"training examples\""),
            Some(OrxEvent::Progress {
                done: 3.0,
                total: 10.0,
                unit: Some("training examples".into()),
                eta_sec: None,
            })
        );
        assert!(parse_orx_line("::orx:: progress done=-1 total=2").is_none());
        assert!(parse_orx_line("::orx:: progress done=1 total=0").is_none());
        assert!(parse_orx_line("::orx:: progress done=NaN total=2").is_none());
        assert!(parse_orx_line("::orx:: progress done=1 total=2 eta_sec=-1").is_none());
        assert!(parse_orx_line("::orx:: progress done=1 total=2 extra=3").is_none());
    }

    #[test]
    fn rejects_unsafe_artifact_paths_and_normalizes_safe_backslashes() {
        for path in [
            "../secret",
            "a/../secret",
            "/etc/passwd",
            "C:\\foo",
            "C:foo",
            "bad\0path",
        ] {
            assert!(
                parse_orx_line(&format!("::orx:: artifact path=\"{path}\"")).is_none(),
                "accepted unsafe path: {path:?}"
            );
        }
        assert_eq!(
            parse_orx_line(
                r#"::orx:: artifact path=results\plots\loss.png kind=figure label="Loss curve""#
            ),
            Some(OrxEvent::Artifact {
                path: "results/plots/loss.png".into(),
                kind: Some("figure".into()),
                label: Some("Loss curve".into()),
            })
        );
    }

    #[test]
    fn progress_estimate_requires_two_advancing_observations() {
        let mut stream = ExperimentMetricStream::default();
        stream.ingest_line("::orx:: progress done=10 total=100", 1_000);
        assert_eq!(stream.progress.as_ref().unwrap().estimated_eta_sec, None);

        stream.ingest_line("::orx:: progress done=10 total=100", 5_000);
        assert_eq!(stream.progress.as_ref().unwrap().estimated_eta_sec, None);
        stream.ingest_line("::orx:: progress done=8 total=100", 6_000);
        assert_eq!(stream.progress.as_ref().unwrap().estimated_eta_sec, None);

        stream.ingest_line("::orx:: progress done=30 total=100", 16_000);
        assert_eq!(
            stream.progress.as_ref().unwrap().estimated_eta_sec,
            Some(32)
        );
    }

    #[test]
    fn progress_estimate_is_separate_from_reported_eta_and_completion_is_zero() {
        let mut stream = ExperimentMetricStream::default();
        stream.ingest_line("::orx:: progress done=10 total=100 eta_sec=999", 1_000);
        let event = stream
            .ingest_line("::orx:: progress done=30 total=100 eta_sec=42", 11_000)
            .unwrap();
        assert!(matches!(
            event,
            OrxEvent::Progress {
                eta_sec: Some(42),
                ..
            }
        ));
        let progress = stream.progress.as_ref().unwrap();
        assert_eq!(progress.reported_eta_sec, Some(42));
        assert_eq!(progress.estimated_eta_sec, Some(35));

        stream.ingest_line("::orx:: progress done=100 total=100", 12_000);
        assert_eq!(stream.progress.as_ref().unwrap().estimated_eta_sec, Some(0));
        stream.ingest_line("::orx:: progress done=150 total=100", 13_000);
        assert_eq!(stream.progress.as_ref().unwrap().estimated_eta_sec, Some(0));
    }

    #[test]
    fn progress_estimate_requires_increasing_observation_time() {
        let mut stream = ExperimentMetricStream::default();
        stream.ingest_line("::orx:: progress done=2 total=10", 10_000);
        stream.ingest_line("::orx:: progress done=4 total=10", 10_000);
        assert_eq!(stream.progress.as_ref().unwrap().estimated_eta_sec, None);
    }

    #[test]
    fn progress_estimate_overflow_is_unknown_instead_of_max_eta() {
        let mut stream = ExperimentMetricStream::default();
        stream.ingest_line("::orx:: progress done=0 total=1.7976931348623157e308", 1);
        stream.ingest_line(
            "::orx:: progress done=1e-308 total=1.7976931348623157e308",
            2,
        );
        assert_eq!(stream.progress.as_ref().unwrap().estimated_eta_sec, None);
    }

    #[test]
    fn metric_series_and_artifacts_remain_bounded() {
        let mut stream = ExperimentMetricStream::default();
        for step in 0..=DEFAULT_MAX_POINTS_PER_SERIES {
            stream.ingest_line(
                &format!("::orx:: metric step={step} loss={step}"),
                step as u64,
            );
        }
        let loss = &stream.series["loss"];
        assert_eq!(loss.points.len(), DEFAULT_MAX_POINTS_PER_SERIES);
        assert_eq!(loss.points[0].step, Some(1));
        assert_eq!(loss.dropped_points, 1);
        assert_eq!(loss.min, 0.0);
        assert_eq!(loss.max, DEFAULT_MAX_POINTS_PER_SERIES as f64);
        assert_eq!(loss.latest, DEFAULT_MAX_POINTS_PER_SERIES as f64);

        for index in 0..DEFAULT_MAX_SERIES + 1 {
            stream.ingest_line(&format!("::orx:: metric m{index}=1"), index as u64);
        }
        assert_eq!(stream.series.len(), DEFAULT_MAX_SERIES);
        assert!(stream.dropped_series > 0);

        for index in 0..DEFAULT_MAX_ARTIFACTS + 1 {
            stream.ingest_line(
                &format!("::orx:: artifact path=artifacts/{index}.txt"),
                index as u64,
            );
        }
        assert_eq!(stream.artifacts.len(), DEFAULT_MAX_ARTIFACTS);
        assert_eq!(stream.artifacts[0].path, "artifacts/1.txt");
        stream.ingest_line("::orx:: artifact path=artifacts/1.txt label=updated", 500);
        assert_eq!(stream.artifacts.len(), DEFAULT_MAX_ARTIFACTS);
        assert_eq!(stream.artifacts[0].label.as_deref(), Some("updated"));
        assert_eq!(stream.artifacts[0].observed_at_ms, 500);
    }

    #[test]
    fn chunk_ingestion_preserves_valid_event_order_and_updates_status() {
        let mut stream = ExperimentMetricStream::default();
        let events = stream.ingest_chunk(
            "::orx:: metric loss=1\ninvalid\n::orx:: status phase=done note=complete\n",
            50,
        );
        assert_eq!(events.len(), 2);
        assert_eq!(stream.latest_status.as_ref().unwrap().phase, "done");
        assert_eq!(stream.latest_status.as_ref().unwrap().observed_at_ms, 50);
    }
}
