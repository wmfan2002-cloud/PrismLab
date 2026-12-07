//! Deterministic local protocol peer. It never launches an external Agent.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

#[path = "acp_peer.rs"]
mod acp;
#[path = "codex_approval_peer.rs"]
mod codex_approvals;
#[path = "codex_question_peer.rs"]
mod codex_questions;
#[path = "pi_peer.rs"]
mod pi;
#[path = "pinned_peer.rs"]
mod pinned;
#[path = "reasoning_peer.rs"]
mod reasoning;

fn emit(frame: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{frame}").unwrap();
    out.flush().unwrap();
}

/// One stderr line, given time to reach the channel before the next frame.
fn complain(line: &str) {
    let mut err = io::stderr().lock();
    writeln!(err, "{line}").unwrap();
    err.flush().unwrap();
    drop(err);
    std::thread::sleep(std::time::Duration::from_millis(250));
}

/// A launch environment value the failure tests expect to see replaced.
fn env_secret() -> String {
    std::env::var("SYNTHETIC_SECRET").unwrap_or_default()
}

fn percent(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn main() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(30));
        std::process::exit(98);
    });
    if std::env::current_exe()
        .ok()
        .and_then(|path| path.file_stem().map(|name| name == "amp-acp"))
        == Some(true)
    {
        assert_eq!(std::env::args().len(), 1);
        let script =
            std::fs::read_to_string("amp-fixture-behavior").unwrap_or_else(|_| "amp-local".into());
        // Only this isolated fixture records its synthetic capability for HTTP scope checks.
        std::fs::write(
            "amp-launch.json",
            json!({
                "bridge_token":std::env::var("PRISMLAB_BRIDGE_TOKEN").unwrap(),
                "bridge_url":std::env::var("PRISMLAB_BRIDGE_URL").unwrap(),
            })
            .to_string(),
        )
        .unwrap();
        acp::run(script.trim());
        return;
    }
    let mode = std::env::args().nth(1).unwrap_or_else(|| "mcp".into());
    if mode == "--version" {
        println!("2.1.296 (Claude Code)");
        return;
    }
    let behavior = std::env::args().nth(2).unwrap_or_default();
    if mode == "codex-pinned" {
        pinned::run(&behavior);
        return;
    }
    if mode == "codex-approval" {
        codex_approvals::run(&behavior);
        return;
    }
    if mode == "codex-question" {
        codex_questions::run(&behavior);
        return;
    }
    if mode == "codex-reasoning" {
        reasoning::run(&behavior);
        return;
    }
    if mode == "--mode" {
        // Started as a catalog Agent: `pi --mode rpc --session-id UUID -e FILE`.
        pi::catalog();
        return;
    }
    if mode == "pi" {
        pi::run(&behavior);
        return;
    }
    if mode == "pi-child" {
        std::thread::sleep(std::time::Duration::from_secs(25));
        return;
    }
    if mode == "acp" {
        if behavior == "--dangerously-skip-permissions" {
            let args: Vec<_> = std::env::args().skip(1).collect();
            assert_eq!(args, ["acp", "--dangerously-skip-permissions"]);
            std::fs::write("antigravity-launch.json", json!({"args":args}).to_string()).unwrap();
            let script = std::fs::read_to_string("antigravity-fixture-behavior")
                .unwrap_or_else(|_| "select-model".into());
            if script.trim() == "legacy-cli" {
                eprintln!("Unrecognized command: acp");
                std::process::exit(2);
            }
            acp::run_antigravity(script.trim());
            return;
        }
        if behavior == "-x" {
            let args: Vec<_> = std::env::args().skip(1).collect();
            assert_eq!(args[..3], ["acp", "-x", "--no-permissions"]);
            let model = if args.len() == 5 {
                assert_eq!(args[3], "--model");
                Some(args[4].clone())
            } else {
                assert_eq!(args.len(), 3);
                None
            };
            std::fs::write(
                "fast-agent-launch.json",
                json!({"args":args,"model":model}).to_string(),
            )
            .unwrap();
            acp::run("fast-agent");
            return;
        }
        acp::run(&behavior);
        return;
    }
    if mode == "--profile" {
        assert_eq!(behavior, "acp");
        let args: Vec<_> = std::env::args().skip(1).collect();
        assert_eq!(args.len(), 4);
        assert_eq!(args[2], "--patch");
        let patch = std::path::Path::new(&args[3]);
        let document: Value =
            serde_json::from_str(&std::fs::read_to_string(patch).unwrap()).unwrap();
        assert_eq!(document[0]["insert"][0]["id"], "prismlab-permission");
        assert_eq!(
            std::fs::read_to_string(patch.with_extension("mjs")).unwrap(),
            include_str!("../../src/catalog_launch/dsh_permission.mjs")
        );
        std::fs::write(
            "dsh-launch.json",
            json!({"args":args,"patch":document}).to_string(),
        )
        .unwrap();
        let script = std::fs::read_to_string("dsh-fixture-behavior")
            .unwrap_or_else(|_| "select-model-resume".into());
        acp::run(script.trim());
        return;
    }
    if mode == "acp-child" {
        // A descendant that inherited the protocol pipes and never exits
        // by itself before the safety timer.
        std::thread::sleep(std::time::Duration::from_secs(25));
        return;
    }
    let mut sequence = 0_u64;
    let mut thread = "channel-thread".to_owned();
    let mut pending = None;
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let frame: Value = serde_json::from_str(&line).unwrap();
        if mode == "mcp" {
            match frame["method"].as_str() {
                Some("initialize") => emit(json!({"jsonrpc":"2.0","id":frame["id"],"result":{
                    "protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"synthetic-prismlab","version":"1"}}})),
                Some("tools/list") => {
                    emit(json!({"jsonrpc":"2.0","id":frame["id"],"result":{"tools":[{
                    "name":"lab_task_status","description":"Synthetic task status probe", "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}]}}))
                }
                Some("tools/call") => {
                    std::fs::write("mcp-ran.txt", "unexpected").unwrap();
                    emit(
                        json!({"jsonrpc":"2.0","id":frame["id"],"result":{"content":[{"type":"text","text":"synthetic task status"}]}}),
                    );
                }
                _ => {}
            }
        } else if mode == "codex" {
            if behavior == "tool-startup" {
                assert!(
                    matches!(
                        frame["method"].as_str(),
                        Some(
                            "initialize"
                                | "initialized"
                                | "thread/start"
                                | "thread/resume"
                                | "turn/start"
                                | "turn/interrupt"
                        )
                    ),
                    "passive observations must not send inventory requests"
                );
            }
            match frame["method"].as_str() {
                Some("initialize") => {
                    emit(json!({"id":frame["id"],"result":{"userAgent":"synthetic-channel"}}))
                }
                Some("initialized") => {}
                Some("thread/start" | "thread/resume") => {
                    if let Some(id) = frame["params"]["threadId"].as_str() {
                        thread = id.into();
                    }
                    if behavior.starts_with("resume-status-") {
                        // rust-v0.163.0 broadcasts its upserted thread status
                        // before ThreadResumeResponse; no model call occurs.
                        let target = if behavior == "resume-status-foreign" {
                            "foreign-thread"
                        } else {
                            &thread
                        };
                        let status = if behavior == "resume-status-malformed" {
                            "future"
                        } else {
                            "idle"
                        };
                        emit(json!({"method":"thread/status/changed","params":{
                            "threadId":target,"status":{"type":status}},"emittedAtMs":1234}));
                    }
                    if behavior == "usage-replay" {
                        codex_usage_replay(&thread);
                    }
                    if behavior == "usage-resume-early" {
                        codex_usage_history(&thread, Value::Null);
                    }
                    if behavior == "tool-startup" {
                        codex_mcp_startup(&thread, "starting");
                    }
                    let mut result =
                        json!({"thread":{"id":thread,"status":{"type":"idle"},"turns":[]}});
                    if behavior == "model-echo" || behavior.starts_with("resume-status-") {
                        // The app-server reports the thread's effective selection.
                        let params = &frame["params"];
                        result["model"] =
                            json!(params["model"].as_str().unwrap_or("fixture-default-model"));
                        result["modelProvider"] = json!(
                            params["modelProvider"]
                                .as_str()
                                .unwrap_or("fixture-default-provider")
                        );
                    } else if behavior == "model-invalid" {
                        result["model"] = json!("line\nbreak");
                        result["modelProvider"] = json!(7);
                    }
                    if behavior.starts_with("resume-status-") {
                        result["thread"]["turns"] = json!([{"id":"old-failed","status":"failed","items":[],
                                "error":{"message":"synthetic previous upstream EOF"}}]);
                    }
                    emit(json!({"id":frame["id"],"result":result}));
                    if behavior == "tool-startup" {
                        codex_mcp_startup(&thread, "ready");
                    }
                    if behavior.starts_with("resume-status-") && behavior != "resume-status-valid" {
                        return;
                    }
                    if behavior == "usage-replay" {
                        codex_usage_replay(&thread);
                    }
                    if matches!(behavior.as_str(), "usage-resume" | "usage-reset") {
                        codex_usage_history(&thread, json!("historic-turn"));
                    }
                }
                Some("turn/start") => {
                    sequence += 1;
                    let turn = format!("native-{sequence}");
                    if behavior == "rejected" {
                        emit(
                            json!({"id":frame["id"],"error":{"code":-32000,"message":"synthetic reject"}}),
                        );
                        continue;
                    }
                    if matches!(
                        behavior.as_str(),
                        "error-native" | "error-stderr" | "error-none" | "completed-with-error"
                    ) {
                        emit(
                            json!({"method":"turn/started","params":{"threadId":thread,"turn":{"id":turn,"status":"inProgress"}}}),
                        );
                        emit(
                            json!({"id":frame["id"],"result":{"turn":{"id":turn,"status":"inProgress"}}}),
                        );
                        codex_failure(&thread, &turn, &behavior);
                        continue;
                    }
                    emit(
                        json!({"method":"turn/started","params":{"threadId":thread,"turn":{"id":turn,"status":"inProgress"}}}),
                    );
                    if behavior.starts_with("console") {
                        codex_console(&thread, &turn, &behavior);
                    }
                    match behavior.as_str() {
                        "benign-notifications" => codex_benign(&thread, &turn),
                        "empty-reasoning" | "reasoning-end" => {
                            codex_reasoning_end(&thread, &turn, &behavior)
                        }
                        "usage-replay" => codex_usage_replay(&thread),
                        "usage-turns" | "usage-resume" | "usage-resume-early" | "usage-silent"
                        | "usage-reset" | "usage-regress" => {
                            codex_usage(&thread, &turn, &behavior, sequence)
                        }
                        _ => {}
                    }
                    emit(
                        json!({"id":frame["id"],"result":{"turn":{"id":turn,"status":"inProgress"}}}),
                    );
                    if behavior == "foreign" {
                        emit(
                            json!({"method":"item/agentMessage/delta","params":{"threadId":"foreign","turnId":turn,"itemId":"bad","delta":"must not be attached"}}),
                        );
                    }
                    emit(
                        json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"turnId":turn,"itemId":format!("message-{sequence}"),"delta":"Hello"}}),
                    );
                    emit(
                        json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,"item":{"id":format!("message-{sequence}"),"type":"agentMessage","text":format!("Hello {sequence}")}}}),
                    );
                    if behavior == "tools" {
                        codex_tools(&thread, &turn);
                    }
                    if behavior.starts_with("mcp-") {
                        codex_mcp_request(&thread, &turn, &behavior);
                    }
                    if behavior == "permission" {
                        emit(
                            json!({"id":"approve-native","method":"item/commandExecution/requestApproval","params":{"threadId":thread,"turnId":turn,"itemId":"command-1","command":"synthetic read"}}),
                        );
                        pending = Some(turn);
                    } else if behavior.starts_with("mcp-") {
                        pending = Some(turn);
                    } else if behavior == "turn-failure" {
                        codex_end(&thread, &turn, "failed");
                    } else if !matches!(behavior.as_str(), "hold" | "interrupt-failure") {
                        codex_end(&thread, &turn, "completed");
                        if behavior == "console" {
                            emit(json!({"method":"item/reasoning/summaryTextDelta","params":{
                                "threadId":thread,"turnId":turn,"itemId":"reason-1","summaryIndex":0,"delta":"late reasoning must be dropped"}}));
                            emit(json!({"method":"turn/plan/updated","params":{
                                "threadId":thread,"turnId":turn,"plan":[{"step":"late plan","status":"pending"}]}}));
                            emit(
                                json!({"method":"console/finished","params":{"marker":"PRIVATE_UNKNOWN"}}),
                            );
                        }
                        if behavior == "exit" {
                            return;
                        }
                    }
                }
                Some("turn/interrupt") => {
                    emit(json!({"id":frame["id"],"result":{}}));
                    // `interrupt-failure`: the native turn fails after the
                    // stop request rather than reporting `interrupted`.
                    codex_end(
                        &thread,
                        frame["params"]["turnId"].as_str().unwrap(),
                        if behavior == "interrupt-failure" {
                            "failed"
                        } else {
                            "interrupted"
                        },
                    );
                }
                None if frame["id"] == "approve-native" => {
                    if let Some(turn) = pending.take() {
                        if behavior.starts_with("mcp-") {
                            assert!(frame["result"].get("decision").is_none());
                            assert!(frame["result"]["content"].is_null());
                            assert!(frame["result"]["_meta"].is_null());
                            let accepted = frame["result"]["action"] == "accept";
                            emit(
                                json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,
                                "item":{"id":"mcp-1","type":"mcpToolCall","server":"prismlab","tool":mcp_tool(&behavior),
                                    "arguments":mcp_arguments(&behavior),"status":if accepted {"completed"} else {"failed"},
                                    "result":if accepted {json!({"content":[{"type":"text","text":"actual tool result"}]})} else {Value::Null},
                                    "error":if accepted {Value::Null} else {json!({"message":"user rejected MCP tool call"})}}}}),
                            );
                        }
                        emit(
                            json!({"method":"serverRequest/resolved","params":{"threadId":thread,"requestId":"approve-native"}}),
                        );
                        emit(
                            json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,"item":{"id":"permission-result","type":"agentMessage","text":"After permission"}}}),
                        );
                        codex_end(&thread, &turn, "completed");
                    }
                }
                _ => {}
            }
        } else {
            const SESSION: &str = "10000000-0000-4000-8000-000000000001";
            match frame["type"].as_str() {
                Some("control_request") => {
                    if frame["request"]["subtype"] == "interrupt"
                        && matches!(behavior.as_str(), "interrupt-success" | "interrupt-failure")
                    {
                        // The result won the race; the stop acknowledgement
                        // must not rewrite the native outcome.
                        if behavior == "interrupt-success" {
                            claude_end(SESSION);
                        } else {
                            emit(
                                json!({"type":"result","session_id":SESSION,"subtype":"error_during_execution","is_error":true,"errors":["synthetic failure"]}),
                            );
                        }
                        emit(
                            json!({"type":"control_response","response":{"subtype":"success","request_id":frame["request_id"],"response":{}}}),
                        );
                        continue;
                    }
                    emit(
                        json!({"type":"control_response","response":{"subtype":"success","request_id":frame["request_id"],"response":{}}}),
                    );
                    if frame["request"]["subtype"] == "interrupt" {
                        emit(
                            json!({"type":"result","session_id":SESSION,"subtype":"error_during_execution","is_error":true,"errors":["interrupted"]}),
                        );
                    }
                    // system/init deliberately waits for first input, as the
                    // native protocol is allowed to do.
                }
                Some("user") => {
                    sequence += 1;
                    if sequence == 1 {
                        let mut init = json!({"type":"system","subtype":"init","session_id":SESSION,"tools":[]});
                        if behavior == "model-echo" {
                            init["model"] = json!("fixture-claude-model");
                        }
                        emit(init);
                    }
                    if behavior == "final-history" {
                        emit(
                            json!({"type":"result","session_id":SESSION,"subtype":"success","is_error":false,"result":"old result before input echo"}),
                        );
                    }
                    let mut echo = frame.clone();
                    echo["isReplay"] = json!(true);
                    emit(echo);
                    if matches!(
                        behavior.as_str(),
                        "thinking-packets"
                            | "thinking-packets-no-uuid"
                            | "thinking-batch"
                            | "thinking-snapshots"
                            | "thinking-snapshot-batch"
                            | "thinking-mixed"
                            | "empty-reasoning"
                    ) {
                        claude_thinking_packets(SESSION, sequence, &behavior);
                        claude_end(SESSION);
                        continue;
                    }
                    if matches!(
                        behavior.as_str(),
                        "final-only-success" | "final-only-failure" | "final-only-missing"
                    ) {
                        claude_result_only(SESSION, &behavior);
                        continue;
                    }
                    if matches!(
                        behavior.as_str(),
                        "error-native" | "error-stderr" | "error-none" | "refusal" | "cost-turns"
                    ) {
                        claude_outcome(SESSION, &behavior, sequence);
                        continue;
                    }
                    emit(
                        json!({"type":"stream_event","session_id":SESSION,"event":{"type":"message_start","message":{"id":format!("msg-{sequence}")}}}),
                    );
                    if behavior == "child-tools" {
                        claude_child_tools(SESSION);
                        pending = Some(sequence.to_string());
                        continue;
                    }
                    if behavior.starts_with("console") {
                        claude_console(SESSION);
                    }
                    emit(
                        json!({"type":"stream_event","session_id":SESSION,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello"}}}),
                    );
                    let thinking = if behavior.starts_with("console") {
                        "Inspect the inputs.\nChoose the smallest change."
                    } else {
                        "not a public transcript"
                    };
                    emit(json!({"type":"assistant","session_id":SESSION,"message":{
                    "role":"assistant","id":format!("msg-{sequence}"),"content":[
                        {"type":"text","text":format!("Hello {sequence}")},
                        {"type":"thinking","thinking":thinking},
                        {"type":"redacted_thinking","data":"PRIVATE_REDACTED_THINKING"}
                    ]}}));
                    if behavior == "tools" {
                        claude_tools(SESSION, sequence);
                    }
                    if behavior == "permission" {
                        emit(
                            json!({"type":"control_request","request_id":"approve-native","request":{"subtype":"can_use_tool","tool_name":"Read","tool_use_id":"tool-1","input":{"file_path":"synthetic.txt"}}}),
                        );
                        pending = Some(sequence.to_string());
                    } else if !matches!(
                        behavior.as_str(),
                        "hold" | "interrupt-success" | "interrupt-failure"
                    ) {
                        if behavior == "console-cost-only" {
                            emit(
                                json!({"type":"result","session_id":SESSION,"subtype":"success","is_error":false,
                                "result":"Hello","total_cost_usd":0.05}),
                            );
                        } else {
                            claude_end(SESSION);
                        }
                        if behavior == "final-history" {
                            emit(
                                json!({"type":"result","session_id":SESSION,"subtype":"success","is_error":false,"result":"late result after native end"}),
                            );
                        }
                    }
                }
                Some("control_response") => {
                    if let Some(sequence) = pending.take() {
                        if behavior == "child-tools" {
                            emit(
                                json!({"type":"user","session_id":SESSION,"parent_tool_use_id":"parent-tool",
                                "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"child-read-1","content":"synthetic child result","is_error":false}]}}),
                            );
                            emit(json!({"type":"stream_event","session_id":SESSION,"event":{
                                "type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Root continued"}}}));
                            emit(json!({"type":"assistant","session_id":SESSION,"message":{
                                "role":"assistant","id":format!("msg-{sequence}"),"content":[{"type":"text","text":"Root continued"}]}}));
                        }
                        emit(
                            json!({"type":"control_cancel_request","request_id":"approve-native"}),
                        );
                        emit(
                            json!({"type":"assistant","session_id":SESSION,"message":{"role":"assistant","id":"permission-result","content":[{"type":"text","text":"After permission"}]}}),
                        );
                        claude_end(SESSION);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Failed turns with a native error body, only a stderr line, or nothing.
fn codex_failure(thread: &str, turn: &str, behavior: &str) {
    let secret = env_secret();
    let body = json!({"error":{"message":format!(
        "my-workbuddy-free: 非法模型 (key {secret}, url k={})", percent(&secret)),
        "type":"invalid_request_error"}})
    .to_string();
    let error = json!({"message":body,"codexErrorInfo":"badRequest","additionalDetails":null});
    let end = |status: &str, error: Value| {
        emit(
            json!({"method":"turn/completed","params":{"threadId":thread,
            "turn":{"id":turn,"status":status,"error":error}}}),
        );
    };
    match behavior {
        "error-native" => {
            emit(
                json!({"method":"error","params":{"threadId":thread,"turnId":turn,"willRetry":true,
                "error":{"message":"Reconnecting... 1/5",
                    "codexErrorInfo":{"responseStreamDisconnected":{"httpStatusCode":null}}}}}),
            );
            emit(
                json!({"method":"error","params":{"threadId":thread,"turnId":turn,
                "willRetry":false,"error":error}}),
            );
            end("failed", error);
        }
        "completed-with-error" => end("completed", error),
        "error-stderr" => {
            complain(&format!(
                "ERROR codex_core::client: unexpected status 503 Service Unavailable (key {secret})"
            ));
            end("failed", Value::Null);
        }
        _ => end("failed", Value::Null),
    }
}

/// Thread-cumulative `total` reports; `last` is the latest request only.
fn codex_usage(thread: &str, turn: &str, behavior: &str, sequence: u64) {
    let reports: &[(u64, u64, u64, u64)] = match (behavior, sequence) {
        ("usage-turns", 1) => &[(100, 10, 100, 10), (250, 30, 150, 20)],
        ("usage-turns", _) => &[(400, 45, 150, 15)],
        ("usage-regress", _) => &[(90, 10, 90, 10), (80, 10, 80, 10), (120, 15, 40, 5)],
        ("usage-reset", _) => &[(50, 5, 50, 5)],
        _ => &[(1200, 130, 200, 30)],
    };
    for (input, output, last_input, last_output) in reports {
        emit(
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread,"turnId":turn,
            "tokenUsage":{"total":{"inputTokens":input,"outputTokens":output},
                "last":{"inputTokens":last_input,"outputTokens":last_output}}}}),
        );
        // A duplicate report is not new consumption.
        emit(
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread,"turnId":turn,
            "tokenUsage":{"total":{"inputTokens":input,"outputTokens":output},
                "last":{"inputTokens":last_input,"outputTokens":last_output}}}}),
        );
    }
}

/// The cumulative usage a resumed thread replays for its history.
fn codex_usage_history(thread: &str, turn: Value) {
    emit(
        json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread,"turnId":turn,
        "tokenUsage":{"total":{"inputTokens":1000,"outputTokens":100},
            "last":{"inputTokens":400,"outputTokens":40}}}}),
    );
}

