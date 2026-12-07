//! Deterministic approval/receipt reordering; no external Agent or tool runs.
use serde_json::{Value, json};
use std::io::{self, BufRead};

const THREAD: &str = "approval-thread";

fn approval(id: &str, turn: &str, file: bool) {
    super::emit(json!({"id":id,"method":if file {
        "item/fileChange/requestApproval"
    } else {
        "item/commandExecution/requestApproval"
    },"params":{"threadId":THREAD,"turnId":turn,"itemId":format!("item-{id}"),
        "command":"synthetic-only","cwd":".","availableDecisions":["accept","decline"]}}));
}

fn resolve(id: &str) {
    super::emit(json!({"method":"serverRequest/resolved","params":{
        "threadId":THREAD,"requestId":id}}));
}

fn end(turn: &str) {
    super::emit(json!({"method":"turn/completed","params":{
        "threadId":THREAD,"turn":{"id":turn,"status":"completed"}}}));
}

pub fn run(behavior: &str) {
    let mut sequence = 0;
    let mut turn = String::new();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let frame: Value = serde_json::from_str(&line).unwrap();
        match frame["method"].as_str() {
            Some("initialize") => super::emit(
                json!({"id":frame["id"],"result":{"userAgent":"synthetic-approval-peer"}}),
            ),
            Some("thread/start") => super::emit(json!({"id":frame["id"],"result":{
                "thread":{"id":THREAD,"turns":[],"status":{"type":"idle"}}}})),
            Some("turn/start") => {
                sequence += 1;
                turn = format!("approval-turn-{sequence}");
                super::emit(json!({"method":"turn/started","params":{
                    "threadId":THREAD,"turn":{"id":turn,"status":"inProgress"}}}));
                if sequence == 1 && behavior.starts_with("published-") {
                    super::emit(json!({"id":frame["id"],"result":{
                        "turn":{"id":turn,"status":"inProgress"}}}));
                    approval("published", &turn, false);
                    super::emit(json!({"method":"turn/completed","params":{
                        "threadId":THREAD,"turn":{"id":turn,
                            "status":behavior.strip_prefix("published-").unwrap()}}}));
                    continue;
                }
                if behavior == "hold" {
                    super::emit(json!({"id":frame["id"],"result":{
                        "turn":{"id":turn,"status":"inProgress"}}}));
                    continue;
                }
                if sequence == 1 {
                    approval("stale", &turn, behavior.ends_with("file"));
                    if behavior.starts_with("ended") {
                        end(&turn);
                    } else {
                        resolve("stale");
                        // Duplicate resolution must not close a different request.
                        resolve("stale");
                    }
                    if behavior == "mixed" {
                        approval("live", &turn, false);
                    }
                }
                super::emit(json!({"id":frame["id"],"result":{
                    "turn":{"id":turn,"status":"inProgress"}}}));
                if sequence > 1 || !behavior.starts_with("ended") && behavior != "mixed" {
                    end(&turn);
                }
            }
            None if frame["id"].is_string() => {
                // The only legitimate reply is for the still-pending request.
                std::fs::write("codex-approval-response.json", frame.to_string()).unwrap();
                resolve(frame["id"].as_str().unwrap());
                end(&turn);
            }
            _ => {}
        }
    }
}
