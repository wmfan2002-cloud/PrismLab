//! The executors a conversation's coordinator may delegate to.
//!
//! A selection the user made is used exactly as given. With no selection,
//! every assistant registered in the conversation that can run now in its
//! control mode is a candidate, so collaboration needs no team setup. Either
//! way the coordinator never reaches beyond the conversation's own instances;
//! control, authorization and budget checks are unchanged.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{CollaborationError as E, *};
use serde::Serialize;

/// Executor turns running side by side in one conversation: a launch and every
/// later turn of an existing session count. Further work stays queued and
/// starts as running turns end. Input the user wrote to an executor may use one
/// slot above this limit.
pub const PARALLEL_EXECUTORS: usize = 4;
/// The most the user can let work side by side. The Lab keeps at most 64
/// open sessions per conversation, coordinator and finished ones included.
pub const MAX_PARALLEL_EXECUTORS: u8 = 32;
pub const MAX_OPEN_SESSIONS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TeamMember {
    pub instance_id: String,
    pub label: String,
    pub runtime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_description: Option<String>,
    /// Whether it can be started now in this conversation's control mode.
    pub available: bool,
    /// Runs assigned to it that are queued or in a turn.
    pub active_runs: usize,
    /// Also this conversation's coordinator. Its executor sessions are
    /// separate native sessions with their own task.
    pub coordinates: bool,
    /// Why its latest executor turn in this Project failed, when that was
    /// recent and about the member itself (login, quota, model, upstream,
    /// launch) rather than the task. It is likely to fail the same way again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recent_failure: Option<String>,
    /// It completed a turn or passed a readiness check in this Project
    /// within the last hours.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub verified: bool,
    /// A readiness check of it is running; its result arrives shortly.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub checking: bool,
    /// Why an isolated readiness check could not determine this member's
    /// condition. It stays selectable; a real task can establish readiness.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_notice: Option<String>,
    /// Seconds its last passed readiness check took from launch to the end
    /// of a one-word answer: start-up plus one model reply.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_seconds: Option<u32>,
    /// What the Agent's own CLI reported about its login, without a model
    /// request, within the last ten minutes. A completed turn or passed check
    /// also sets LoggedIn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login: Option<prismlab_host::LoginStatus>,
    /// Its login status command is running.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub login_checking: bool,
    /// The models (and thinking levels) the user lets the coordinator choose
    /// from for each task given to this member (`model_choice`). Absent: off,
    /// every Run uses the member's own model and thinking level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_choice: Option<crate::MemberModelChoice>,
}

/// How long a member's own failure counts against choosing it again.
pub(crate) const RECENT_FAILURE: std::time::Duration = std::time::Duration::from_secs(30 * 60);
/// How long a completed turn or a passed check counts as "works".
pub(crate) const VERIFIED: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);
/// How long a login status command's answer is shown. Login can change in
/// the user's terminal at any time and asking again is cheap.
pub(crate) const LOGIN_FRESH: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// What the Project knows about each member's own condition, by instance id:
/// that it just failed for a reason of its own, that it completed a turn or
/// passed a readiness check, or that a check is running. A login, quota,
/// model, upstream or launch failure belongs to the assistant, not to the
/// conversation that met it first, so the host shares one record among the
/// conversations of a Project. With a file (`stored`) the record survives a
/// restart of the service; it is advice for the next choice, so a file that
/// cannot be read or written is ignored.
#[derive(Debug, Clone, Default)]
pub struct RecentFailures(Arc<Mutex<FailureRecord>>);

#[derive(Debug, Default)]
struct FailureRecord {
    /// Reason and wall-clock time in milliseconds, by instance id.
    members: BTreeMap<String, (String, u64)>,
    /// When each member last completed a turn or passed a check.
    verified: BTreeMap<String, u64>,
    /// How many seconds each member took to answer its last passed check,
    /// from launch to the end of a one-word turn.
    seconds: BTreeMap<String, u32>,
    /// Members with a readiness check in flight. Not saved.
    checking: std::collections::BTreeSet<String>,
    /// Indeterminate readiness checks are held briefly to avoid repeating
    /// the same automatic check. Not saved; explicit checks clear the notice.
    check_notices: BTreeMap<String, (String, u64)>,
    /// What each member's login status command last answered, and when.
    /// Not saved: an old answer would only show a stale state.
    login: BTreeMap<String, (prismlab_host::LoginStatus, u64)>,
    /// Members whose login status command is running. Not saved.
    login_checking: std::collections::BTreeSet<String>,
    file: Option<PathBuf>,
}

fn wall_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn within(at_ms: u64, window: std::time::Duration) -> bool {
    u128::from(wall_clock_ms().saturating_sub(at_ms)) < window.as_millis()
}

