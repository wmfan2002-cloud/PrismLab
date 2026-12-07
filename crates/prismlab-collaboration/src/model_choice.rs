//! The coordinator's per-task choice of model and thinking level.
//!
//! Off by default: every Run uses its member's own model and thinking level.
//! The user may tick, per member, some of its models or "every configured
//! model" (`ModelChoice`); the coordinator may then name a model from that set
//! and a thinking level the member's runtime applies, for one Run
//! (`lab_dispatch`, `lab_continue_task`). Lab checks the names against the set
//! before anything is created and refuses anything outside it. The accepted
//! choice is kept per Run (`RunModel`) and applied to every launch and resume
//! of that Run's session (`worker_configuration`); the instance itself and the
//! member's other Runs are unchanged. Tasks configured by a plan step or a
//! task-type rule keep the model those fix.

use crate::{CollaborationError as E, *};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// At most this many models are kept in one member's set.
const MAX_TICKED: usize = 200;
/// At most this many models of one member are listed in the coordinator's
/// roster; Lab still accepts every model of the set.
const ROSTER_MODELS: usize = 30;

/// The models of one member the user lets the coordinator choose from for
/// each task. Absent: off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChoice {
    /// Every model the member's own configuration offers, read when the
    /// coordinator names one, so a model added there later is included.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_configured: bool,
    /// The exact model IDs the user ticked (besides `all_configured`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

impl ModelChoice {
    /// Valid, without repeats; `None` when nothing is chosen (off).
    fn normalized(self) -> Result<Option<Self>, E> {
        let mut models: Vec<String> = Vec::new();
        for model in self.models {
            if !valid_model(&model) {
                return Err(E::InvalidInput);
            }
            if !models.contains(&model) {
                models.push(model);
            }
        }
        if models.len() > MAX_TICKED {
            return Err(E::InvalidInput);
        }
        Ok((self.all_configured || !models.is_empty()).then_some(Self {
            all_configured: self.all_configured,
            models,
        }))
    }
}

/// The model and thinking level the coordinator chose for one Run within
/// the user's set; an absent field keeps the member's own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

impl RunModel {
    /// The instance a launch of this Run uses.
    pub(crate) fn apply(&self, instance: &mut AgentInstance) {
        if let Some(model) = &self.model {
            instance.model = Some(model.clone());
        }
        if let Some(effort) = &self.reasoning_effort {
            instance.reasoning_effort = Some(effort.clone());
            instance.reasoning_native_reset = false;
        }
    }

    /// A line for an approval request or a dispatch answer.
    pub(crate) fn describe(&self) -> String {
        let mut parts = vec![];
        if let Some(model) = &self.model {
            parts.push(format!("模型 {model}"));
        }
        if let Some(effort) = &self.reasoning_effort {
            parts.push(format!("思考 {effort}"));
        }
        format!("本次运行：{}", parts.join(" · "))
    }
}

/// What the launch of a Run of one instance can take in place of the
/// instance's own model and thinking level, as the host reads it from the
/// Agent's catalog entry and its local configuration (no process, no model
/// request).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelOffer {
    /// The launch passes a model named for the Run (command line or ACP
    /// session option).
    pub model: bool,
    /// The launch passes a thinking level named for the Run.
    pub thinking: bool,
    /// The default model the instance's own configuration or native menu
    /// names when the instance carries no explicit override.
    pub default_model: Option<String>,
    /// The models the instance's own configuration offers: what "every
    /// configured model" means.
    pub models: Vec<OfferedModel>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OfferedModel {
    pub id: String,
    /// Underlying API/wire model identifier when the local config key differs
    /// from the runtime-reported model name (e.g. Kimi `[models.<key>]`).
    pub wire_model: Option<String>,
    /// Native/local metadata only. Unknown context size remains `None`.
    pub context_tokens: Option<u64>,
    /// The thinking levels its metadata lists as selectable (`Some(empty)`:
    /// none); `None`: its metadata does not say.
    pub thinking: Option<Vec<String>>,
}

/// One member's choice as the roster shows it. In the coordinator's roster
/// (`coordinator_team`) it also names what the coordinator may pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MemberModelChoice {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub all_configured: bool,
    /// The models the coordinator may name: those the user ticked, and with
    /// `all_configured` (coordinator's roster) the configured ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    /// Models of the set not listed, to keep the roster short.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more_models: Option<usize>,
    /// Thinking levels it may name, where known (coordinator's roster).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub thinking_levels: Vec<String>,
    /// Its runtime does not take a model named per Run (coordinator's roster).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub model_fixed: bool,
    /// Its runtime does not take a thinking level named per Run.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub thinking_fixed: bool,
}

