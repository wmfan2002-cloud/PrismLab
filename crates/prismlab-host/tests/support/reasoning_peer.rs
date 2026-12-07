//! Synthetic reasoning configuration peer. It never calls an Agent or provider.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

const PRIVATE: &str = "PRIVATE_REASONING_CONFIG_SENTINEL";

pub fn run(behavior: &str) {
    let mut requests = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("reasoning-requests.jsonl")
        .unwrap();
    let mut thread = "reasoning-thread".to_owned();
    let mut sequence = 0;
    let mut private_responses = Vec::new();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let frame: Value = serde_json::from_str(&line).unwrap();
        writeln!(requests, "{frame}").unwrap();
        requests.flush().unwrap();
        match frame["method"].as_str() {
            Some("initialize") => super::emit(json!({"id":frame["id"],"result":{
                "userAgent":"synthetic-reasoning-peer"}})),
            Some("config/read") => {
                let response = if behavior == "reset-config-error" {
                    json!({"id":frame["id"],"error":{"code":-32000,"message":PRIVATE}})
                } else {
                    let mut config = json!({"model":"native-model","private":PRIVATE});
                    if behavior.starts_with("reset-config") {
                        config["model_reasoning_effort"] = if behavior == "reset-config-invalid" {
                            json!(42)
                        } else {
                            json!("low")
                        };
                    }
                    if behavior == "reset-unresolved" {
                        config["model"] = Value::Null;
                    }
                    json!({"id":frame["id"],"result":{"config":config}})
                };
                super::emit(response.clone());
                if behavior.ends_with("duplicate") {
                    // A duplicate may arrive while the following private query is pending.
                    super::emit(response.clone());
                    private_responses.push(response);
                }
            }
            Some("model/list") => {
                let response = json!({"id":frame["id"],"result":{"data":[
                    {"id":"first-model","model":"unrelated-model","isDefault":true,"defaultReasoningEffort":"high"},
                    {"id":"native-id","model":"native-model","defaultReasoningEffort":"medium"},
                    {"id":"selected-id","model":"selected-model","defaultReasoningEffort":"low"}
                ],"nextCursor":null,"private":PRIVATE}});
                super::emit(response.clone());
                if behavior.ends_with("duplicate") {
                    super::emit(response.clone());
                    private_responses.push(response);
                }
            }
            Some("thread/start" | "thread/resume") => {
                let params = &frame["params"];
                let resumed = frame["method"] == "thread/resume";
                if let Some(id) = params["threadId"].as_str() {
                    thread = id.to_owned();
                }
                let mut result = json!({
                    "thread":{"id":thread,"status":{"type":"idle"},"turns":[]},
                    "model":params["model"].as_str().unwrap_or(if resumed {"historic-model"} else {"native-model"}),
                    "modelProvider":"synthetic-provider"
                });
                if !matches!(
                    behavior,
                    "legacy" | "explicit-missing" | "reset-config-missing"
                ) {
                    result["reasoningEffort"] = if behavior.ends_with("mismatch") {
                        json!("medium")
                    } else {
                        params["config"]["model_reasoning_effort"].clone()
                    };
                }
                super::emit(json!({"id":frame["id"],"result":result}));
                // Also exercise late duplicate replies after the thread handshake.
                for response in &private_responses {
                    super::emit(response.clone());
                }
            }
            Some("turn/start") => {
                sequence += 1;
                let turn = format!("reasoning-turn-{sequence}");
                super::emit(json!({"id":frame["id"],"result":{
                    "turn":{"id":turn,"status":"inProgress"}}}));
                super::emit(json!({"method":"turn/started","params":{
                    "threadId":thread,"turn":{"id":turn,"status":"inProgress"}}}));
                super::emit(json!({"method":"turn/completed","params":{
                    "threadId":thread,"turn":{"id":turn,"status":"completed"}}}));
            }
            _ => {}
        }
    }
}