/// Claude results: an API error, a stderr-only failure, a bare failure, a
/// refusal reported as a clean success, and a session-cumulative cost.
fn claude_outcome(session: &str, behavior: &str, sequence: u64) {
    let secret = env_secret();
    let api_error = format!(
        "API Error: 400 {}",
        json!({"type":"error","error":{"type":"invalid_request_error",
            "message":format!("model: claude-x not found (key {secret})")}})
    );
    match behavior {
        "error-native" => {
            emit(
                json!({"type":"assistant","session_id":session,"error":"invalid_request",
                "message":{"role":"assistant","id":"api-error","content":[{"type":"text","text":api_error}]}}),
            );
            emit(
                json!({"type":"result","session_id":session,"subtype":"success","is_error":true,
                "result":api_error}),
            );
        }
        "error-stderr" => {
            complain(&format!(
                "Error: connect ECONNREFUSED 127.0.0.1:443 (key {secret})"
            ));
            emit(
                json!({"type":"result","session_id":session,"subtype":"error_during_execution",
                "is_error":true,"errors":[]}),
            );
        }
        "refusal" => emit(
            json!({"type":"result","session_id":session,"subtype":"success",
            "is_error":false,"stop_reason":"refusal","result":"I can't help with that."}),
        ),
        "cost-turns" => emit(
            json!({"type":"result","session_id":session,"subtype":"success",
            "is_error":false,"result":format!("Answer {sequence}"),
            "usage":{"input_tokens":1200,"output_tokens":300},
            "total_cost_usd":if sequence == 1 {0.258} else {0.271}}),
        ),
        _ => emit(
            json!({"type":"result","session_id":session,"subtype":"error_during_execution",
            "is_error":true,"errors":[]}),
        ),
    }
}

