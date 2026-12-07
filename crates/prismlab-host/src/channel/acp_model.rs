//! Only the requested model's standard selector is retained; arbitrary configuration stays with the peer.
use serde_json::Value;

use super::valid_identifier;
use crate::{NativeModelMenuChoice, NativeModelMenuSource, NativeModelOptions};

const MAX_MODELS: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Selector {
    ConfigOption,
    SessionModel,
}

#[derive(Clone)]
pub(super) struct ModelOption {
    pub id: String,
    pub current: String,
    pub requested_available: bool,
    pub requested_value: Option<String>,
    pub selector: Selector,
}

pub(super) fn resolve_choice<'a>(
    choices: &'a [NativeModelMenuChoice],
    requested: &str,
) -> Option<&'a str> {
    if let Some(choice) = choices.iter().find(|choice| choice.id == requested) {
        return Some(choice.id.as_str());
    }
    // DeepSeek Harness encodes ACP select option values as JSON tuples `["provider","model"]`,
    // whereas local discovery and channel configs express the route as `provider/model`.
    let (provider, model) = requested.split_once('/')?;
    if provider.is_empty() || model.is_empty() {
        return None;
    }
    let encoded = serde_json::to_string(&[provider, model]).ok()?;
    choices
        .iter()
        .find(|choice| choice.id == encoded)
        .map(|choice| choice.id.as_str())
}

pub(super) fn option(result: &Value, requested: &str) -> Result<ModelOption, &'static str> {
    let options = result["configOptions"]
        .as_array()
        .ok_or("acp_model_selection_unsupported")?;
    let mut selectors = options
        .iter()
        .filter(|option| option["category"] == "model" || option["id"] == "model");
    let option = selectors.next().ok_or("acp_model_selection_unsupported")?;
    if selectors.next().is_some() {
        return Err("acp_model_configuration_invalid");
    }
    let text = |key: &str| option[key].as_str().filter(|value| valid_identifier(value));
    let id = text("id").ok_or("acp_model_configuration_invalid")?;
    let current = text("currentValue")
        .or_else(|| text("defaultValue"))
        .ok_or("acp_model_configuration_invalid")?;
    if option["type"] != "select" {
        return Err("acp_model_selection_unsupported");
    }
    let values = config_choices(&option["options"]).ok_or("acp_model_configuration_invalid")?;
    let resolved = resolve_choice(&values, requested).map(str::to_owned);
    Ok(ModelOption {
        id: id.to_owned(),
        current: current.to_owned(),
        requested_available: resolved.is_some(),
        requested_value: resolved,
        selector: Selector::ConfigOption,
    })
}

/// Config selectors take precedence. The unstable legacy setter is opt-in,
/// and only models actually listed in this session can be requested with it.
pub(super) fn selection(
    result: &Value,
    requested: &str,
    legacy: bool,
) -> Result<ModelOption, &'static str> {
    match option(result, requested) {
        Err("acp_model_selection_unsupported")
            if legacy
                && result.get("models").is_some()
                && !result["configOptions"].as_array().is_some_and(|options| {
                    options
                        .iter()
                        .any(|option| option["category"] == "model" || option["id"] == "model")
                }) =>
        {
            let models = &result["models"];
            let current = models["currentModelId"]
                .as_str()
                .filter(|value| valid_identifier(value))
                .ok_or("acp_model_configuration_invalid")?;
            let menu = legacy_choices(models).ok_or("acp_model_configuration_invalid")?;
            let resolved = resolve_choice(&menu, requested).map(str::to_owned);
            Ok(ModelOption {
                id: "model".into(),
                current: current.into(),
                requested_available: resolved.is_some(),
                requested_value: resolved,
                selector: Selector::SessionModel,
            })
        }
        selected => selected,
    }
}

pub(super) fn menu(result: &Value, legacy: bool) -> Option<NativeModelOptions> {
    if let Some(options) = result["configOptions"].as_array() {
        let mut models = options
            .iter()
            .filter(|option| option["category"] == "model" || option["id"] == "model");
        if let Some(model) = models.next() {
            if models.next().is_some() {
                return None;
            }
            let current = model["currentValue"]
                .as_str()
                .or_else(|| model["defaultValue"].as_str())
                .filter(|value| valid_identifier(value))
                .map(str::to_owned);
            let choices = if model["type"] == "select" {
                config_choices(&model["options"])?
            } else {
                Vec::new()
            };
            return Some(NativeModelOptions {
                current,
                selectable: model["type"] == "select" && !choices.is_empty(),
                options: choices,
                source: NativeModelMenuSource::ConfigOptions,
            });
        }
    }
    let models = result.get("models")?;
    let choices = legacy_choices(models)?;
    Some(NativeModelOptions {
        current: models["currentModelId"]
            .as_str()
            .filter(|value| valid_identifier(value))
            .map(str::to_owned),
        selectable: legacy && !choices.is_empty(),
        options: choices,
        source: NativeModelMenuSource::SessionModels,
    })
}

fn choice(id: &Value, label: &Value) -> Option<NativeModelMenuChoice> {
    let id = id.as_str().filter(|id| valid_identifier(id))?;
    let label = label
        .as_str()
        .filter(|label| valid_identifier(label))
        .unwrap_or(id);
    Some(NativeModelMenuChoice {
        id: id.to_owned(),
        label: label.to_owned(),
    })
}

fn config_choices(values: &Value) -> Option<Vec<NativeModelMenuChoice>> {
    let values = values
        .as_array()
        .filter(|values| values.len() <= MAX_MODELS)?;
    let mut choices = Vec::new();
    for value in values {
        if let Some(group) = value["options"].as_array() {
            if choices.len().saturating_add(group.len()) > MAX_MODELS {
                return None;
            }
            for item in group {
                let item = choice(&item["value"], &item["name"])?;
                if !choices
                    .iter()
                    .any(|choice: &NativeModelMenuChoice| choice.id == item.id)
                {
                    choices.push(item);
                }
            }
        } else {
            let item = choice(&value["value"], &value["name"])?;
            if !choices
                .iter()
                .any(|choice: &NativeModelMenuChoice| choice.id == item.id)
            {
                choices.push(item);
            }
        }
    }
    Some(choices)
}

fn legacy_choices(models: &Value) -> Option<Vec<NativeModelMenuChoice>> {
    let models = models["availableModels"]
        .as_array()
        .filter(|models| models.len() <= MAX_MODELS)?;
    let mut choices = Vec::new();
    for model in models {
        let item = choice(&model["modelId"], &model["name"])?;
        if !choices
            .iter()
            .any(|choice: &NativeModelMenuChoice| choice.id == item.id)
        {
            choices.push(item);
        }
    }
    Some(choices)
}

#[cfg(test)]
#[path = "../tests/channel_acp_model.rs"]
mod tests;
