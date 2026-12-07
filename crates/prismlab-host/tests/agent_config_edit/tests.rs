use super::*;
use crate::NativeRuntime;

fn path(parts: &[&str]) -> FieldPath {
    parts.iter().map(|part| (*part).into()).collect()
}

fn set(parts: &[&str], value: serde_json::Value) -> FieldEdit {
    FieldEdit {
        path: path(parts),
        value: Some(FieldValue::plain(value)),
        sensitive: false,
    }
}

fn remove(parts: &[&str]) -> FieldEdit {
    FieldEdit {
        path: path(parts),
        value: None,
        sensitive: false,
    }
}

fn parse_json(text: &str) -> NativeDocument {
    NativeDocument::parse(NativeRuntime::Claude, Some(text.as_bytes())).unwrap()
}

fn parse_toml(text: &str) -> NativeDocument {
    NativeDocument::parse(NativeRuntime::Codex, Some(text.as_bytes())).unwrap()
}

fn text(document: &EditedDocument) -> &str {
    std::str::from_utf8(&document.bytes).unwrap()
}

#[test]
fn json_edits_only_selected_values_preserving_order_comments_and_unknown_fields() {
    let input = "{\n  // keep this note\n  \"z\": [1, 2],\n  \"env\": {\n    \"OTHER\": \"keep\",\n    \"ANTHROPIC_API_KEY\": \"old\"\n  },\n  \"a\": { \"nested\": true }\n}\n";
    let document = parse_json(input);
    let edited = document
        .render(
            &[set(
                &["env", "ANTHROPIC_API_KEY"],
                serde_json::json!("synthetic-new-key"),
            )],
            &[],
        )
        .unwrap();
    assert_eq!(
        text(&edited),
        input.replace("\"old\"", "\"synthetic-new-key\"")
    );
    assert!(!edited.empty_without_comments);
    assert_eq!(
        document
            .field(&path(&["env", "OTHER"]))
            .unwrap()
            .unwrap()
            .value,
        serde_json::json!("keep")
    );
}

#[test]
fn json_preserves_bom_and_crlf_and_escapes_new_strings() {
    let input = "\u{feff}{\r\n  \"model\": \"old\",\r\n  \"other\": 1\r\n}\r\n";
    let edited = parse_json(input)
        .render(
            &[set(&["model"], serde_json::json!("quote\"\\newline\n"))],
            &[],
        )
        .unwrap();
    assert!(text(&edited).starts_with('\u{feff}'));
    assert!(text(&edited).contains("\"other\": 1\r\n"));
    assert!(!text(&edited).replace("\r\n", "").contains('\n'));
    assert_eq!(
        NativeDocument::parse(NativeRuntime::Claude, Some(&edited.bytes))
            .unwrap()
            .field(&path(&["model"]))
            .unwrap()
            .unwrap()
            .value,
        serde_json::json!("quote\"\\newline\n")
    );
}

#[test]
fn json_new_document_creates_missing_containers() {
    let document = NativeDocument::parse(NativeRuntime::Claude, None).unwrap();
    assert!(document.field(&path(&["env", "KEY"])).unwrap().is_none());
    let edited = document
        .render(&[set(&["env", "KEY"], serde_json::json!("synthetic"))], &[])
        .unwrap();
    let reparsed = NativeDocument::parse(NativeRuntime::Claude, Some(&edited.bytes)).unwrap();
    assert_eq!(
        reparsed
            .field(&path(&["env", "KEY"]))
            .unwrap()
            .unwrap()
            .value,
        serde_json::json!("synthetic")
    );
    assert!(
        reparsed
            .field(&path(&["absent", "child"]))
            .unwrap()
            .is_none()
    );
}

#[test]
fn json_rejects_duplicate_decoded_keys_at_every_depth() {
    for input in [
        r#"{"model":"a","model":"b"}"#,
        r#"{"env":{"key":1,"\u006bey":2}}"#,
        r#"{"unrelated":[{"same":1,"same":2}]}"#,
    ] {
        assert!(matches!(
            NativeDocument::parse(NativeRuntime::Claude, Some(input.as_bytes())),
            Err(AgentConfigError::InvalidNativeConfiguration)
        ));
    }
}