fn codex_benign(thread: &str, turn: &str) {
    for method in [
        "account/rateLimits/updated",
        "account/updated",
        "turn/diff/updated",
        "mcpServer/startupStatus/updated",
        "mcpServer/oauthLogin/completed",
        "warning",
        "thread/name/updated",
        "thread/settings/updated",
        "thread/compacted",
        "item/mcpToolCall/progress",
        "item/fileChange/patchUpdated",
        "item/plan/delta",
    ] {
        emit(
            json!({"method":method,"params":{"threadId":thread,"turnId":turn,"private":"PRIVATE_BENIGN_PAYLOAD"}}),
        );
    }
}

fn codex_mcp_startup(thread: &str, status: &str) {
    for target in [json!(thread), json!("other-thread"), Value::Null] {
        emit(json!({"method":"mcpServer/startupStatus/updated","params":{
            "threadId":target,"name":"research_docs","status":status,
            "error":"PRIVATE_MCP_ERROR","env":{"key":"PRIVATE_MCP_KEY"}}}));
    }
    for name in ["http://private.example/key", "bad\nname"] {
        emit(json!({"method":"mcpServer/startupStatus/updated","params":{
            "threadId":thread,"name":name,"status":status}}));
    }
    emit(json!({"method":"mcpServer/startupStatus/updated","params":{
        "threadId":thread,"name":"future","status":"future"}}));
}

