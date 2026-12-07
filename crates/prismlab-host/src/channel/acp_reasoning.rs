//! Thought-level options use ACP's own selector and values, independently of permission modes.
use serde_json::Value;

use super::valid_identifier;
use crate::{NativeReasoningChoice, NativeReasoningOptions};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ReasoningOption {
    pub id: String,
    pub current: String,
    pub options: Vec<NativeReasoningChoice>,
}

impl ReasoningOption {
    pub fn snapshot(&self, model: Option<String>) -> NativeReasoningOptions {
        NativeReasoningOptions {
            model,
            current: Some(self.current.clone()),
            options: self.options.clone(),
            selectable: !self.options.is_empty(),
        }
    }
}

pub(super) fn option(result: &Value) -> Result<ReasoningOption, &'static str> {
    let options = result["configOptions"]
        .as_array()
        .ok_or("acp_reasoning_not_advertised")?;
    let mut candidates: Vec<_> = options
        .iter()
        // Mistral Vibe 3.1 advertises category "thinking"; some ACP peers advertise "reasoning"
        // or boolean thinking toggles.
        .filter(|option| {
            matches!(
                option["category"].as_str(),
                Some("thought_level" | "reasoning" | "thinking")
            ) && matches!(option["type"].as_str(), Some("select" | "boolean"))
        })
        .collect();
    if candidates.is_empty() {
        candidates = options
            .iter()
            .filter(|option| {
                option["category"].is_null()
                    && matches!(option["type"].as_str(), Some("select" | "boolean"))
                    && option["id"].as_str().is_some_and(|id| {
                        matches!(
                            id,
                            "thought_level"
                                | "thinking_level"
                                | "thinking"
                                | "thinkingEffort"
                                | "reasoning_effort"
                                | "reasoningEffort"
                                | "thought"
                                | "effort"
                        )
                    })
            })
            .collect();
    }
    let selected = match candidates.as_slice() {
        [] => return Err("acp_reasoning_not_advertised"),
        [selected] => *selected,
        _ => return Err("acp_reasoning_configuration_invalid"),
    };
    let id = selected["id"]
        .as_str()
        .filter(|value| valid_identifier(value))
        .ok_or("acp_reasoning_configuration_invalid")?;
    if selected["type"] == "boolean" {
        let raw_current = selected
            .get("currentValue")
            .filter(|value| !value.is_null())
            .or_else(|| {
                selected
                    .get("defaultValue")
                    .filter(|value| !value.is_null())
            })
            .ok_or("acp_reasoning_configuration_invalid")?;
        let (current, choices) = match raw_current {
            Value::Bool(flag) => (
                if *flag { "true" } else { "false" }.to_owned(),
                vec![
                    NativeReasoningChoice {
                        value: "false".into(),
                        label: "关闭".into(),
                    },
                    NativeReasoningChoice {
                        value: "true".into(),
                        label: "开启".into(),
                    },
                ],
            ),
            Value::String(text) if matches!(text.as_str(), "true" | "false") => (
                text.clone(),
                vec![
                    NativeReasoningChoice {
                        value: "false".into(),
                        label: "关闭".into(),
                    },
                    NativeReasoningChoice {
                        value: "true".into(),
                        label: "开启".into(),
                    },
                ],
            ),
            Value::String(text) if matches!(text.as_str(), "on" | "off") => (
                text.clone(),
                vec![
                    NativeReasoningChoice {
                        value: "off".into(),
                        label: "关闭".into(),
                    },
                    NativeReasoningChoice {
                        value: "on".into(),
                        label: "开启".into(),
                    },
                ],
            ),
            _ => return Err("acp_reasoning_configuration_invalid"),
        };
        return Ok(ReasoningOption {
            id: id.to_owned(),
            current,
            options: choices,
        });
    }
    let current = selected["currentValue"]
        .as_str()
        .or_else(|| selected["defaultValue"].as_str())
        .filter(|value| prismlab_runtime::reasoning::valid_dynamic_effort(value))
        .ok_or("acp_reasoning_configuration_invalid")?;
    if selected["type"] != "select" {
        return Err("acp_reasoning_not_advertised");
    }
    let values = selected["options"]
        .as_array()
        .ok_or("acp_reasoning_configuration_invalid")?;
    if values.len() > 128 {
        return Err("acp_reasoning_configuration_invalid");
    }
    let mut choices = Vec::new();
    for value in values {
        if let Some(group) = value["options"].as_array() {
            if group.len() > 128 {
                return Err("acp_reasoning_configuration_invalid");
            }
            for item in group {
                add_choice(&mut choices, item)?;
            }
        } else {
            add_choice(&mut choices, value)?;
        }
    }
    if choices.is_empty() {
        return Err("acp_reasoning_not_advertised");
    }
    Ok(ReasoningOption {
        id: id.to_owned(),
        current: current.to_owned(),
        options: choices,
    })
}

fn add_choice(choices: &mut Vec<NativeReasoningChoice>, item: &Value) -> Result<(), &'static str> {
    let value = item["value"]
        .as_str()
        .filter(|value| prismlab_runtime::reasoning::valid_dynamic_effort(value))
        .ok_or("acp_reasoning_configuration_invalid")?;
    if choices.iter().any(|choice| choice.value == value) {
        return Ok(());
    }
    if choices.len() >= 128 {
        return Err("acp_reasoning_configuration_invalid");
    }
    let label = item["name"]
        .as_str()
        .filter(|label| {
            !label.is_empty() && label.len() <= 256 && !label.chars().any(char::is_control)
        })
        .unwrap_or(if value.is_empty() { "默认" } else { value });
    choices.push(NativeReasoningChoice {
        value: value.to_owned(),
        label: label.to_owned(),
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_reasoning_category_boolean_toggles_and_extended_ids() {
        let reasoning_cat = json!({
            "configOptions": [{
                "id": "effort",
                "category": "reasoning",
                "type": "select",
                "currentValue": "high",
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "high", "name": "High"}
                ]
            }]
        });
        let parsed = option(&reasoning_cat).unwrap();
        assert_eq!(parsed.id, "effort");
        assert_eq!(parsed.current, "high");
        assert_eq!(parsed.options.len(), 2);

        let bool_toggle = json!({
            "configOptions": [{
                "id": "thinking",
                "category": "thinking",
                "type": "boolean",
                "currentValue": true
            }]
        });
        let parsed_bool = option(&bool_toggle).unwrap();
        assert_eq!(parsed_bool.id, "thinking");
        assert_eq!(parsed_bool.current, "true");
        assert_eq!(parsed_bool.options.len(), 2);
        assert_eq!(parsed_bool.options[0].value, "false");
        assert_eq!(parsed_bool.options[1].value, "true");

        for id in ["reasoningEffort", "thought"] {
            let null_cat = json!({
                "configOptions": [{
                    "id": id,
                    "type": "select",
                    "currentValue": "medium",
                    "options": [{"value": "low"}, {"value": "medium"}]
                }]
            });
            let parsed_id = option(&null_cat).unwrap();
            assert_eq!(parsed_id.id, id);
            assert_eq!(parsed_id.current, "medium");
        }
    }
}