#[test]
fn json_rejects_invalid_utf8_non_objects_and_permissive_extensions() {
    assert!(NativeDocument::parse(NativeRuntime::Claude, Some(&[0xff])).is_err());
    for input in [
        "[]",
        "null",
        "true",
        "",
        "   ",
        "{",
        "{\"a\":1 \"b\":2}",
        "{'single': 1}",
        "{unquoted: 1}",
        "{\"hex\":0xff}",
        "{\"number\":NaN}",
        "{\"number\":Infinity}",
    ] {
        assert!(NativeDocument::parse(NativeRuntime::Claude, Some(input.as_bytes())).is_err());
    }
    assert!(
        parse_json("{ /* valid JSONC */ \"a\":1, }")
            .field(&path(&["a"]))
            .unwrap()
            .is_some()
    );
}

#[test]
fn json_wrong_parent_is_an_error_for_read_and_write() {
    let document = parse_json(r#"{"env":false}"#);
    assert!(matches!(
        document.field(&path(&["env", "KEY"])),
        Err(AgentConfigError::InvalidNativeConfiguration)
    ));
    assert!(
        document
            .render(&[set(&["env", "KEY"], serde_json::json!("x"))], &[])
            .is_err()
    );
    assert!(document.render(&[remove(&["env", "KEY"])], &[]).is_err());
}

#[test]
fn json_deletion_prunes_only_requested_empty_uncommented_containers() {
    let edited = parse_json(r#"{"env":{"KEY":"synthetic"},"user":{}}"#)
        .render(&[remove(&["env", "KEY"])], &[path(&["env"])])
        .unwrap();
    let document = NativeDocument::parse(NativeRuntime::Claude, Some(&edited.bytes)).unwrap();
    assert!(document.field(&path(&["env"])).unwrap().is_none());
    assert_eq!(
        document.field(&path(&["user"])).unwrap().unwrap().value,
        serde_json::json!({})
    );
    assert!(!edited.empty_without_comments);

    let edited = parse_json(
        "{\n  \"env\": {\n    // user added a note\n    \"KEY\": \"synthetic\"\n  }\n}\n",
    )
    .render(&[remove(&["env", "KEY"])], &[path(&["env"])])
    .unwrap();
    assert!(text(&edited).contains("user added a note"));
    assert!(
        parse_json(text(&edited))
            .field(&path(&["env"]))
            .unwrap()
            .is_some()
    );
    assert!(!edited.empty_without_comments);
}

#[test]
fn json_deletion_removes_whole_first_middle_last_and_only_property_lines() {
    let input = "{\n  \"first\": 1,\n  \"middle\": 2,\n  \"last\": 3\n}\n";
    for (name, expected) in [
        ("first", "{\n  \"middle\": 2,\n  \"last\": 3\n}\n"),
        ("middle", "{\n  \"first\": 1,\n  \"last\": 3\n}\n"),
        ("last", "{\n  \"first\": 1,\n  \"middle\": 2\n}\n"),
    ] {
        let edited = parse_json(input).render(&[remove(&[name])], &[]).unwrap();
        assert_eq!(text(&edited), expected, "{name}");
    }
    let edited = parse_json("{\n  \"env\": {\n    \"only\": true\n  }\n}\n")
        .render(&[remove(&["env", "only"])], &[])
        .unwrap();
    assert_eq!(text(&edited), "{\n  \"env\": {\n  }\n}\n");
    let pruned = parse_json(text(&edited))
        .render(&[], &[path(&["env"])])
        .unwrap();
    assert_eq!(text(&pruned), "{\n}\n");
    assert!(pruned.empty_without_comments);
}

#[test]
fn json_deletion_preserves_comments_blank_lines_bom_and_crlf() {
    let input = "\u{feff}{\r\n\t// keep heading\r\n\t\"first\": 1, // keep inline\r\n\t\"remove\": {\r\n\t\t\"nested\": true\r\n\t},\r\n\t\r\n\t// keep following note\r\n\t\"last\": 3\r\n}\r\n";
    let expected = "\u{feff}{\r\n\t// keep heading\r\n\t\"first\": 1, // keep inline\r\n\t\r\n\t// keep following note\r\n\t\"last\": 3\r\n}\r\n";
    let edited = parse_json(input)
        .render(&[remove(&["remove"])], &[])
        .unwrap();
    assert_eq!(text(&edited), expected);

    let edited = parse_json("{\n  \"remove\": /* inside */ true,\n  \"keep\": 1\n}\n")
        .render(&[remove(&["remove"])], &[])
        .unwrap();
    assert_eq!(text(&edited), "{\n  /* inside */\n  \"keep\": 1\n}\n");
}

#[test]
fn json_deletion_handles_comma_lines_and_preserves_inline_layout() {
    for (input, expected) in [
        (
            "{\n  \"remove\": 1\n  ,\n  \"keep\": 2\n}\n",
            "{\n  \"keep\": 2\n}\n",
        ),
        (
            "{\n  \"keep\": 1\n  ,\n  \"remove\": 2\n}\n",
            "{\n  \"keep\": 1\n}\n",
        ),
        (
            "{\n  \"keep\": 1,\n  \"remove\": 2,\n}\n",
            "{\n  \"keep\": 1,\n}\n",
        ),
        ("{ \"remove\": 1, \"keep\": 2 }\n", "{  \"keep\": 2 }\n"),
        ("{ \"only\": 1 }\n", "{  }\n"),
    ] {
        let key = if input.contains("\"only\"") {
            "only"
        } else {
            "remove"
        };
        let edited = parse_json(input).render(&[remove(&[key])], &[]).unwrap();
        assert_eq!(text(&edited), expected);
    }
}

#[test]
fn json_empty_detection_keeps_user_comments_and_values() {
    let edited = parse_json(r#"{"env":{"KEY":"x"}}"#)
        .render(&[remove(&["env", "KEY"])], &[path(&["env"])])
        .unwrap();
    assert!(edited.empty_without_comments);
    for input in [
        "{ // user note\n}\n",
        "/* user note */ {}",
        r#"{"user":null}"#,
    ] {
        assert!(
            !parse_json(input)
                .render(&[], &[])
                .unwrap()
                .empty_without_comments
        );
    }
}

#[test]
fn json_missing_deletion_and_noop_render_are_byte_identical() {
    let input = "{ \"untouched\": [1, 2, 3] }\n";
    assert_eq!(
        text(
            &parse_json(input)
                .render(&[remove(&["missing", "leaf"])], &[])
                .unwrap()
        ),
        input
    );
}

#[test]
fn json_new_composite_values_and_comments_on_removed_properties_are_preserved() {
    let edited =
        parse_json("{\n  \"remove\": /* inside */ \"x\", // trailing note\n  \"keep\": 1\n}\n")
            .render(
                &[
                    remove(&["remove"]),
                    set(
                        &["new"],
                        serde_json::json!({"array":[null,true,4,1.5],"text":"ok"}),
                    ),
                ],
                &[],
            )
            .unwrap();
    assert!(text(&edited).contains("/* inside */"));
    assert!(text(&edited).contains("// trailing note"));
    let document = parse_json(text(&edited));
    assert_eq!(
        document.field(&path(&["new"])).unwrap().unwrap().value,
        serde_json::json!({"array":[null,true,4,1.5],"text":"ok"})
    );
    assert!(document.field(&path(&["remove"])).unwrap().is_none());
}

#[test]
fn toml_replaces_only_owned_leaf_and_preserves_unrelated_tables() {
    let input = "# retained heading\nmodel = 'old' # user model comment\n\n[features]\nother = true\n\n[model_providers.existing]\nname = 'user provider'\n";
    let edited = parse_toml(input)
        .render(&[set(&["model"], serde_json::json!("new"))], &[])
        .unwrap();
    assert!(text(&edited).contains("# user model comment"));
    assert!(text(&edited).starts_with("# retained heading\n"));
    assert!(text(&edited).ends_with("[model_providers.existing]\nname = 'user provider'\n"));
    assert_eq!(
        parse_toml(text(&edited))
            .field(&path(&["features", "other"]))
            .unwrap()
            .unwrap()
            .value,
        serde_json::json!(true)
    );
}

#[test]
fn toml_saved_raw_value_restores_original_quote_style() {
    let input = "model = 'original model' # retain\nother = 7\n";
    let document = parse_toml(input);
    let original = document.field(&path(&["model"])).unwrap().unwrap();
    assert!(original.raw_toml.is_some());
    let edited = document
        .render(&[set(&["model"], serde_json::json!("changed"))], &[])
        .unwrap();
    let restored = parse_toml(text(&edited))
        .render(
            &[FieldEdit {
                path: path(&["model"]),
                value: Some(original),
                sensitive: false,
            }],
            &[],
        )
        .unwrap();
    assert_eq!(text(&restored), input);
}

#[test]
fn toml_new_document_creates_provider_tables_and_reads_containers() {
    let document = NativeDocument::parse(NativeRuntime::Codex, None).unwrap();
    let edited = document
        .render(
            &[
                set(&["model_provider"], serde_json::json!("prismlab")),
                set(
                    &["model_providers", "prismlab", "name"],
                    serde_json::json!("PrismLab"),
                ),
                set(
                    &["model_providers", "prismlab", "requires_openai_auth"],
                    serde_json::json!(false),
                ),
            ],
            &[],
        )
        .unwrap();
    let document = parse_toml(text(&edited));
    assert!(
        document
            .field(&path(&["absent", "leaf"]))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        document
            .field(&path(&["model_providers", "prismlab"]))
            .unwrap()
            .unwrap()
            .value,
        serde_json::json!({"name":"PrismLab", "requires_openai_auth":false})
    );
}

#[test]
fn toml_wrong_parent_duplicate_keys_and_invalid_values_are_rejected() {
    for input in ["model='a'\nmodel='b'\n", "[broken", "key = ", "\0"] {
        assert!(NativeDocument::parse(NativeRuntime::Codex, Some(input.as_bytes())).is_err());
    }
    assert!(NativeDocument::parse(NativeRuntime::Codex, Some(&[0xff])).is_err());
    let document = parse_toml("model_providers = 4\n");
    assert!(
        document
            .field(&path(&["model_providers", "prismlab"]))
            .is_err()
    );
    assert!(
        document
            .render(
                &[set(
                    &["model_providers", "prismlab", "name"],
                    serde_json::json!("x")
                )],
                &[]
            )
            .is_err()
    );
}

#[test]
fn toml_deletion_prunes_only_owned_empty_uncommented_tables() {
    let input = "[model_providers.prismlab]\nname = 'PrismLab'\n\n[user]\nkeep = true\n";
    let edited = parse_toml(input)
        .render(
            &[remove(&["model_providers", "prismlab", "name"])],
            &[
                path(&["model_providers", "prismlab"]),
                path(&["model_providers"]),
            ],
        )
        .unwrap();
    assert!(
        parse_toml(text(&edited))
            .field(&path(&["model_providers"]))
            .unwrap()
            .is_none()
    );
    assert!(text(&edited).contains("[user]\nkeep = true"));

    let commented = "[model_providers.prismlab]\n# user's later note\nname = 'PrismLab'\n";
    let edited = parse_toml(commented)
        .render(
            &[remove(&["model_providers", "prismlab", "name"])],
            &[path(&["model_providers", "prismlab"])],
        )
        .unwrap();
    assert!(text(&edited).contains("user's later note"));
    assert!(!edited.empty_without_comments);
}

#[test]
fn toml_deletion_removes_whole_first_middle_last_and_only_key_lines() {
    let input = "  first = 1\n\tmiddle = 2\n  last = 3\n";
    for (name, expected) in [
        ("first", "\tmiddle = 2\n  last = 3\n"),
        ("middle", "  first = 1\n  last = 3\n"),
        ("last", "  first = 1\n\tmiddle = 2\n"),
    ] {
        let edited = parse_toml(input).render(&[remove(&[name])], &[]).unwrap();
        assert_eq!(text(&edited), expected, "{name}");
    }
    let edited = parse_toml("[env]\n  only = true\n")
        .render(&[remove(&["env", "only"])], &[])
        .unwrap();
    assert_eq!(text(&edited), "[env]\n");
    let edited = parse_toml("\u{feff}first = 1\r\n  remove = 2\r\n\r\n# keep\r\nlast = 3\r\n")
        .render(&[remove(&["remove"])], &[])
        .unwrap();
    assert_eq!(
        text(&edited),
        "\u{feff}first = 1\r\n\r\n# keep\r\nlast = 3\r\n"
    );
}

#[test]
fn toml_bom_crlf_and_empty_detection_preserve_user_content() {
    let input = "\u{feff}model = 'old'\r\n# note\r\nother = true\r\n";
    let edited = parse_toml(input)
        .render(&[set(&["model"], serde_json::json!("new"))], &[])
        .unwrap();
    assert!(text(&edited).starts_with('\u{feff}'));
    assert!(text(&edited).ends_with("# note\r\nother = true\r\n"));
    assert!(!text(&edited).replace("\r\n", "").contains('\n'));
    assert!(
        parse_toml("  \n")
            .render(&[], &[])
            .unwrap()
            .empty_without_comments
    );
    assert!(
        !parse_toml("# user note\n")
            .render(&[], &[])
            .unwrap()
            .empty_without_comments
    );
    assert!(
        !parse_toml("[user]\n")
            .render(&[], &[])
            .unwrap()
            .empty_without_comments
    );
}

#[test]
fn toml_inline_tables_and_removed_root_comments_survive() {
    let edited = parse_toml("env = { KEY = 'old', OTHER = 7 }\nmodel = 'x' # user's note\n")
        .render(
            &[
                set(&["env", "KEY"], serde_json::json!("new")),
                remove(&["model"]),
            ],
            &[],
        )
        .unwrap();
    assert!(text(&edited).contains("user's note"));
    assert_eq!(
        parse_toml(text(&edited))
            .field(&path(&["env", "OTHER"]))
            .unwrap()
            .unwrap()
            .value,
        serde_json::json!(7)
    );
    assert!(!edited.empty_without_comments);
}

#[test]
fn toml_rejects_null_and_corrupt_restoration_raw_values() {
    let document = parse_toml("model = 'x'\n");
    assert!(
        document
            .render(&[set(&["model"], Value::Null)], &[])
            .is_err()
    );
    for raw in ["'other'", "'x'\nunapproved = true", "'broken"] {
        let edit = FieldEdit {
            path: path(&["model"]),
            value: Some(FieldValue {
                value: serde_json::json!("x"),
                raw_toml: Some(raw.into()),
            }),
            sensitive: false,
        };
        assert!(document.render(&[edit], &[]).is_err());
    }
}

#[test]
fn empty_paths_are_rejected_and_debug_redacts_values_and_bytes() {
    let value = FieldValue::plain(serde_json::json!("synthetic-sensitive-key"));
    assert!(!format!("{value:?}").contains("synthetic-sensitive-key"));
    let edit = FieldEdit {
        path: path(&["env", "KEY"]),
        value: Some(value),
        sensitive: true,
    };
    assert!(!format!("{edit:?}").contains("synthetic-sensitive-key"));
    let document = NativeDocument::parse(NativeRuntime::Claude, None).unwrap();
    let rendered = document.render(&[edit], &[]).unwrap();
    assert!(!format!("{rendered:?}").contains("synthetic-sensitive-key"));
    assert!(!format!("{document:?}").contains("synthetic-sensitive-key"));
    assert!(document.field(&[]).is_err());
    assert!(
        document
            .render(
                &[FieldEdit {
                    path: vec![],
                    value: None,
                    sensitive: false,
                }],
                &[]
            )
            .is_err()
    );
}