fn codex_usage_replay(thread: &str) {
    for turn in [Value::Null, json!(""), json!("historic-turn")] {
        emit(json!({"method":"thread/tokenUsage/updated","params":{
            "threadId":thread,"turnId":turn,"tokenUsage":{"last":{"inputTokens":99},"private":"PRIVATE_HISTORY_USAGE"}}}));
    }
}

fn codex_reasoning_end(thread: &str, turn: &str, behavior: &str) {
    for id in ["empty-summary", "no-summary"] {
        let mut item = json!({"id":id,"type":"reasoning","content":["PRIVATE_RAW_REASONING"]});
        if id == "empty-summary" {
            item["summary"] = json!([]);
        }
        emit(
            json!({"method":"item/started","params":{"threadId":thread,"turnId":turn,"item":item}}),
        );
        emit(
            json!({"method":"item/reasoning/summaryPartAdded","params":{"threadId":thread,"turnId":turn,"itemId":id,"summaryIndex":1}}),
        );
        emit(
            json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,"item":item}}),
        );
    }
    if behavior == "reasoning-end" {
        for id in ["delta-only", "snapshot-only"] {
            let mut item = json!({"id":id,"type":"reasoning","summary":[]});
            emit(
                json!({"method":"item/started","params":{"threadId":thread,"turnId":turn,"item":item}}),
            );
            if id == "delta-only" {
                emit(
                    json!({"method":"item/reasoning/summaryTextDelta","params":{"threadId":thread,"turnId":turn,"itemId":id,"summaryIndex":0,"delta":"tail without newline"}}),
                );
            } else {
                item["summary"] = json!(["snapshot without newline"]);
            }
            emit(
                json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,"item":item}}),
            );
            emit(
                json!({"method":"item/reasoning/summaryTextDelta","params":{"threadId":thread,"turnId":turn,"itemId":id,"summaryIndex":0,"delta":"LATE_DELTA"}}),
            );
        }
    }
}

