//! Synthetic request_user_input peer: no external executable or model.
use serde_json::{Value, json};
use std::io::{self, BufRead};

fn question(behavior: &str) -> Value {
    let mut frame = json!({"id":"native-question","method":"item/tool/requestUserInput","params":{
    "threadId":"question-thread","turnId":"question-turn","itemId":"question-item",
    "questions":[
        {"id":"scope","header":"Scope","question":"Choose scope","options":[
            {"label":"Small","description":"Only this module"},{"label":"Full","description":"All modules"}]},
        {"id":"note","header":"Note","question":"Additional request","isOther":true,"options":null}
    ]}});
    match behavior {
        "secret" => {
            frame["params"]["questions"][0]["isSecret"] = json!(true);
            frame["params"]["questions"][0]["question"] = json!("PRIVATE_QUESTION");
        }
        "timed" => frame["params"]["autoResolutionMs"] = json!(1000),
        "nonblocking" => frame["params"]["isBlocking"] = json!(false),
        "foreign" => frame["params"]["threadId"] = json!("other-thread"),
        "malformed" => frame["params"]["questions"][0]["options"] = json!([]),
        _ => {}
    }
    frame
}

fn ended() {
    super::emit(
        json!({"method":"turn/completed","params":{"threadId":"question-thread",
        "turn":{"id":"question-turn","status":"completed"}}}),
    );
}

pub fn run(behavior: &str) {
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let frame: Value = serde_json::from_str(&line).unwrap();
        match frame["method"].as_str() {
            Some("initialize") => super::emit(
                json!({"id":frame["id"],"result":{"userAgent":"synthetic-question-peer"}}),
            ),
            Some("thread/start") => super::emit(json!({"id":frame["id"],"result":{
                "thread":{"id":"question-thread","turns":[],"status":{"type":"idle"}}}})),
            Some("turn/start") => {
                super::emit(
                    json!({"method":"turn/started","params":{"threadId":"question-thread",
                    "turn":{"id":"question-turn","status":"inProgress"}}}),
                );
                if matches!(behavior, "early" | "early-resolved") {
                    super::emit(question(behavior));
                }
                if behavior == "early-resolved" {
                    super::emit(json!({"method":"serverRequest/resolved","params":{
                        "threadId":"question-thread","requestId":"native-question"}}));
                }
                super::emit(
                    json!({"id":frame["id"],"result":{"turn":{"id":"question-turn","status":"inProgress"}}}),
                );
                if !matches!(behavior, "early" | "early-resolved") {
                    super::emit(question(behavior));
                }
                if behavior == "early-resolved" {
                    ended();
                }
                if behavior == "closed" {
                    super::emit(json!({"method":"serverRequest/resolved","params":{
                        "threadId":"question-thread","requestId":"native-question"}}));
                    ended();
                }
            }
            Some("turn/interrupt") => {
                super::emit(json!({"id":frame["id"],"result":{}}));
                ended();
            }
            None if frame["id"] == "native-question" => {
                std::fs::write("codex-question-response.json", frame.to_string()).unwrap();
                super::emit(json!({"method":"serverRequest/resolved","params":{
                    "threadId":"question-thread","requestId":"native-question"}}));
                ended();
            }
            _ => {}
        }
    }
}