impl FailureRecord {
    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        let mut members: BTreeMap<&String, serde_json::Value> = self
            .members
            .iter()
            .map(|(instance, (reason, at_ms))| {
                (
                    instance,
                    serde_json::json!({"reason": reason, "at_ms": at_ms}),
                )
            })
            .collect();
        for (instance, at_ms) in &self.verified {
            let entry = members
                .entry(instance)
                .or_insert_with(|| serde_json::json!({}));
            entry["verified_at_ms"] = (*at_ms).into();
            if let Some(seconds) = self.seconds.get(instance) {
                entry["check_seconds"] = (*seconds).into();
            }
        }
        let Ok(text) = serde_json::to_vec(&members) else {
            return;
        };
        // Written beside the target and renamed, so a reader never sees half.
        let partial = file.with_extension("json.partial");
        if std::fs::write(&partial, text).is_ok() && std::fs::rename(&partial, file).is_err() {
            let _ = std::fs::remove_file(&partial);
        }
    }
}

impl RecentFailures {
    /// The record kept in `file`; entries older than their window are dropped.
    pub fn stored(file: PathBuf) -> Self {
        let saved = std::fs::read(&file)
            .ok()
            .and_then(|text| {
                serde_json::from_slice::<BTreeMap<String, serde_json::Value>>(&text).ok()
            })
            .unwrap_or_default();
        let mut record = FailureRecord {
            file: Some(file),
            ..FailureRecord::default()
        };
        for (instance, entry) in saved {
            if let (Some(reason), Some(at_ms)) = (entry["reason"].as_str(), entry["at_ms"].as_u64())
                && within(at_ms, RECENT_FAILURE)
            {
                record
                    .members
                    .insert(instance.clone(), (reason.to_owned(), at_ms));
            }
            if let Some(at_ms) = entry["verified_at_ms"].as_u64()
                && within(at_ms, VERIFIED)
            {
                if let Some(seconds) = entry["check_seconds"].as_u64() {
                    record.seconds.insert(instance.clone(), seconds as u32);
                }
                record.verified.insert(instance, at_ms);
            }
        }
        Self(Arc::new(Mutex::new(record)))
    }

    /// The member failed for a reason of its own.
    pub fn note(&self, instance: &str, reason: &str) {
        if let Ok(mut record) = self.0.lock() {
            record
                .members
                .insert(instance.into(), (reason.into(), wall_clock_ms()));
            record.check_notices.remove(instance);
            record.verified.remove(instance);
            record.seconds.remove(instance);
            record.save();
        }
    }

    /// The member completed a turn or passed a check: it works, so its login
    /// does too (keeping the kind its status command reported).
    pub fn clear(&self, instance: &str) {
        if let Ok(mut record) = self.0.lock() {
            let now = wall_clock_ms();
            record.members.remove(instance);
            record.check_notices.remove(instance);
            record.verified.insert(instance.into(), now);
            let method = record
                .login
                .get(instance)
                .and_then(|(status, _)| status.method);
            record.login.insert(
                instance.into(),
                (
                    prismlab_host::LoginStatus {
                        state: prismlab_host::LoginState::LoggedIn,
                        method,
                    },
                    now,
                ),
            );
            record.save();
        }
    }

    pub fn reason(&self, instance: &str) -> Option<String> {
        let record = self.0.lock().ok()?;
        record
            .members
            .get(instance)
            .filter(|(_, at_ms)| within(*at_ms, RECENT_FAILURE))
            .map(|(reason, _)| reason.clone())
    }

    /// Whether the member completed a turn or passed a check recently.
    pub fn verified(&self, instance: &str) -> bool {
        self.0.lock().is_ok_and(|record| {
            record
                .verified
                .get(instance)
                .is_some_and(|at_ms| within(*at_ms, VERIFIED))
        })
    }

    /// Marks a readiness check of the member as running. `false`: one
    /// already is, so no second one should start.
    pub fn begin_check(&self, instance: &str) -> bool {
        self.0.lock().is_ok_and(|mut record| {
            if !record.checking.insert(instance.into()) {
                return false;
            }
            record.check_notices.remove(instance);
            true
        })
    }

    /// The check ended: with its failure reason, or having passed after
    /// `seconds` from launch to the end of the turn.
    pub fn end_check(&self, instance: &str, outcome: Result<u32, &str>) {
        if let Ok(mut record) = self.0.lock() {
            record.checking.remove(instance);
            record.check_notices.remove(instance);
            if let Ok(seconds) = outcome {
                record.seconds.insert(instance.into(), seconds);
            }
        }
        match outcome {
            Err(reason) => self.note(instance, reason),
            Ok(_) => self.clear(instance),
        }
    }