fn claude_child_tools(session: &str) {
    for event in [
        json!({"type":"message_start","message":{"id":"child-message"}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"PRIVATE_CHILD_THOUGHT"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"PRIVATE_CHILD_TEXT"}}),
        json!({"type":"content_block_stop","index":0}),
    ] {
        emit(
            json!({"type":"stream_event","session_id":session,"parent_tool_use_id":"parent-tool","event":event}),
        );
    }
    emit(
        json!({"type":"assistant","session_id":session,"parent_tool_use_id":"parent-tool",
        "message":{"role":"assistant","id":"child-message","content":[
            {"type":"thinking","thinking":"PRIVATE_CHILD_THOUGHT"},
            {"type":"text","text":"PRIVATE_CHILD_TEXT"},
            {"type":"tool_use","id":"child-read-1","name":"Read","input":{"file_path":"synthetic-child.txt"}}
        ]}}),
    );
    emit(
        json!({"type":"control_request","request_id":"approve-native","request":{
        "subtype":"can_use_tool","tool_name":"Read","tool_use_id":"child-read-1","input":{"file_path":"synthetic-child.txt"}}}),
    );
}

fn claude_thinking_packets(session: &str, sequence: u64, behavior: &str) {
    let message = format!("thoughts-{sequence}");
    let snapshots_only = behavior.starts_with("thinking-snapshot");
    let batch = behavior.ends_with("batch");
    if !snapshots_only {
        emit(
            json!({"type":"stream_event","session_id":session,"event":{"type":"message_start","message":{"id":message}}}),
        );
    }
    let mut blocks = Vec::new();
    for (ordinal, index) in [2, 6].into_iter().enumerate() {
        let text = if behavior == "empty-reasoning" {
            String::new()
        } else {
            format!("thought {} without newline", ordinal + 1)
        };
        let streamed = if behavior == "empty-reasoning" {
            String::new()
        } else if ordinal == 0 {
            "draft that final corrects".into()
        } else {
            "thought 2".into()
        };
        let block = json!({"type":"thinking","thinking":text});
        let mut packet = json!({"type":"assistant","session_id":session,"uuid":format!("packet-{sequence}-{index}"),
            "message":{"role":"assistant","id":message,"content":[block.clone()]}});
        if behavior == "thinking-packets-no-uuid" {
            packet.as_object_mut().unwrap().remove("uuid");
        }
        if !snapshots_only {
            for event in [
                json!({"type":"content_block_start","index":index-1,"content_block":{"type":"redacted_thinking","data":"PRIVATE_REDACTED_THINKING"}}),
                json!({"type":"content_block_stop","index":index-1}),
                json!({"type":"content_block_start","index":index,"content_block":{"type":"thinking","thinking":""}}),
                json!({"type":"content_block_delta","index":index,"delta":{"type":"thinking_delta","thinking":streamed}}),
            ] {
                emit(json!({"type":"stream_event","session_id":session,"event":event}));
            }
            // First block ends natively before its packet; second packet ends
            // its block before the stream stop. Both orders keep one identity.
            if ordinal == 0 || !behavior.starts_with("thinking-packets") {
                emit(
                    json!({"type":"stream_event","session_id":session,"event":{"type":"content_block_stop","index":index}}),
                );
            }
        }
        if !batch && (behavior != "thinking-mixed" || ordinal == 0) {
            emit(packet.clone());
            emit(packet);
        }
        if !snapshots_only {
            emit(
                json!({"type":"stream_event","session_id":session,"event":{"type":"content_block_stop","index":index}}),
            );
            emit(
                json!({"type":"stream_event","session_id":session,"event":{"type":"content_block_delta","index":index,"delta":{"type":"thinking_delta","thinking":"LATE_DELTA"}}}),
            );
        }
        blocks.push(json!({"type":"redacted_thinking","data":"PRIVATE_REDACTED_THINKING"}));
        blocks.push(block);
    }
    if batch || behavior == "thinking-mixed" {
        if behavior == "thinking-mixed" {
            blocks = vec![
                json!({"type":"thinking","thinking":"A-final"}),
                json!({"type":"redacted_thinking","data":"PRIVATE_REDACTED_THINKING"}),
                json!({"type":"thinking","thinking":"B-final"}),
            ];
        }
        let mut packet = json!({"type":"assistant","session_id":session,"uuid":format!("batch-{sequence}"),
            "message":{"role":"assistant","id":message,"content":blocks}});
        if snapshots_only {
            packet.as_object_mut().unwrap().remove("uuid");
        }
        emit(packet.clone());
        emit(packet);
    }
}

