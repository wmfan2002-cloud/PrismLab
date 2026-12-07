//! Whether each assistant is logged in, from its Agent's own CLI status
//! command (`prismlab_host::login_status`): no model request, no terminal, no
//! session. Claude Code, Codex and Pi have such a command; OpenCode, Kimi Code
//! and the other catalog Agents are `not_offered`, and only the readiness
//! check (one real turn) can tell for them.
//!
//! The answer goes to the Project's member health record in memory only
//! (`RecentFailures::end_login`), where the roster, the readiness check and
//! the automatic choice of an executor read it. Only the state and the kind
//! of login are kept; the command's output never leaves the host call.

use std::{
    thread::JoinHandle,
    time::{Duration, Instant},
};

use prismlab_collaboration::{
    AgentInstance, AgentRuntime, ProjectController, ProjectRegistration, RecentFailures,
};
use prismlab_host::{
    CatalogLaunchSupport, LoginPlan, LoginStatus, NativeProfileSource, catalog_launch_support,
    catalog_login_plan, direct_native_source, discover_native_executable_in,
    find_catalog_executables, native_login_plan, run_login_probe, run_login_probe_checked,
};

use crate::{
    agents::AgentDirectory,
    native::{NativeFactory, runtime},
    readiness::Launcher,
};

/// Ends the member's login status command in the health record whatever
/// happens to the thread that runs it.
struct InFlight {
    failures: RecentFailures,
    instance: String,
    status: Option<LoginStatus>,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        match self.status {
            Some(status) => self.failures.end_login(&self.instance, status),
            None => self.failures.cancel_login(&self.instance),
        }
    }
}

fn answer(
    factory: &NativeFactory,
    registration: &ProjectRegistration,
    instance: &AgentInstance,
) -> LoginStatus {
    match factory.login_plan(registration, instance) {
        LoginPlan::Known(status) => status,
        LoginPlan::Run(probe) => run_login_probe(probe),
    }
}

/// How long a probe waits for the member's status command already running
/// (the roster's own, say) to answer: that command's own time limit, with a
/// margin for starting it.
const IN_FLIGHT_WAIT: Duration = Duration::from_secs(20);

/// Asks the member's CLI now and records the answer. When its status
/// command is already running, waits for that one's answer instead, so a
/// readiness check does not go on to a model request the answer would have
/// spared; `Unknown` if it does not come in time.
pub(crate) fn probe_checked(
    factory: &NativeFactory,
    registration: &ProjectRegistration,
    instance: &AgentInstance,
    failures: &RecentFailures,
) -> Result<LoginStatus, prismlab_host::StartupClosureId> {
    if !failures.begin_login(&instance.instance_id) {
        let deadline = Instant::now() + IN_FLIGHT_WAIT;
        while failures.login_checking(&instance.instance_id) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        return Ok(failures
            .login(&instance.instance_id)
            .unwrap_or(LoginStatus::UNKNOWN));
    }
    let mut flight = InFlight {
        failures: failures.clone(),
        instance: instance.instance_id.clone(),
        status: None,
    };
    let status = match factory.login_plan(registration, instance) {
        LoginPlan::Known(status) => status,
        LoginPlan::Run(probe) => run_login_probe_checked(probe)?,
    };
    flight.status = Some(status);
    Ok(status)
}

/// Starts the status command of each idle member with no fresh answer and
/// returns the ids that began. The roster shows them as `login_checking`
/// from this moment.
pub(crate) fn begin_stale(owner: &ProjectController, launcher: &Launcher) -> Vec<String> {
    let (Ok(state), Ok(team)) = (owner.state(), owner.team()) else {
        return vec![];
    };
    let mut started = vec![];
    for member in team.members.into_iter().filter(|member| {
        member.available
            && member.login.is_none()
            && !member.login_checking
            && !member.checking
            && member.active_runs == 0
    }) {
        let Some(instance) = state.instances.get(&member.instance_id).cloned() else {
            continue;
        };
        let failures = owner.recent_failures.clone();
        if !failures.begin_login(&instance.instance_id) {
            continue;
        }
        let mut flight = InFlight {
            failures,
            instance: instance.instance_id.clone(),
            status: None,
        };
        // The conversation's private state, where the roots its runs use
        // live, not the Project's.
        let registration = owner.runtime_registration();
        let factory = NativeFactory {
            bridge_executable: launcher.bridge_executable.clone(),
            agents: launcher.agents.clone(),
        };
        // A thread that cannot be created drops `flight`, which ends the
        // command as never run.
        if std::thread::Builder::new()
            .name("login-status".into())
            .spawn(move || {
                flight.status = Some(answer(&factory, &registration, &instance));
            })
            .is_ok()
        {
            started.push(member.instance_id);
        }
    }
    started
}

/// The plan for an Agent a first message would add by itself (the same test
/// as `team::default_profile`): Claude Code or Codex on the user's ordinary
/// configuration, or a verified catalog Agent with a single executable.
fn preview_plan(
    agents: &AgentDirectory,
    id: &str,
    workspace: Option<&std::path::Path>,
) -> Option<LoginPlan> {
    let entry = agents.entry(id)?;
    let environment = agents.environment();
    match catalog_launch_support(entry) {
        CatalogLaunchSupport::Dedicated => {
            let native = runtime(&AgentRuntime::parse(&entry.id)?)?;
            let executable = discover_native_executable_in(native, &environment).ok()?;
            let direct = direct_native_source(native, &environment)?;
            Some(native_login_plan(
                native,
                &NativeProfileSource::DirectLocal,
                &executable,
                None,
                Some(&direct),
                workspace,
            ))
        }
        CatalogLaunchSupport::Launchable { verified: true } if !agents.custom(&entry.id) => {
            let found = find_catalog_executables(entry, &environment).ok()?;
            let [only] = found.as_slice() else {
                return None;
            };
            Some(catalog_login_plan(
                &entry.id,
                Some(only),
                None,
                &environment,
                workspace,
            ))
        }
        _ => None,
    }
}

enum Pending {
    Done(LoginStatus),
    Running(JoinHandle<LoginStatus>),
}

/// For the roster before the first message, which has no assistants yet:
/// the login state of each named Agent that would join, asked side by side.
/// Not cached; each command is bounded by its own time limit.
pub(crate) fn runtime_preview(
    agents: &AgentDirectory,
    runtimes: &[String],
    workspace: Option<&std::path::Path>,
) -> Vec<(String, LoginStatus)> {
    let pending: Vec<(String, Pending)> = runtimes
        .iter()
        .map(|id| {
            let plan = preview_plan(agents, id, workspace)
                .unwrap_or(LoginPlan::Known(LoginStatus::NOT_OFFERED));
            (
                id.clone(),
                match plan {
                    LoginPlan::Known(status) => Pending::Done(status),
                    LoginPlan::Run(probe) => match std::thread::Builder::new()
                        .name("login-status".into())
                        .spawn(move || run_login_probe(probe))
                    {
                        Ok(handle) => Pending::Running(handle),
                        Err(_) => Pending::Done(LoginStatus::UNKNOWN),
                    },
                },
            )
        })
        .collect();
    pending
        .into_iter()
        .map(|(id, pending)| {
            (
                id,
                match pending {
                    Pending::Done(status) => status,
                    Pending::Running(handle) => handle.join().unwrap_or(LoginStatus::UNKNOWN),
                },
            )
        })
        .collect()
}
