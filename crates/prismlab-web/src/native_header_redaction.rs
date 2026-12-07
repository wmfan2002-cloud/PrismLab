//! Capture a launch's exact native read, plus its current managed attribution.
use crate::agents::AgentDirectory;
use prismlab_collaboration::{ChannelAttribution, ChannelContext, CollaborationError as E};
use prismlab_host::agent_config::{ConfigRuntime, NativeHeaderContext, NativeHeaderSecrets};
use prismlab_host::{NativeHeaderGap, NativeHeaderInputs, NativeHeaderObservation};
use std::path::Path;

pub(super) fn missing_target(
    agents: &AgentDirectory,
    context: &ChannelContext,
) -> Result<Option<NativeHeaderInputs>, E> {
    if context.launch.attribution == ChannelAttribution::LabChannel {
        if context.launch.extra_headers_configured == Some(true) {
            return Err(E::UnsupportedConfiguration);
        }
        if let (Some(service), Some(id), Some(version)) = (
            agents.resources(),
            &context.launch.channel_id,
            context.launch.channel_version,
        ) && service.channels().ok().is_some_and(|channels| {
            channels.iter().any(|channel| {
                channel.id == *id && channel.version == version && !channel.header_masks.is_empty()
            })
        }) {
            return Err(E::UnsupportedConfiguration);
        }
    }
    Ok(Some(NativeHeaderInputs {
        secrets: vec![],
        observation: NativeHeaderObservation::new(vec![NativeHeaderGap::UnsupportedFormat]),
        pending: None,
    }))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn capture(
    agents: &AgentDirectory,
    context: &ChannelContext,
    runtime: ConfigRuntime,
    target: &Path,
    secondary: Option<&Path>,
    working_directory: &Path,
    model: Option<&str>,
    provider: Option<&str>,
) -> Result<Option<NativeHeaderInputs>, E> {
    let scope = NativeHeaderContext {
        runtime,
        target_path: target,
        secondary_path: secondary,
        model,
        provider,
        profile: None,
    };
    // A newly managed nonempty-header launch must establish scope, targets and
    // applied attribution before any native source read. That locked reader
    // captures the actual document; a saved channel value is no substitute.
    let mut attribution_unread = false;
    let mut managed = false;
    if context.launch.attribution == ChannelAttribution::LabChannel
        && context.launch.extra_headers_configured != Some(false)
    {
        match managed_capture(agents, context, scope)? {
            (Some(_), _) => managed = true,
            (None, unread) => attribution_unread = unread,
        }
    }
    // Released, PrivateProfile and native launches keep their existing start
    // contract. The observer uses the established no-link source rules; read
    // refusal is a safe gap, never an alternate read or an invented absence.
    let selection_known =
        runtime != ConfigRuntime::Codex || context.resume_native.is_none() || provider.is_some();
    let mut inputs =
        NativeHeaderInputs::from_native_sources(scope, selection_known, working_directory);
    if managed {
        // Project-layer observation does not weaken the managed global source
        // requirement. Recheck its exact applied read after the layer I/O, at
        // the spawn boundary; project gaps remain independent and unresolved.
        let (secrets, _) = managed_capture(agents, context, scope)?;
        inputs.secrets.push(secrets.ok_or(E::ConfigurationChanged)?);
    }
    if attribution_unread {
        inputs.observation.gaps.push(NativeHeaderGap::Unread);
        inputs.observation.gaps.sort();
        inputs.observation.gaps.dedup();
        inputs.observation.initial_gaps = inputs.observation.gaps.clone();
    }
    Ok(Some(inputs))
}

fn managed_capture(
    agents: &AgentDirectory,
    context: &ChannelContext,
    scope: NativeHeaderContext<'_>,
) -> Result<(Option<NativeHeaderSecrets>, bool), E> {
    let required = context.launch.extra_headers_configured == Some(true);
    let (Some(id), Some(version)) = (&context.launch.channel_id, context.launch.channel_version)
    else {
        if required {
            return Err(E::ConfigurationChanged);
        }
        return Ok((None, true));
    };
    let channel_read = (|| {
        let service = agents.resources().ok_or(E::ConfigurationChanged)?;
        let channel = service
            .channels()
            .map_err(|_| E::ConfigurationChanged)?
            .into_iter()
            .find(|channel| channel.id == *id && channel.version == version)
            .ok_or(E::ConfigurationChanged)?;
        Ok::<_, E>((service, channel))
    })();
    let (service, channel) = match channel_read {
        Ok(value) => value,
        Err(error) if required => return Err(error),
        Err(_) => {
            return Ok((None, true));
        }
    };
    // Older channel usage has no new prerequisite. This capture protects the
    // explicit-header capability at its actual native spawn boundary.
    if channel.header_masks.is_empty() {
        if required {
            return Err(E::ConfigurationChanged);
        }
        return Ok((None, false));
    }
    let secrets = service
        .applied_header_secrets(scope, id, version)
        .map_err(|_| E::ConfigurationChanged)?;
    if !secrets.matches_context(scope)
        || !secrets.matches_applied_channel(id, version)
        || !secrets.is_complete()
    {
        return Err(E::UnsupportedConfiguration);
    }
    Ok((Some(secrets), false))
}