fn valid_model(model: &str) -> bool {
    !model.trim().is_empty() && model.len() <= 512 && !model.chars().any(char::is_control)
}

pub(crate) fn model_matches_offer(observed: &str, target: &str, offer: &ModelOffer) -> bool {
    if observed == target {
        return true;
    }
    if offer
        .models
        .iter()
        .any(|item| item.id == target && item.wire_model.as_deref() == Some(observed))
    {
        return true;
    }
    let mut matches = offer
        .models
        .iter()
        .filter(|item| item.wire_model.as_deref() == Some(target));
    matches
        .next()
        .is_some_and(|item| matches.next().is_none() && item.id == observed)
}

impl ProjectController {
    pub(crate) fn model_offer_for(&self, instance: &AgentInstance) -> ModelOffer {
        let mut offer = self.factory.model_offer(instance, &self.registration);
        if let Some(menu) = self.instance_native_model_options(instance) {
            if offer.default_model.is_none() {
                offer.default_model = menu.current.clone();
            }
            // The native menu supplies the configured model IDs. Whether a
            // model can be applied per launch still comes from the factory.
            for model in menu.options {
                if !offer.models.iter().any(|existing| existing.id == model.id) {
                    offer.models.push(OfferedModel {
                        id: model.id,
                        wire_model: None,
                        context_tokens: None,
                        thinking: None,
                    });
                }
            }
        }
        if offer.thinking
            && let Some(options) = self.instance_reasoning_options(instance)
        {
            for model in &mut offer.models {
                if model.thinking.is_none() && options.model.as_deref() == Some(model.id.as_str()) {
                    model.thinking = Some(
                        options
                            .options
                            .iter()
                            .map(|choice| choice.value.clone())
                            .collect(),
                    );
                }
            }
        }
        offer
    }

