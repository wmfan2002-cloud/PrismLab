//! Exact per-session model intent for ACP peers whose load restores saved models.
//! This private registration is separate from display-only attempt observations.

use std::path::{Path, PathBuf};

use prismlab_domain::{NativeSessionId, SessionId};
use serde::{Deserialize, Serialize};

use super::{CatalogLaunchError as E, agent_id, ordinary_directory, valid_model};
use crate::{AcpLaunch, ChannelLaunch, ChannelRuntime};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Binding {
    format: u8,
    lab_session: String,
    native_session: String,
    agent: String,
    cwd: PathBuf,
    model: Option<String>,
}

fn path(root: &Path, lab: &SessionId) -> Result<PathBuf, E> {
    if !root.is_absolute()
        || !lab
            .as_str()
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
    {
        return Err(E::ResumeModelUnregistered);
    }
    Ok(root.join(format!("acp-model-{}.json", lab.as_str())))
}

fn read(root: &Path, lab: &SessionId) -> Result<Option<Binding>, E> {
    crate::channel::read_private_launch_file(&path(root, lab)?, 8192)
        .map_err(|_| E::ResumeModelUnregistered)?
        .map(|bytes| {
            let value: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| E::ResumeModelUnregistered)?;
            if value.get("model").is_none() {
                return Err(E::ResumeModelUnregistered);
            }
            serde_json::from_value(value).map_err(|_| E::ResumeModelUnregistered)
        })
        .transpose()
}

/// Verifies the immutable model intent for exactly the registered Lab/native session.
pub fn check(
    root: &Path,
    lab: &SessionId,
    native: &NativeSessionId,
    agent: &str,
    cwd: &Path,
    model: Option<&str>,
) -> Result<(), E> {
    let saved = read(root, lab)?.ok_or(E::ResumeModelUnregistered)?;
    if saved.format != 1
        || saved.lab_session != lab.as_str()
        || saved.native_session != native.as_str()
        || saved.agent != agent
        || saved.cwd != ordinary_directory(cwd)
    {
        return Err(E::ResumeModelUnregistered);
    }
    if saved.model.as_deref() != model {
        return Err(E::ResumeModelChanged);
    }
    Ok(())
}

pub(crate) fn validate(plan: &ChannelLaunch, acp: &AcpLaunch) -> Result<(), E> {
    let Some(binding) = &acp.model_binding else {
        return Ok(());
    };
    if !agent_id(&acp.agent)
        || !binding.model.as_deref().is_none_or(valid_model)
        || acp.requested_model.is_some()
    {
        return Err(E::InvalidLaunch);
    }
    if let Some(native) = &plan.resume_native {
        check(
            &plan.private_state,
            &plan.lab_session,
            native,
            &acp.agent,
            &plan.cwd,
            binding.model.as_deref(),
        )?;
    }
    Ok(())
}

/// Called before Ready is published. A missing record on resume is never recreated.
pub(crate) fn confirm(
    plan: &ChannelLaunch,
    native: &NativeSessionId,
    resumed: bool,
) -> Result<(), E> {
    let ChannelRuntime::Acp(acp) = &plan.runtime else {
        return Ok(());
    };
    let Some(binding) = &acp.model_binding else {
        return Ok(());
    };
    if resumed || read(&plan.private_state, &plan.lab_session)?.is_some() {
        return check(
            &plan.private_state,
            &plan.lab_session,
            native,
            &acp.agent,
            &plan.cwd,
            binding.model.as_deref(),
        );
    }
    let record = Binding {
        format: 1,
        lab_session: plan.lab_session.as_str().into(),
        native_session: native.as_str().into(),
        agent: acp.agent.clone(),
        cwd: ordinary_directory(&plan.cwd),
        model: binding.model.clone(),
    };
    let bytes = serde_json::to_vec(&record).map_err(|_| E::ResumeModelUnregistered)?;
    crate::channel::write_private_launch_file(
        &plan.private_state,
        &path(&plan.private_state, &plan.lab_session)?,
        &bytes,
    )
    .map_err(|_| E::ResumeModelUnregistered)
}
