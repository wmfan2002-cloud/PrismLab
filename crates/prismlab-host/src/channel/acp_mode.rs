//! Native mode selectors. Only a catalog-evidenced launch request uses the
//! setter; observing a menu never grants Lab a Fine-mode approval capability.

use super::valid_identifier;
use crate::{NativeModeMenuSource, NativeModeOptions, NativeModelMenuChoice};
use serde_json::Value;

#[derive(Clone)]
pub(super) struct ModeOption {
    pub config_id: Option<String>,
    pub current: String,
    pub available: bool,
}

fn configured_mode(result: &Value) -> Result<Option<&Value>, &'static str> {
    if let Some(options) = result["configOptions"].as_array() {
        let mut modes = options
            .iter()
            .filter(|option| option["id"] == "mode" || option["category"] == "mode");
        let mode = modes.next();
        if modes.next().is_some() {
            return Err("acp_mode_configuration_invalid");
        }
        Ok(mode)
    } else {
        Ok(None)
    }
}

pub(super) fn menu(result: &Value) -> Option<NativeModeOptions> {
    let configured = configured_mode(result).ok()?;
    let (current, values, source, config) = match configured {
        Some(mode) if mode["type"] == "select" => (
            &mode["currentValue"],
            &mode["options"],
            NativeModeMenuSource::ConfigOptions,
            true,
        ),
        Some(_) => return None,
        None => (
            &result["modes"]["currentModeId"],
            &result["modes"]["availableModes"],
            NativeModeMenuSource::SessionModes,
            false,
        ),
    };
    let current = current
        .as_str()
        .filter(|value| valid_identifier(value))
        .map(str::to_owned);
    let values = values.as_array().filter(|values| values.len() <= 128)?;
    let mut options = Vec::new();
    for value in values {
        let id = value[if config { "value" } else { "id" }]
            .as_str()
            .filter(|id| valid_identifier(id))?;
        let label = value["name"]
            .as_str()
            .filter(|label| valid_identifier(label))
            .unwrap_or(id);
        if !options
            .iter()
            .any(|choice: &NativeModelMenuChoice| choice.id == id)
        {
            options.push(NativeModelMenuChoice {
                id: id.to_owned(),
                label: label.to_owned(),
            });
        }
    }
    Some(NativeModeOptions {
        current,
        options,
        source,
    })
}

pub(super) fn option(result: &Value, requested: &str) -> Result<ModeOption, &'static str> {
    let configured = configured_mode(result)?;
    let menu = menu(result).ok_or("acp_mode_selection_unsupported")?;
    let current = menu.current.ok_or("acp_mode_configuration_invalid")?;
    if !menu.options.iter().any(|option| option.id == current) {
        return Err("acp_mode_configuration_invalid");
    }
    let config_id = if menu.source == NativeModeMenuSource::ConfigOptions {
        Some(
            configured
                .and_then(|option| option["id"].as_str())
                .filter(|id| valid_identifier(id))
                .ok_or("acp_mode_configuration_invalid")?
                .to_owned(),
        )
    } else {
        None
    };
    Ok(ModeOption {
        config_id,
        current,
        available: menu.options.iter().any(|option| option.id == requested),
    })
}