    pub(crate) fn context_window_tokens(
        &self,
        instance_id: &str,
        model: Option<&str>,
    ) -> Option<u64> {
        let state = self.state().ok()?;
        let instance = state.instances.get(instance_id)?;
        let offer = self.model_offer_for(instance);
        let model = model
            .or(instance.model.as_deref())
            .or(offer.default_model.as_deref())?;
        if let Some(tokens) = offer
            .models
            .iter()
            .find(|item| item.id == model)
            .and_then(|item| item.context_tokens)
        {
            return Some(tokens);
        }
        let mut matched: Option<u64> = None;
        for item in offer
            .models
            .iter()
            .filter(|item| item.wire_model.as_deref() == Some(model))
        {
            let tokens = item.context_tokens?;
            if let Some(previous) = matched {
                if previous != tokens {
                    return None;
                }
            } else {
                matched = Some(tokens);
            }
        }
        matched
    }
    /// Sets the models of `instance` the coordinator may choose from per task;
    /// `None`, or a choice naming nothing, turns it off. Runs already started
    /// keep what was chosen for them.
    pub fn set_model_choice(
        &mut self,
        command: &str,
        instance: &str,
        choice: Option<ModelChoice>,
    ) -> Result<(), E> {
        let choice = match choice {
            Some(choice) => choice.normalized()?,
            None => None,
        };
        if !self.state()?.instances.contains_key(instance) {
            return Err(E::NotFound);
        }
        self.conversation.decide(
            command,
            None,
            &("model_choice", instance, &choice),
            |state| {
                if !state.instances.contains_key(instance) {
                    return Err(E::NotFound);
                }
                match choice.clone() {
                    Some(choice) => {
                        state.model_choices.insert(instance.into(), choice);
                    }
                    None => {
                        state.model_choices.remove(instance);
                    }
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    /// The stored choice of one member, for the roster.
    pub(crate) fn member_model_choice(
        &self,
        state: &LabState,
        instance: &str,
    ) -> Option<MemberModelChoice> {
        state
            .model_choices
            .get(instance)
            .map(|choice| MemberModelChoice {
                all_configured: choice.all_configured,
                models: choice.models.clone(),
                ..MemberModelChoice::default()
            })
    }

    /// The roster a coordinator reads (turn input and `lab_team`): each
    /// member's choice also names the configured models and thinking levels
    /// it may pass, read from local files only.
    pub(crate) fn coordinator_team(&self) -> Result<Team, E> {
        let mut team = self.team()?;
        if team
            .members
            .iter()
            .all(|member| member.model_choice.is_none())
        {
            return Ok(team);
        }
        let state = self.state()?;
        for member in &mut team.members {
            let (Some(view), Some(instance)) = (
                member.model_choice.as_mut(),
                state.instances.get(&member.instance_id),
            ) else {
                continue;
            };
            let offer = self.model_offer_for(instance);
            let mut models = view.models.clone();
            if view.all_configured {
                for item in &offer.models {
                    if !models.contains(&item.id) {
                        models.push(item.id.clone());
                    }
                }
            }
            view.model_fixed = !offer.model;
            view.thinking_fixed = !offer.thinking;
            if offer.thinking {
                let mut levels: Vec<String> = vec![];
                for item in offer.models.iter().filter(|item| models.contains(&item.id)) {
                    for level in item.thinking.iter().flatten() {
                        if !levels.contains(level) {
                            levels.push(level.clone());
                        }
                    }
                }
                if levels.is_empty() {
                    levels =
                        prismlab_runtime::reasoning::reasoning_efforts(instance.runtime.as_str())
                            .iter()
                            .map(|level| (*level).to_owned())
                            .collect();
                }
                view.thinking_levels = levels;
            }
            if !offer.model {
                // Only a thinking level can be chosen for this member.
                models.clear();
            }
            if models.len() > ROSTER_MODELS {
                view.more_models = Some(models.len() - ROSTER_MODELS);
                models.truncate(ROSTER_MODELS);
            }
            view.models = models;
        }
        Ok(team)
    }

    /// Checks a model and thinking level the coordinator named for a Run of
    /// `instance` against the user's set and what the runtime applies.
    /// `None`: nothing differs from the member's own configuration.
    pub(crate) fn choose_run_model(
        &self,
        state: &LabState,
        instance: &str,
        model: Option<&str>,
        thinking: Option<&str>,
    ) -> Result<Option<RunModel>, E> {
        if model.is_none() && thinking.is_none() {
            return Ok(None);
        }
        let choice = state
            .model_choices
            .get(instance)
            .ok_or(E::ModelChoiceRefused)?;
        let current = state.instances.get(instance).ok_or(E::NotFound)?;
        let offer = self.model_offer_for(current);
        // Naming the member's own model or level is no choice at all.
        let model = model.filter(|model| current.model.as_deref() != Some(*model));
        let thinking = thinking.filter(|level| current.reasoning_effort.as_deref() != Some(*level));
        if let Some(model) = model {
            let in_set = choice.models.iter().any(|ticked| ticked == model)
                || (choice.all_configured && offer.models.iter().any(|item| item.id == model));
            if !offer.model || !valid_model(model) || !in_set {
                return Err(E::ModelChoiceRefused);
            }
        }
        if thinking.is_some() && !offer.thinking {
            return Err(E::ModelChoiceRefused);
        }
        if model.is_none() && thinking.is_none() {
            return Ok(None);
        }
        // The level the Run would use must be one its model lists where the
        // model's metadata says, otherwise one of the runtime's own levels: a
        // named level always (a runtime whose levels belong to the model, such
        // as an ACP Agent, needs that metadata), the member's own level when a
        // model that lists selectable levels replaces its own.
        let target = model.or(current.model.as_deref());
        let listed = target
            .and_then(|target| offer.models.iter().find(|item| item.id == target))
            .and_then(|item| item.thinking.as_ref());
        let known = |level: &str| match listed {
            Some(levels) => levels.iter().any(|listed| listed == level),
            None => prismlab_runtime::reasoning::reasoning_efforts(current.runtime.as_str())
                .contains(&level),
        };
        let unfit = match thinking {
            Some(level) => !known(level),
            None => {
                model.is_some()
                    && listed.is_some()
                    && current
                        .reasoning_effort
                        .as_deref()
                        .is_some_and(|own| !known(own))
            }
        };
        if unfit {
            return Err(E::ModelChoiceRefused);
        }
        Ok(Some(RunModel {
            model: model.map(str::to_owned),
            reasoning_effort: thinking.map(str::to_owned),
        }))
    }

    /// Keeps the choice of a dispatch payload (`model_choice`) for its Run
    /// before the Run exists, so every launch of it uses the choice. A task a
    /// plan step or a task-type rule configures keeps their model.
    pub(crate) fn record_run_model(
        &mut self,
        call: &str,
        run: &str,
        payload: &Value,
        configured: bool,
    ) -> Result<(), E> {
        if payload["model_choice"].is_null() {
            return Ok(());
        }
        if configured {
            return Err(E::ModelChoiceRefused);
        }
        let chosen: RunModel =
            serde_json::from_value(payload["model_choice"].clone()).map_err(|_| E::CorruptStore)?;
        self.conversation.decide(
            &format!("{call}-run-model"),
            None,
            &(run, &chosen),
            |state| {
                state.run_models.insert(run.into(), chosen.clone());
                Ok(())
            },
        )?;
        Ok(())
    }
}