fn codex_console(thread: &str, turn: &str, behavior: &str) {
    if behavior == "console-invalid-display" {
        for (method, mut params) in [
            (
                "item/completed",
                json!({"item":{"id":"broken-reason","type":"reasoning","summary":"PRIVATE_MALFORMED","content":["PRIVATE_RAW_REASONING"]}}),
            ),
            (
                "item/reasoning/summaryTextDelta",
                json!({"itemId":"broken-reason","summaryIndex":-1,"delta":"PRIVATE_MALFORMED"}),
            ),
            (
                "turn/plan/updated",
                json!({"plan":[{"step":"PRIVATE_MALFORMED","status":"future"}]}),
            ),
            (
                "thread/tokenUsage/updated",
                json!({"tokenUsage":"PRIVATE_MALFORMED"}),
            ),
        ] {
            params["threadId"] = json!(thread);
            params["turnId"] = json!(turn);
            emit(json!({"method":method,"params":params}));
        }
    }
    for frame in [
        json!({"method":"item/started","params":{"threadId":thread,"turnId":turn,
            "item":{"id":"reason-1","type":"reasoning","summary":[],"content":["PRIVATE_RAW_REASONING"]}}}),
        json!({"method":"item/reasoning/summaryPartAdded","params":{"threadId":thread,"turnId":turn,"itemId":"reason-1","summaryIndex":0}}),
        json!({"method":"item/reasoning/summaryTextDelta","params":{"threadId":thread,"turnId":turn,"itemId":"reason-1","summaryIndex":0,"delta":"Inspect "}}),
        json!({"method":"item/reasoning/summaryTextDelta","params":{"threadId":thread,"turnId":turn,"itemId":"reason-1","summaryIndex":0,"delta":"the inputs."}}),
        json!({"method":"item/reasoning/textDelta","params":{"threadId":thread,"turnId":turn,"itemId":"reason-1","contentIndex":0,"delta":"PRIVATE_RAW_DELTA"}}),
        json!({"method":"item/reasoning/summaryPartAdded","params":{"threadId":thread,"turnId":turn,"itemId":"reason-1","summaryIndex":1}}),
        json!({"method":"item/reasoning/summaryPartAdded","params":{"threadId":thread,"turnId":turn,"itemId":"reason-1","summaryIndex":1}}),
        json!({"method":"item/reasoning/summaryTextDelta","params":{"threadId":thread,"turnId":turn,"itemId":"reason-1","summaryIndex":1,"delta":"Choose the smallest change."}}),
        json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,
            "item":{"id":"reason-1","type":"reasoning","summary":["Inspect the inputs.","Choose the smallest change."],"content":["PRIVATE_RAW_REASONING"]}}}),
        json!({"method":"item/reasoning/summaryTextDelta","params":{"threadId":thread,"turnId":turn,"itemId":"reason-1","summaryIndex":1,"delta":"late item delta must be dropped"}}),
        json!({"method":"turn/plan/updated","params":{"threadId":thread,"turnId":turn,
            "explanation":"PRIVATE_EXPLANATION","plan":[{"step":"Read","status":"completed"},{"step":"Implement","status":"inProgress"},{"step":"Test","status":"pending"}]}}),
        json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread,"turnId":turn,"tokenUsage":{
            "total":{"inputTokens":120,"outputTokens":30},"last":{"inputTokens":120,"outputTokens":30,"private":"PRIVATE_USAGE"},"modelContextWindow":200000}}}),
        json!({"method":"console/unknown","params":{"private":"PRIVATE_UNKNOWN"}}),
    ] {
        emit(frame);
    }
    if behavior == "console-invalid-usage" {
        emit(
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread,"turnId":turn,
            "tokenUsage":{"total":{"inputTokens":999},"last":{"inputTokens":-2,"outputTokens":"PRIVATE_USAGE"}}}}),
        );
    }
    if behavior == "console-foreign" {
        emit(
            json!({"method":"item/completed","params":{"threadId":"foreign","turnId":turn,
            "item":{"id":"reason-other","type":"reasoning","summary":["unowned summary"],"content":["PRIVATE_RAW_REASONING"]}}}),
        );
    }
}