    /// How long the member's last passed check took, while it still counts.
    pub fn response_seconds(&self, instance: &str) -> Option<u32> {
        let record = self.0.lock().ok()?;
        record
            .verified
            .get(instance)
            .filter(|at_ms| within(**at_ms, VERIFIED))
            .and_then(|_| record.seconds.get(instance).copied())
    }

    /// The check could not be made: nothing was learned about the member.
    pub fn cancel_check(&self, instance: &str) {
        if let Ok(mut record) = self.0.lock() {
            record.checking.remove(instance);
            record.check_notices.remove(instance);
        }
    }

    /// The check ended without classifying the member as working or failed.
    /// The notice suppresses automatic checks while fresh, not task selection.
    pub fn end_check_unknown(&self, instance: &str, notice: &str) {
        if let Ok(mut record) = self.0.lock() {
            record.checking.remove(instance);
            record
                .check_notices
                .insert(instance.into(), (notice.into(), wall_clock_ms()));
        }
    }

    pub fn check_notice(&self, instance: &str) -> Option<String> {
        let record = self.0.lock().ok()?;
        record
            .check_notices
            .get(instance)
            .filter(|(_, at_ms)| within(*at_ms, LOGIN_FRESH))
            .map(|(notice, _)| notice.clone())
    }

    pub fn checking(&self, instance: &str) -> bool {
        self.0
            .lock()
            .is_ok_and(|record| record.checking.contains(instance))
    }

    /// Marks the member's login status command as running. `false`: one
    /// already is.
    pub fn begin_login(&self, instance: &str) -> bool {
        self.0
            .lock()
            .is_ok_and(|mut record| record.login_checking.insert(instance.into()))
    }

    /// The login status command answered. `Unknown` and `NotOffered` are
    /// kept too, so the roster can say so and the member is not asked again
    /// at once.
    pub fn end_login(&self, instance: &str, status: prismlab_host::LoginStatus) {
        if let Ok(mut record) = self.0.lock() {
            record.login_checking.remove(instance);
            record
                .login
                .insert(instance.into(), (status, wall_clock_ms()));
        }
    }

    /// The login status command could not be started.
    pub fn cancel_login(&self, instance: &str) {
        if let Ok(mut record) = self.0.lock() {
            record.login_checking.remove(instance);
        }
    }

    /// The member's latest login answer, while it is fresh.
    pub fn login(&self, instance: &str) -> Option<prismlab_host::LoginStatus> {
        let record = self.0.lock().ok()?;
        record
            .login
            .get(instance)
            .filter(|(_, at_ms)| within(*at_ms, LOGIN_FRESH))
            .map(|(status, _)| *status)
    }

