use super::option;
use serde_json::json;

#[test]
fn model_selector_uses_exact_values_and_accepts_missing_category_with_standard_id() {
    let state = json!({"configOptions":[{
        "id":"model", "name":"Model", "type":"select", "currentValue":"provider/original",
        "options":[{"group":"provider","name":"Provider","options":[
            {"value":"provider/chosen","name":"Friendly model name"}
        ]}]
    }]});
    let selected = option(&state, "provider/chosen").unwrap();
    assert_eq!(selected.id, "model");
    assert_eq!(selected.current, "provider/original");
    assert!(selected.requested_available);
    assert!(
        !option(&state, "Friendly model name")
            .unwrap()
            .requested_available
    );
    assert!(
        !option(&state, "provider/chosen ")
            .unwrap()
            .requested_available
    );
}

#[test]
fn unsupported_or_malformed_model_configuration_is_not_guessed_from_descriptions() {
    for (state, diagnostic) in [
        (
            json!({"models":{"currentModelId":"original","availableModels":[{"modelId":"chosen"}]}}),
            "acp_model_selection_unsupported",
        ),
        (
            json!({"configOptions":[{"id":"unknown","name":"Model","type":"select"}]}),
            "acp_model_selection_unsupported",
        ),
        (
            json!({"configOptions":[{"id":"model","type":"boolean","currentValue":"original"}]}),
            "acp_model_selection_unsupported",
        ),
        (
            json!({"configOptions":[{"id":"model","type":"select","currentValue":"original"}]}),
            "acp_model_configuration_invalid",
        ),
        (
            json!({"configOptions":[{"id":"broken\nidentifier","category":"model","type":"select","currentValue":"original","options":[]}]}),
            "acp_model_configuration_invalid",
        ),
    ] {
        assert_eq!(option(&state, "chosen").err(), Some(diagnostic));
    }
}

#[test]
fn dsh_json_tuple_model_values_match_provider_slash_model_requests() {
    let state = json!({"configOptions":[{
        "id":"model", "name":"Model", "category":"model", "type":"select",
        "currentValue":"[\"magpie\",\"auto/deepseek-v4.1-flash\"]",
        "options":[
            {"group":"prismlab","name":"PrismLab","options":[
                {"value":"[\"prismlab\",\"deepseek-chat\"]","name":"DeepSeek Chat"}
            ]}
        ]
    }]});
    let slash = option(&state, "prismlab/deepseek-chat").unwrap();
    assert!(slash.requested_available);
    assert_eq!(
        slash.requested_value.as_deref(),
        Some("[\"prismlab\",\"deepseek-chat\"]")
    );
    let exact = option(&state, "[\"prismlab\",\"deepseek-chat\"]").unwrap();
    assert!(exact.requested_available);
    assert_eq!(
        exact.requested_value.as_deref(),
        Some("[\"prismlab\",\"deepseek-chat\"]")
    );
    assert!(
        !option(&state, "prismlab/missing")
            .unwrap()
            .requested_available
    );
}
