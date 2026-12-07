//! Observed native menus, scoped to an instance configuration. A missing menu
//! and a menu whose selector is unavailable remain distinct states.

use crate::{AgentInstance, AgentRuntime, CollaborationError as E, ProjectController};
use prismlab_host::{AcpAgentInfo, NativeModelOptions};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedNativeModelMenu {
    pub runtime: AgentRuntime,
    pub instance_version: u64,
    pub attempt_id: String,
    pub menu: NativeModelOptions,
}

impl ProjectController {
    pub(crate) fn observe_native_menu(&mut self, session: &str) -> Result<(), E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        if !active.confirmed || active.closed || active.failed {
            return Ok(());
        }
        let Some(menu) = active.channel.native_model_options() else {
            return Ok(());
        };
        let instance = active.context.instance.instance_id.clone();
        let observation = ObservedNativeModelMenu {
            runtime: active.context.instance.runtime.clone(),
            instance_version: active.context.instance.version,
            attempt_id: active.context.attempt_id.clone(),
            menu,
        };
        if self.state()?.native_model_menus.get(&instance) == Some(&observation) {
            return Ok(());
        }
        let command = crate::fresh_id("native-model-menu-")?;
        self.conversation
            .decide(&command, None, &(&instance, &observation), |state| {
                state
                    .native_model_menus
                    .insert(instance.clone(), observation.clone());
                Ok(())
            })?;
        Ok(())
    }

    pub fn instance_native_model_options(
        &self,
        instance: &AgentInstance,
    ) -> Option<NativeModelOptions> {
        let mut found: Option<NativeModelOptions> = None;
        for channel in self.channels.values().filter(|channel| {
            !channel.closed
                && !channel.failed
                && channel.confirmed
                && channel.context.instance.instance_id == instance.instance_id
                && channel.context.instance.runtime == instance.runtime
                && channel.context.instance.version == instance.version
        }) {
            let Some(menu) = channel.channel.native_model_options() else {
                continue;
            };
            if let Some(previous) = &mut found {
                if previous.options != menu.options
                    || previous.source != menu.source
                    || previous.selectable != menu.selectable
                {
                    return None;
                }
                if previous.current != menu.current {
                    previous.current = None;
                }
            } else {
                found = Some(menu);
            }
        }
        found.or_else(|| {
            self.state()
                .ok()?
                .native_model_menus
                .get(&instance.instance_id)
                .filter(|saved| {
                    saved.runtime == instance.runtime && saved.instance_version == instance.version
                })
                .map(|saved| {
                    let mut menu = saved.menu.clone();
                    if instance.model.is_some() && menu.current != instance.model {
                        menu.current = None;
                    }
                    menu
                })
        })
    }

    pub fn instance_acp_agent(&self, instance: &AgentInstance) -> Option<AcpAgentInfo> {
        let mut found = None;
        for channel in self.channels.values().filter(|channel| {
            !channel.closed
                && !channel.failed
                && channel.confirmed
                && channel.context.instance.instance_id == instance.instance_id
                && channel.context.instance.runtime == instance.runtime
                && channel.context.instance.version == instance.version
        }) {
            let Some(agent) = channel.channel.acp_agent() else {
                continue;
            };
            if found.as_ref().is_some_and(|previous| previous != &agent) {
                return None;
            }
            found = Some(agent);
        }
        found
    }
}
