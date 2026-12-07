//! Synthetic protocol peer; never launches or configures a real Agent.
use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
    time::Duration,
};

use prismlab_domain::ProjectId;
use prismlab_host::{WorkspaceError, WorkspaceLease};
use serde_json::{Value, json};

fn emit(value: Value) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{value}").unwrap();
    stdout.flush().unwrap();
}

fn main() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(20));
        std::process::exit(98);
    });
    let args: Vec<_> = std::env::args_os().collect();
    let mode = args[1].to_str().unwrap();
    if mode == "workspace-lock" {
        let project = ProjectId::new(args[4].to_str().unwrap()).unwrap();
        match WorkspaceLease::acquire(&PathBuf::from(&args[2]), &PathBuf::from(&args[3]), project) {
            Ok(_lease) => std::process::exit(0),
            Err(WorkspaceError::AlreadyOwned) => std::process::exit(23),
            Err(_) => std::process::exit(24),
        }
    }
    let state = PathBuf::from(std::env::var_os("PRISMLAB_FIXTURE_STATE").unwrap());
    std::fs::write(state.join("fixture-started"), mode).unwrap();
    if mode != "codex-write-barrier" {
        eprintln!("SYNTHETIC PRIVATE DIAGNOSTIC");
    }
    if mode == "early-exit" {
        std::process::exit(7);
    }
    if mode == "malformed" {
        println!("{{not-json");
        io::stdout().flush().unwrap();
    }
    for line in io::stdin().lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => return,
        };
        let frame: Value = serde_json::from_str(&line).unwrap();
        if mode.starts_with("claude") {
            claude(&frame, mode, &state);
        } else {
            codex(&frame, mode, &state);
        }
    }
}

fn codex(frame: &Value, mode: &str, state: &std::path::Path) {
    let id = &frame["id"];
    match frame["method"].as_str().unwrap_or("") {
        "initialize" => {
            if mode == "bad-protocol" {
                emit(json!({"id":9999,"result":{}}));
            }
            if mode == "codex-reject" {
                emit(json!({"id":id,"error":{"code":-32000,"message":"synthetic rejection"}}));
            } else {
                emit(json!({"id":id,"result":{"userAgent":"fixture"}}));
            }
            std::fs::write(state.join("protocol-output-complete"), "ready").unwrap();
        }
        "initialized" => {}
        "thread/start" | "thread/resume" => {
            std::fs::write(state.join("thread-operation"), frame.to_string()).unwrap();
            std::fs::write(state.join("native-session"), "fixture-thread").unwrap();
            emit(
                json!({"id":id,"result":{"thread":{"id":"fixture-thread", "status":{"type":"idle"},"turns":[]}}}),
            );
        }
        "turn/start" => {
            std::fs::write(state.join("received-input"), frame.to_string()).unwrap();
            if mode == "codex-write-barrier" {
                let count_path = state.join("received-input-count");
                let count = std::fs::read_to_string(&count_path)
                    .ok()
                    .map(|text| text.parse::<u64>().unwrap())
                    .unwrap_or(0)
                    + 1;
                std::fs::write(count_path, count.to_string()).unwrap();
                while !state.join("release-input").is_file() {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            let started = json!({"method":"turn/started","params":{"threadId":"fixture-thread", "turn":{"id":"fixture-turn","status":"inProgress"}}});
            if mode == "codex-notify-exit" {
                emit(started);
                std::process::exit(0);
            }
            if mode == "codex-notify-first" {
                emit(started.clone());
            }
            emit(json!({"id":id,"result":{"turn":{"id":"fixture-turn","status":"inProgress"}}}));
            if mode != "codex-notify-first" {
                emit(started);
            }
            emit(
                json!({"id":"approval-1","method":"item/commandExecution/requestApproval", "params":{"threadId":"fixture-thread","turnId":"fixture-turn","itemId":"item-1","command":"SYNTHETIC SENSITIVE COMMAND"}}),
            );
            if mode != "codex-hold" {
                emit(
                    json!({"method":"turn/completed","params":{"threadId":"fixture-thread","turn":{"id":"fixture-turn","status":"completed"}}}),
                );
            }
        }
        "turn/interrupt" => {
            emit(json!({"id":id,"result":{}}));
            emit(
                json!({"method":"turn/completed","params":{"threadId":"fixture-thread","turn":{"id":"fixture-turn","status":"interrupted"}}}),
            );
        }
        "fixture/input-count" if mode == "codex-write-barrier" => {
            // The same stdin FIFO makes this an exact checkpoint after every
            // previously written input, not a timing-based no-replay guess.
            let count = std::fs::read(state.join("received-input-count")).unwrap();
            std::fs::write(state.join("input-count-checkpoint"), count).unwrap();
        }
        _ => {}
    }
}

fn claude(frame: &Value, mode: &str, state: &std::path::Path) {
    const SESSION: &str = "10000000-0000-4000-8000-000000000001";
    if frame["type"] == "control_request" {
        let id = &frame["request_id"];
        if frame["request"]["subtype"] == "initialize" {
            if mode == "claude-reject" {
                emit(
                    json!({"type":"control_response","response":{"subtype":"error","request_id":id,"error":"synthetic rejection"}}),
                );
                return;
            }
            if mode == "claude-init-first" {
                emit(json!({"type":"system","subtype":"init","session_id":SESSION,"tools":[]}));
            }
            emit(
                json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":{}}}),
            );
            if mode != "claude-init-first" {
                emit(json!({"type":"system","subtype":"init","session_id":SESSION,"tools":[]}));
            }
            std::fs::write(state.join("native-session"), SESSION).unwrap();
        } else {
            emit(
                json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":{}}}),
            );
            emit(
                json!({"type":"result","subtype":"error_during_execution","is_error":true,"session_id":SESSION,"errors":["synthetic interrupt"]}),
            );
        }
    } else if frame["type"] == "user" {
        std::fs::write(state.join("received-input"), frame.to_string()).unwrap();
        if mode != "claude-no-echo" {
            let mut echo = frame.clone();
            echo["isReplay"] = json!(true);
            emit(echo);
        }
        emit(
            json!({"type":"assistant","session_id":SESSION,"message":{"role":"assistant","content":[{"type":"text","text":"SYNTHETIC PRIVATE OUTPUT"}]}}),
        );
        if mode != "claude-no-echo" {
            emit(
                json!({"type":"control_request","request_id":"permission-1","request":{"subtype":"can_use_tool","session_id":SESSION,"tool_name":"Read","tool_use_id":"tool-1","input":{"file_path":"synthetic"}}}),
            );
        }
        if mode != "claude-hold" {
            emit(
                json!({"type":"result","subtype":"success","is_error":false,"session_id":SESSION,"result":"SYNTHETIC PRIVATE RESULT"}),
            );
        }
    }
}
