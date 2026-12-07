use prismlab_host::{ChannelError, ChannelQuestionAnswer as Answer, ChannelQuestionInput as Input};
use serde_json::json;

fn form() -> Input {
    serde_json::from_value(json!({"kind":"form","questions":[
        {"id":"fixed","header":"Choice","question":"Pick","allow_other":false,
            "options":[{"label":"A","description":"Option A"}]},
        {"id":"other","header":"Other","question":"Pick or type","allow_other":true,
            "options":[{"label":"B","description":"Option B"}]},
        {"id":"free","header":"Input","question":"Type","allow_other":false,"options":null}
    ]}))
    .unwrap()
}

#[test]
fn native_answer_parser_preserves_pi_and_validates_complete_forms() {
    assert_eq!(
        Input::Select {
            options: vec!["A".into()]
        }
        .answer("A"),
        Ok(Answer::Select(0))
    );
    assert_eq!(
        Input::Select {
            options: vec!["A".into()]
        }
        .answer("wrong"),
        Err(ChannelError::InvalidInput)
    );
    assert_eq!(
        Input::Input { placeholder: None }.answer(""),
        Ok(Answer::Text(String::new()))
    );
    let input = form();
    let text = r#"{"fixed":["A"],"other":["Custom"],"free":["line\ntext"]}"#;
    assert_eq!(
        input.answer(text),
        Ok(Answer::Form(serde_json::from_str(text).unwrap()))
    );
    for text in [
        "[]",
        "null",
        "broken",
        "{}",
        r#"{"fixed":"A","other":["B"],"free":["x"]}"#,
        r#"{"fixed":["A"],"other":["B"],"free":[1]}"#,
        r#"{"fixed":["A"],"other":["B"],"free":[]}"#,
        r#"{"fixed":["A"],"other":["B"],"free":["x","y"]}"#,
        r#"{"fixed":["A"],"other":["B"],"free":["   "]}"#,
        r#"{"fixed":["A"],"other":["B"],"free":["\u0000"]}"#,
        r#"{"fixed":["bad"],"other":["B"],"free":["x"]}"#,
        r#"{"fixed":["A"],"other":["B"],"wrong":["x"]}"#,
        r#"{"fixed":["A"],"other":["B"],"free":["x"],"extra":["x"]}"#,
        r#"{"fixed":["A"],"other":["B"],"free":["x"],"free":["y"]}"#,
    ] {
        assert_eq!(
            input.answer(text),
            Err(ChannelError::InvalidInput),
            "{text}"
        );
    }
    assert_eq!(
        input.answer(&"x".repeat(16 * 1024 + 1)),
        Err(ChannelError::InvalidInput)
    );
    assert!(!format!("{input:?}").contains("Option A"));
    if let Input::Form { questions } = input {
        assert!(!format!("{:?}", questions[0]).contains("Option A"));
        assert!(!format!("{:?}", questions[0].options).contains("Option A"));
    }
}
