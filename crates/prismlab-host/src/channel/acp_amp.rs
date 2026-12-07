//! Amp bridge options that must be confirmed before a prompt can be sent.
//! Source: amp-acp 0.12.0, commit 1bcecb1407ee6ceb41c6c9e0b118f2e648672b64.
use serde_json::Value;

pub(super) const OPTIONS: [(&str, &str); 2] =
    [("execution-environment", "local"), ("permission", "bypass")];

/// Retain only the two reviewed selectors, never arbitrary native metadata.
pub(super) fn values(result: &Value) -> Option<[String; 2]> {
    let options = result["configOptions"].as_array()?;
    let mut current = [String::new(), String::new()];
    for (index, (id, expected)) in OPTIONS.iter().enumerate() {
        let mut matches = options.iter().filter(|option| option["id"] == *id);
        let option = matches.next()?;
        if matches.next().is_some() || option["type"] != "select" {
            return None;
        }
        let value = option["currentValue"].as_str()?;
        let choices = option["options"].as_array()?;
        if !choices.iter().any(|choice| choice["value"] == value)
            || !choices.iter().any(|choice| choice["value"] == *expected)
        {
            return None;
        }
        current[index] = value.to_owned();
    }
    Some(current)
}

pub(super) fn confirmed(result: &Value) -> bool {
    values(result).is_some_and(|values| {
        values
            .iter()
            .zip(OPTIONS)
            .all(|(value, (_, expected))| value == expected)
    })
}
