//! Service-wide admission shared by conversation owners. Reservations and
//! active turns are counted under one lock; native I/O never holds that lock.

use crate::{AgentInstance, CollaborationError as E, ProjectController, valid_id};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConcurrencyLimits {
    /// None leaves live process capacity to each conversation's session table.
    #[serde(default)]
    pub max_live_processes: Option<u32>,
    #[serde(default)]
    pub instance_limits: Vec<InstanceConcurrencyLimit>,
    #[serde(default)]
    pub runtime_limits: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceConcurrencyLimit {
    pub project_id: String,
    pub instance_id: String,
    pub max_concurrent: u32,
}

impl ConcurrencyLimits {
    pub fn validate(&self) -> Result<(), E> {
        if self.max_live_processes == Some(0) {
            return Err(E::InvalidInput);
        }
        let mut seen = BTreeSet::new();
        for limit in &self.instance_limits {
            valid_id(&limit.project_id)?;
            valid_id(&limit.instance_id)?;
            if limit.max_concurrent == 0 || !seen.insert((&limit.project_id, &limit.instance_id)) {
                return Err(E::InvalidInput);
            }
        }
        for (runtime, limit) in &self.runtime_limits {
            valid_id(runtime)?;
            if *limit == 0 {
                return Err(E::InvalidInput);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct InstanceConcurrencyUsage {
    pub project_id: String,
    pub instance_id: String,
    pub working_sessions: usize,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdmissionUsage {
    pub limits: ConcurrencyLimits,
    pub live_processes: usize,
    pub working_sessions: usize,
    pub instances: Vec<InstanceConcurrencyUsage>,
    pub runtimes: BTreeMap<String, usize>,
}

#[derive(Debug, Clone)]
struct Occupant {
    project: String,
    instance: String,
    runtime: String,
    working: bool,
}

#[derive(Debug, Default)]
struct Pool {
    limits: ConcurrencyLimits,
    occupants: BTreeMap<String, Occupant>,
}

impl Pool {
    fn reason(
        &self,
        project: &str,
        instance: &str,
        runtime: &str,
        process: bool,
        work: bool,
        own: Option<&str>,
    ) -> Option<&'static str> {
        if process
            && self
                .limits
                .max_live_processes
                .is_some_and(|limit| self.occupants.len() >= limit as usize)
        {
            return Some("global_process_limit");
        }
        if !work {
            return None;
        }
        let working = self
            .occupants
            .iter()
            .filter(|(id, entry)| Some(id.as_str()) != own && entry.working)
            .map(|(_, entry)| entry);
        if let Some(limit) = self
            .limits
            .instance_limits
            .iter()
            .find(|limit| limit.project_id == project && limit.instance_id == instance)
            && working
                .clone()
                .filter(|entry| entry.project == project && entry.instance == instance)
                .count()
                >= limit.max_concurrent as usize
        {
            return Some("instance_parallel_limit");
        }
        if self
            .limits
            .runtime_limits
            .get(runtime)
            .is_some_and(|limit| {
                working.filter(|entry| entry.runtime == runtime).count() >= *limit as usize
            })
        {
            return Some("runtime_parallel_limit");
        }
        None
    }
}

/// One authority for all conversation controllers in a local service.
/// Defaults add no global, instance or runtime limit.
#[derive(Debug, Clone, Default)]
pub struct SharedAdmissionPool(Arc<Mutex<Pool>>);

impl SharedAdmissionPool {
    pub fn set_limits(&self, limits: ConcurrencyLimits) -> Result<(), E> {
        limits.validate()?;
        self.0.lock().map_err(|_| E::Storage)?.limits = limits;
        Ok(())
    }

    pub fn snapshot(&self) -> Result<AdmissionUsage, E> {
        let pool = self.0.lock().map_err(|_| E::Storage)?;
        let mut by_instance = BTreeMap::new();
        let mut runtimes = BTreeMap::new();
        for entry in pool.occupants.values() {
            let count = by_instance
                .entry((entry.project.clone(), entry.instance.clone()))
                .or_insert(0usize);
            if entry.working {
                *count += 1;
                *runtimes.entry(entry.runtime.clone()).or_insert(0usize) += 1;
            }
        }
        for limit in &pool.limits.instance_limits {
            by_instance
                .entry((limit.project_id.clone(), limit.instance_id.clone()))
                .or_insert(0);
        }
        let instances = by_instance
            .into_iter()
            .map(|((project_id, instance_id), working_sessions)| {
                let limit = pool
                    .limits
                    .instance_limits
                    .iter()
                    .find(|limit| {
                        limit.project_id == project_id && limit.instance_id == instance_id
                    })
                    .map(|limit| limit.max_concurrent);
                InstanceConcurrencyUsage {
                    project_id,
                    instance_id,
                    working_sessions,
                    limit,
                }
            })
            .collect();
        Ok(AdmissionUsage {
            limits: pool.limits.clone(),
            live_processes: pool.occupants.len(),
            working_sessions: pool
                .occupants
                .values()
                .filter(|entry| entry.working)
                .count(),
            instances,
            runtimes,
        })
    }

    /// A readiness check creates a real native session and model turn, so
    /// it uses the same atomic process/work limits as conversation sessions.
    /// None means capacity is held; no native process should be launched.
    pub fn reserve_readiness(
        &self,
        project: &str,
        instance: &AgentInstance,
    ) -> Result<Option<ReadinessAdmission>, E> {
        valid_id(project)?;
        match self.reserve(
            crate::fresh_id("readiness-admission-")?,
            project,
            instance,
            true,
        ) {
            Ok(mut permit) => {
                permit.release_on_drop = false;
                Ok(Some(ReadinessAdmission { permit }))
            }
            Err(E::Busy) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn reason(
        &self,
        project: &str,
        instance: &AgentInstance,
        process: bool,
        work: bool,
    ) -> Result<Option<&'static str>, E> {
        Ok(self.0.lock().map_err(|_| E::Storage)?.reason(
            project,
            &instance.instance_id,
            instance.runtime.as_str(),
            process,
            work,
            None,
        ))
    }

    pub(crate) fn reserve(
        &self,
        id: String,
        project: &str,
        instance: &AgentInstance,
        work: bool,
    ) -> Result<AdmissionPermit, E> {
        let mut pool = self.0.lock().map_err(|_| E::Storage)?;
        if pool.occupants.contains_key(&id) {
            return Err(E::InvalidTransition);
        }
        if pool
            .reason(
                project,
                &instance.instance_id,
                instance.runtime.as_str(),
                true,
                work,
                None,
            )
            .is_some()
        {
            return Err(E::Busy);
        }
        pool.occupants.insert(
            id.clone(),
            Occupant {
                project: project.into(),
                instance: instance.instance_id.clone(),
                runtime: instance.runtime.as_str().into(),
                working: work,
            },
        );
        Ok(AdmissionPermit {
            pool: self.clone(),
            id,
            release_on_drop: true,
        })
    }
}

/// Held until real process/stream closure. A stop request cannot drop it.
#[derive(Debug)]
pub(crate) struct AdmissionPermit {
    pool: SharedAdmissionPool,
    id: String,
    release_on_drop: bool,
}

/// Capacity for an unregistered readiness session. Consume `confirm_closed`
/// only after complete native closure (or positive evidence no process was
/// created). Dropping an unconfirmed lease retains the capacity in the pool.
#[derive(Debug)]
pub struct ReadinessAdmission {
    permit: AdmissionPermit,
}

impl ReadinessAdmission {
    pub fn confirm_closed(mut self) {
        self.permit.release_on_drop = true;
    }
}

impl AdmissionPermit {
    pub(crate) fn retain_until_confirmation(&mut self) {
        self.release_on_drop = false;
    }

    pub(crate) fn confirm_closed(mut self) {
        self.release_on_drop = true;
    }
    pub(crate) fn begin_work(&self) -> Result<Option<&'static str>, E> {
        let mut pool = self.pool.0.lock().map_err(|_| E::Storage)?;
        let entry = pool
            .occupants
            .get(&self.id)
            .ok_or(E::InvalidTransition)?
            .clone();
        if entry.working {
            return Ok(None);
        }
        if let Some(reason) = pool.reason(
            &entry.project,
            &entry.instance,
            &entry.runtime,
            false,
            true,
            Some(&self.id),
        ) {
            return Ok(Some(reason));
        }
        pool.occupants
            .get_mut(&self.id)
            .ok_or(E::InvalidTransition)?
            .working = true;
        Ok(None)
    }

    pub(crate) fn end_work(&self) -> Result<(), E> {
        let mut pool = self.pool.0.lock().map_err(|_| E::Storage)?;
        pool.occupants
            .get_mut(&self.id)
            .ok_or(E::InvalidTransition)?
            .working = false;
        Ok(())
    }
}

impl Drop for AdmissionPermit {
    fn drop(&mut self) {
        if self.release_on_drop
            && let Ok(mut pool) = self.pool.0.lock()
        {
            pool.occupants.remove(&self.id);
        }
    }
}

impl ProjectController {
    pub(crate) fn release_idle_admissions(&self) -> Result<(), E> {
        for channel in self.channels.values().filter(|channel| {
            channel.turn.is_none() && channel.ready && !channel.closed && !channel.failed
        }) {
            if let Some(permit) = &channel.admission {
                permit.end_work()?;
            }
        }
        Ok(())
    }

    pub fn set_admission_pool(&mut self, pool: SharedAdmissionPool) -> Result<(), E> {
        if self.channels.values().any(|channel| !channel.closed)
            || !self.unconfirmed_startups.is_empty()
        {
            return Err(E::InvalidTransition);
        }
        self.admissions = pool;
        Ok(())
    }

    pub fn admission_usage(&self) -> Result<AdmissionUsage, E> {
        self.admissions.snapshot()
    }

    pub(crate) fn admission_reason(
        &self,
        instance: &AgentInstance,
        process: bool,
        work: bool,
    ) -> Result<Option<&'static str>, E> {
        if process && self.startup_budget == Some(0) {
            return Ok(Some("startup_queue"));
        }
        self.admissions
            .reason(&self.registration.project_id, instance, process, work)
    }
}