    pub fn login_checking(&self, instance: &str) -> bool {
        self.0
            .lock()
            .is_ok_and(|record| record.login_checking.contains(instance))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Team {
    /// No explicit selection: the roster follows what can run now.
    pub automatic: bool,
    pub members: Vec<TeamMember>,
    pub parallel_limit: usize,
    /// Seconds the coordinator's turn of returns waits for more while others
    /// work (`gather`); 0 is off.
    pub return_gather_seconds: u8,
}

impl ProjectController {
    /// Whether this conversation lets its coordinator delegate work.
    pub fn team_enabled(&self) -> Result<bool, E> {
        Ok(self.state()?.team_enabled)
    }

    /// Enables or disables future delegation without interrupting existing Runs.
    pub fn set_team_enabled(&mut self, command: &str, enabled: bool) -> Result<(), E> {
        self.conversation
            .decide(command, None, &("team_enabled", enabled), |state| {
                state.team_enabled = enabled;
                Ok(())
            })?;
        Ok(())
    }

    /// How many executors may work side by side in this conversation.
    pub fn parallel_limit(&self) -> Result<usize, E> {
        Ok(self
            .state()?
            .parallel_limit
            .map_or(PARALLEL_EXECUTORS, usize::from))
    }

    /// Sets that number; `None` returns to the default. Running turns are not
    /// stopped by a lower number; new launches and new turns wait.
    pub fn set_parallel_limit(&mut self, command: &str, limit: Option<u8>) -> Result<(), E> {
        if limit.is_some_and(|limit| limit == 0 || limit > MAX_PARALLEL_EXECUTORS) {
            return Err(E::InvalidInput);
        }
        self.conversation
            .decide(command, None, &("parallel_limit", limit), |state| {
                state.parallel_limit = limit;
                Ok(())
            })?;
        Ok(())
    }

    fn runs_now(&self, state: &LabState, instance: &AgentInstance) -> bool {
        self.availability(instance).availability == "available"
            && self.supports_execution_mode(instance, state.mode)
    }

    /// Whether `instance` belongs to this conversation's team: the user's
    /// selection, or with none every assistant registered here. This bounds
    /// whom the coordinator may address. It does not say the member can start
    /// now, so work that already exists keeps its member through an outage
    /// and a governed preview can still classify an unavailable candidate.
    pub fn in_team(&self, state: &LabState, instance: &str) -> bool {
        if state.executor_ids.is_empty() {
            state.instances.contains_key(instance)
        } else {
            state.executor_ids.iter().any(|id| id == instance)
        }
    }

    /// A member the coordinator named for a new task. An automatic team is
    /// what can run now, so one that cannot is refused before anything is
    /// created; a selected member is used as the user chose it.
    pub(crate) fn check_named_executor(&self, state: &LabState, instance: &str) -> Result<(), E> {
        if state.executor_ids.is_empty()
            && !state
                .instances
                .get(instance)
                .is_some_and(|instance| self.runs_now(state, instance))
        {
            return Err(E::ExecutorUnavailable);
        }
        Ok(())
    }

    /// The roster with each member's load. An automatic team also retains an
    /// unavailable member while its Runs still exist. Availability controls
    /// new selection, not the visibility or ownership of existing work.
    pub fn team(&self) -> Result<Team, E> {
        let state = self.state()?;
        let load = self.worker_load()?;
        let held_members = self
            .channels
            .values()
            .filter(|channel| !channel.closed)
            .filter_map(|channel| {
                channel
                    .worker
                    .as_ref()
                    .map(|worker| worker.instance_id.as_str())
            })
            .chain(
                state
                    .parked_sessions
                    .values()
                    .map(|marker| marker.worker.instance_id.as_str()),
            )
            .chain(
                state
                    .session_resume_retries
                    .values()
                    .map(|row| row.instance_id.as_str()),
            )
            .chain(
                self.unconfirmed_startups
                    .values()
                    .map(|pending| pending.instance_id.as_str()),
            )
            .collect::<std::collections::BTreeSet<_>>();
        let automatic = state.executor_ids.is_empty();
        let coordinator = state
            .coordinator
            .as_ref()
            .map(|coordinator| coordinator.instance_id.as_str());
        let candidates: Vec<&AgentInstance> = if automatic {
            state.instances.values().collect()
        } else {
            state
                .executor_ids
                .iter()
                .filter_map(|id| state.instances.get(id))
                .collect()
        };
        let members = candidates
            .into_iter()
            .filter_map(|instance| {
                let available = self.runs_now(&state, instance);
                let active_runs = load.get(&instance.instance_id).copied().unwrap_or(0);
                (available
                    || !automatic
                    || active_runs > 0
                    || held_members.contains(instance.instance_id.as_str()))
                .then(|| TeamMember {
                    instance_id: instance.instance_id.clone(),
                    label: instance.label.clone(),
                    runtime: instance.runtime.as_str().into(),
                    model: instance.model.clone(),
                    role_description: instance
                        .role_description
                        .clone()
                        .filter(|description| !description.trim().is_empty()),
                    available,
                    active_runs,
                    coordinates: coordinator == Some(instance.instance_id.as_str()),
                    recent_failure: self.recent_failures.reason(&instance.instance_id),
                    verified: self.recent_failures.verified(&instance.instance_id),
                    checking: self.recent_failures.checking(&instance.instance_id),
                    check_notice: self.recent_failures.check_notice(&instance.instance_id),
                    response_seconds: self.recent_failures.response_seconds(&instance.instance_id),
                    login: self.recent_failures.login(&instance.instance_id),
                    login_checking: self.recent_failures.login_checking(&instance.instance_id),
                    model_choice: self.member_model_choice(&state, &instance.instance_id),
                })
            })
            .collect();
        Ok(Team {
            automatic,
            members,
            parallel_limit: self.parallel_limit()?,
            return_gather_seconds: self.return_gather_seconds()?,
        })
    }

    /// The executor for work whose coordinator named none: a member that has
    /// not just failed for a reason of its own and whose CLI does not report
    /// it logged out, then one whose readiness check or login status command
    /// is not still running, then the least loaded, another assistant before
    /// the coordinator's own instance, then roster order.
    pub(crate) fn pick_executor(&self) -> Result<String, E> {
        self.team()?
            .members
            .into_iter()
            .filter(|member| member.available)
            .min_by_key(|member| {
                (
                    member.recent_failure.is_some()
                        || member.login.is_some_and(|login| {
                            login.state == prismlab_host::LoginState::LoggedOut
                        }),
                    member.checking || member.login_checking,
                    member.active_runs,
                    member.coordinates,
                )
            })
            .map(|member| member.instance_id)
            .ok_or(E::NoExecutorAvailable)
    }
}
