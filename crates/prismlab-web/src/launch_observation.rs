//! Launch facts of a native instance (CONFIG DESIGN §6.2) and the explicit
//! Codex provider/model of a cold resume on an applied Lab channel (§6.3).
//!
//! A channel is attributed only to an instance using the user configuration
//! that Lab wrote, while that file
//! carries the channel without drift at its saved version. Everything else is
//! recorded as the native configuration outside Lab channels, or unknown, with
//! its reason; nothing is guessed. Only identifiers, labels and the endpoint
//! host leave the channel store: never a URL, key or configuration value.

use prismlab_collaboration::{
    AgentInstance, ChannelAttribution, ChannelContext, LaunchObservation,
};
use prismlab_host::{
    NativeProfileSource, NativeRuntime,
    agent_config::{ApiProtocol, AppliedChannelFacts, AppliedChannelState},
};

use crate::{
    agents::AgentDirectory,
    native::{catalog_authorization, profile_choice, reads_user_config_in, runtime},
};

/// The launch facts of the next start of `instance`; `resume` is a cold
/// resume of its registered native session.
pub(crate) fn observe(
    agents: &AgentDirectory,
    instance: &AgentInstance,
    resume: bool,
) -> LaunchObservation {
    observe_in(agents, instance, resume, None)
}

pub(crate) fn observe_in(
    agents: &AgentDirectory,
    instance: &AgentInstance,
    resume: bool,
    workspace: Option<&std::path::Path>,
) -> LaunchObservation {
    let base = LaunchObservation {
        requested_model: instance.model.clone(),
        requested_effort: instance.reasoning_effort.clone(),
        ..LaunchObservation::default()
    };
    let Some(native) = runtime(&instance.runtime) else {
        let base = LaunchObservation {
            source_kind: "catalog".into(),
            ..base
        };
        if catalog_authorization(instance)
            .is_none_or(|choice| choice.agent != instance.runtime.as_str())
        {
            return base;
        }
        let Some(config_runtime) =
            crate::agent_config::additional_config_targets(&agents.environment())
                .into_keys()
                .find(|runtime| runtime.id() == instance.runtime.as_str())
        else {
            return base;
        };
        let attribution = match agents
            .channels()
            .state_for_model(config_runtime, instance.model.as_deref())
        {
            None | Some(AppliedChannelState::Pending) => ChannelAttribution::Unavailable,
            Some(AppliedChannelState::Unmanaged) => ChannelAttribution::NoLabChannel,
            Some(AppliedChannelState::Drifted) => ChannelAttribution::Drifted,
            Some(AppliedChannelState::ChannelChanged) => ChannelAttribution::ChannelChanged,
            Some(AppliedChannelState::Active(facts))
                if reads_user_config_in(
                    &agents.environment(),
                    instance,
                    &facts.target_path,
                    workspace,
                ) =>
            {
                // Droid can lock a custom-model definition in remote org or
                // plugin layers. A matching user file/model ID alone does not
                // establish the endpoint actually used by its native session.
                if config_runtime == prismlab_host::agent_config::ConfigRuntime::Droid {
                    return LaunchObservation {
                        attribution: ChannelAttribution::Unknown,
                        ..base
                    };
                }
                return lab_channel(agents, base, facts, None, resume, instance);
            }
            Some(AppliedChannelState::Active(_)) => ChannelAttribution::NoLabChannel,
        };
        return LaunchObservation {
            attribution,
            ..base
        };
    };
    let Some(choice) = profile_choice(instance) else {
        return base;
    };
    let base = LaunchObservation {
        source_kind: source_kind(&choice.selection.source).into(),
        ..base
    };
    if choice.selection.runtime != native {
        return base;
    }
    if choice.selection.source != NativeProfileSource::DirectLocal {
        return LaunchObservation {
            attribution: ChannelAttribution::PrivateProfile,
            ..base
        };
    }
    let attribution = match agents.channels().state(native) {
        None | Some(AppliedChannelState::Pending) => ChannelAttribution::Unavailable,
        Some(AppliedChannelState::Unmanaged) => ChannelAttribution::NoLabChannel,
        Some(AppliedChannelState::Drifted) => ChannelAttribution::Drifted,
        Some(AppliedChannelState::ChannelChanged) => ChannelAttribution::ChannelChanged,
        Some(AppliedChannelState::Active(facts))
            if reads_user_config_in(
                &agents.environment(),
                instance,
                &facts.target_path,
                workspace,
            ) =>
        {
            return lab_channel(agents, base, facts, Some(native), resume, instance);
        }
        // The channel was written to a file this instance does not read.
        Some(AppliedChannelState::Active(_)) => ChannelAttribution::NoLabChannel,
    };
    LaunchObservation {
        attribution,
        ..base
    }
}

fn lab_channel(
    agents: &AgentDirectory,
    base: LaunchObservation,
    facts: AppliedChannelFacts,
    native: Option<NativeRuntime>,
    resume: bool,
    instance: &AgentInstance,
) -> LaunchObservation {
    // A cold Codex resume restores the thread's stored provider/model unless
    // the request names one: name the applied channel's provider and the
    // approved model (the instance's or frozen task's own, else the channel's).
    let explicit = native == Some(NativeRuntime::Codex) && resume && facts.model_provider.is_some();
    let extra_headers_configured = agents
        .resources()
        .and_then(|service| service.channels().ok())
        .and_then(|channels| {
            channels.into_iter().find(|channel| {
                channel.id == facts.channel_id && channel.version == facts.channel_version
            })
        })
        .map(|channel| !channel.header_masks.is_empty());
    LaunchObservation {
        attribution: ChannelAttribution::LabChannel,
        channel_id: Some(facts.channel_id),
        channel_version: Some(facts.channel_version),
        channel_label: Some(facts.name),
        provider_label: Some(facts.provider_label),
        protocol: Some(protocol_name(facts.protocol).into()),
        base_host: facts.base_host,
        requested_model: if explicit {
            instance.model.clone().or_else(|| facts.model.clone())
        } else {
            instance.model.clone()
        },
        requested_provider: if explicit { facts.model_provider } else { None },
        channel_model: facts.model,
        extra_headers_configured,
        ..base
    }
}

/// The model and Codex provider a Claude/Codex launch passes: the recorded
/// explicit provider/model only for a Codex cold resume attributed to a Lab
/// channel; otherwise the instance's own model and no provider, as before.
pub(crate) fn launch_model(
    native: NativeRuntime,
    context: &ChannelContext,
) -> (Option<String>, Option<String>) {
    let launch = &context.launch;
    if native == NativeRuntime::Codex
        && context.resume_native.is_some()
        && launch.attribution == ChannelAttribution::LabChannel
        && launch.requested_provider.is_some()
    {
        (
            launch.requested_model.clone(),
            launch.requested_provider.clone(),
        )
    } else {
        (context.instance.model.clone(), None)
    }
}

fn source_kind(source: &NativeProfileSource) -> &'static str {
    match source {
        NativeProfileSource::DirectLocal => "direct_local",
        NativeProfileSource::CopyLocal { .. } => "copy_local",
        NativeProfileSource::PrivateLogin => "private_login",
        NativeProfileSource::EnvironmentOnly => "environment_only",
    }
}

fn protocol_name(protocol: ApiProtocol) -> &'static str {
    match protocol {
        ApiProtocol::AnthropicMessages => "anthropic-messages",
        ApiProtocol::OpenaiResponses => "openai-responses",
        ApiProtocol::OpenaiChat => "openai-chat",
    }
}

#[cfg(test)]
#[path = "tests/launch_observation.rs"]
mod tests;