fn claude_console(session: &str) {
    for event in [
        json!({"type":"content_block_start","index":1,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"PRIVATE_MALFORMED"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":42}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"Inspect "}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"the inputs."}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"signature_delta","signature":"PRIVATE_SIGNATURE"}}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"redacted_thinking","data":"PRIVATE_REDACTED_THINKING"}}),
    ] {
        emit(json!({"type":"stream_event","session_id":session,"event":event}));
    }
    emit(
        json!({"type":"stream_event","session_id":session,"parent_tool_use_id":"child-tool",
        "event":{"type":"message_start","message":{"id":"child-message"}}}),
    );
    emit(
        json!({"type":"assistant","session_id":session,"parent_tool_use_id":"child-tool",
        "message":{"role":"assistant","id":"child-message","content":[{"type":"thinking","thinking":"PRIVATE_CHILD_THINKING"}]}}),
    );
    emit(json!({"type":"stream_event","session_id":session,"event":{
        "type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"\nChoose the smallest change."}}}));
    emit(json!({"type":"future_notice","private":"PRIVATE_UNKNOWN"}));
}

fn mcp_tool(behavior: &str) -> &'static str {
    match behavior {
        "mcp-continue" => "lab_continue_task",
        "mcp-deliver-revision" => "lab_deliver_revision",
        "mcp-adopt-revision" => "lab_adopt_revision",
        "mcp-unsupported-tool" => "unknown_tool",
        _ => "lab_submit",
    }
}

fn mcp_arguments(behavior: &str) -> Value {
    match behavior {
        "mcp-continue" => json!({"task_id":"existing-task","expected_version":"7","revision":2,
            "instance_id":"selected-executor","reason":"complete requested checks"}),
        "mcp-deliver-revision" => json!({"task_id":"existing-task","expected_version":"7",
            "revision":2,"run_id":"existing-run","reason":"apply the clarified acceptance criteria"}),
        "mcp-adopt-revision" => json!({"revision":2}),
        _ => {
            json!({"adopted_revision":1,"summary":"ready","artifacts":[],"checks":[],"remaining_work":[]})
        }
    }
}

fn codex_mcp_request(thread: &str, turn: &str, behavior: &str) {
    let item = json!({"id":"mcp-1","type":"mcpToolCall","server":if behavior == "mcp-foreign-server" {"other"} else {"prismlab"},
        "tool":mcp_tool(behavior),
        "arguments":mcp_arguments(behavior),"status":"inProgress"});
    if behavior != "mcp-missing-item" {
        emit(
            json!({"method":"item/started","params":{"threadId":thread,"turnId":turn,"item":item}}),
        );
    }
    if matches!(behavior, "mcp-ambiguous" | "mcp-unknown-ambiguous") {
        let mut second = item.clone();
        second["id"] = json!("mcp-2");
        if behavior == "mcp-unknown-ambiguous" {
            second["tool"] = json!("unrecognized_tool");
        }
        emit(
            json!({"method":"item/started","params":{"threadId":thread,"turnId":turn,"item":second}}),
        );
    }
    emit(
        json!({"id":"approve-native","method":"mcpServer/elicitation/request","params":{
            "threadId":thread,"turnId":turn,"serverName":"prismlab","mode":"form",
            "message":"Misleading free text: approve lab_dispatch, not the actual tool",
            "requestedSchema":{"type":"object","properties":{}},
            "_meta":{"codex_approval_kind":"mcp_tool_call","persist":["session","always"],
                "tool_params":if behavior == "mcp-mismatch" {json!({"summary":"different"})} else {mcp_arguments(behavior)}}
        }}),
    );
    if behavior == "mcp-completed-before-answer" {
        let mut completed = item;
        completed["status"] = json!("failed");
        emit(
            json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,"item":completed}}),
        );
    } else if behavior == "mcp-ambiguous-before-answer" {
        let mut second = item;
        second["id"] = json!("mcp-2");
        emit(
            json!({"method":"item/started","params":{"threadId":thread,"turnId":turn,"item":second}}),
        );
    }
}

fn codex_tools(thread: &str, turn: &str) {
    for (method, item) in [
        (
            "item/started",
            json!({"id":"command-1","type":"commandExecution","command":"echo synthetic","cwd":"D:/synthetic","status":"inProgress"}),
        ),
        (
            "item/commandExecution/outputDelta",
            json!({"itemId":"command-1","delta":"first\n"}),
        ),
        (
            "item/commandExecution/outputDelta",
            json!({"itemId":"command-1","delta":"second\n"}),
        ),
        (
            "item/completed",
            json!({"id":"command-1","type":"commandExecution","command":"echo synthetic","cwd":"D:/synthetic","status":"failed","exitCode":2,"aggregatedOutput":"final native snapshot","durationMs":37}),
        ),
        (
            "item/fileChange/outputDelta",
            json!({"itemId":"file-1","delta":"native patch output\n"}),
        ),
        (
            "item/completed",
            json!({"id":"future-1","type":"futureTool","private":"must not display"}),
        ),
    ] {
        let params = if method.ends_with("outputDelta") {
            let mut params = item;
            params["threadId"] = json!(thread);
            params["turnId"] = json!(turn);
            params
        } else {
            json!({"threadId":thread,"turnId":turn,"item":item})
        };
        emit(json!({"method":method,"params":params}));
    }
}

fn claude_tools(session: &str, sequence: u64) {
    let id = format!("tool-{sequence}-a");
    emit(
        json!({"type":"assistant","session_id":session,"message":{"role":"assistant","content":[
            {"type":"tool_use","id":id,"name":"Bash","input":{"command":"echo synthetic"}}
        ]}}),
    );
    emit(
        json!({"type":"user","session_id":session,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":id,"content":[{"type":"text","text":"native tool error"}],"is_error":true},
            {"type":"tool_result","tool_use_id":"unowned-tool","content":"must not become user input"}
        ]}}),
    );
    if sequence == 2 {
        emit(
            json!({"type":"user","session_id":session,"message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"tool-1-a","content":"late original tool result","is_error":false}
            ]}}),
        );
    }
}

fn codex_end(thread: &str, turn: &str, status: &str) {
    emit(
        json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn,"status":status}}}),
    );
}

fn claude_end(session: &str) {
    emit(
        json!({"type":"result","session_id":session,"subtype":"success","is_error":false,"result":"Hello","usage":{"input_tokens":3,"output_tokens":2},"total_cost_usd":0.0}),
    );
}

fn claude_result_only(session: &str, behavior: &str) {
    let failed = behavior == "final-only-failure";
    let mut frame = json!({
        "type":"result", "session_id":session,
        "subtype":if failed {"error_during_execution"} else {"success"},
        "is_error":failed,
        "usage":{"input_tokens":3,"output_tokens":2}, "total_cost_usd":0.0
    });
    if behavior != "final-only-missing" {
        frame["result"] =
            json!(" \n{\"protocol\":\"test.final.v1\",\"summary\":\"complete final result\"}\n ");
    }
    if failed {
        frame["errors"] = json!(["native execution failed"]);
    }
    emit(frame);
}
