//! Scripted Pi RPC peer. All commands and files belong to the local fixture.
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const SECRET: &str = "synthetic-pi-secret-never-visible";

fn record(name: &str, frame: &Value) {
    std::fs::write(name, frame.to_string()).unwrap();
}

fn raw(line: &str) {
    let mut output = io::stdout().lock();
    writeln!(output, "{line}").unwrap();
    output.flush().unwrap();
}

fn response(frame: &Value, success: bool, data: Value) {
    let response = if success {
        json!({"type":"response","id":frame["id"],"command":frame["type"],
            "success":true,"data":data})
    } else {
        json!({"type":"response","id":frame["id"],"command":frame["type"],
            "success":false,"error":SECRET})
    };
    super::emit(response);
}

fn assistant(text: &str, reason: &str) -> Value {
    json!({"role":"assistant","content":[{"type":"text","text":text}],
        "stopReason":reason,"errorMessage":SECRET,
        "usage":{"input":7,"output":3,"totalTokens":10}})
}

fn message_start() {
    super::emit(json!({"type":"message_start","message":{
        "role":"assistant","content":[],"stopReason":"pending"}}));
}

fn text_delta(index: u64, text: &str) {
    super::emit(json!({"type":"message_update","assistantMessageEvent":{
        "type":"text_delta","contentIndex":index,"delta":text}}));
}

fn text_end(index: u64, text: &str) {
    super::emit(json!({"type":"message_update","assistantMessageEvent":{
        "type":"text_end","contentIndex":index,"content":text}}));
}

fn thinking(index: u64, text: &str, delta: bool) {
    let mut event = json!({"contentIndex":index,"partial":{"model":SECRET},
        "type":if delta {"thinking_delta"} else {"thinking_end"}});
    event[if delta { "delta" } else { "content" }] = json!(text);
    super::emit(json!({"type":"message_update","assistantMessageEvent":event}));
}

fn assistant_hint(kind: &str) {
    super::emit(json!({"type":"message_update","assistantMessageEvent":{
        "type":kind,"contentIndex":0,"delta":SECRET,"toolCall":{"id":SECRET},
        "partial":{"secret":SECRET},"message":{"secret":SECRET}}}));
}

fn thinking_end_gated() {
    message_start();
    assistant_hint("start");
    assistant_hint("thinking_start");
    thinking(0, "", true);
    thinking(0, "", false);
    thinking(1, "", false);
    thinking(0, "No newline yet", true);
    thinking(0, "Native block finished", false);
    thinking(0, "late delta must be dropped", true);
    thinking(0, "", false);
    thinking(2, "Retain this text", true);
    thinking(2, "", false);
    gate("allow-reasoning-snapshot");
    let mut message = assistant("Answer", "stop");
    message["content"] = json!([
        {"type":"thinking","thinking":"Authoritative correction"},
        {"type":"text","text":"Answer"},
        {"type":"thinking","thinking":""},
        {"type":"thinking","thinking":""},
        {"type":"thinking","thinking":"Snapshot only"}
    ]);
    message_end(message.clone());
    agent_end(message, false);
    gate("allow-settled");
    settled(false);
}

fn console() {
    message_start();
    super::emit(json!({"type":"message_update","assistantMessageEvent":{
        "type":"thinking_start","contentIndex":0,"partial":{"secret":SECRET}}}));
    thinking(0, "Draft", true);
    thinking(0, " reasoning", true);
    thinking(0, "Revised reasoning", false);
    text_delta(1, "Answer");
    thinking(2, "Second thought", true);
    thinking(2, "Second thought", false);
    let mut message = assistant("", "stop");
    message["content"] = json!([
        {"type":"thinking","thinking":"Authoritative thought","thinkingSignature":SECRET},
        {"type":"text","text":"Answer"},
        {"type":"thinking","thinking":"Second thought","thinkingSignature":SECRET},
        {"type":"thinking","thinking":SECRET,"thinkingSignature":SECRET,"redacted":true},
        {"type":"thinking","thinking":"Snapshot only","thinkingSignature":SECRET}
    ]);
    message_end(message);
    // Same content index in a new message is a different reasoning item.
    message_start();
    thinking(0, "Next message", true);
    let mut message = assistant("", "stop");
    message["content"] = json!([
        {"type":"thinking","thinking":"Next message","thinkingSignature":SECRET},
        {"type":"text","text":" next"}
    ]);
    message_end(message.clone());
    agent_end(message, false);
    settled(false);
    thinking(0, SECRET, true);
}

fn message_end(message: Value) {
    super::emit(json!({"type":"message_end","message":message}));
}

fn agent_end(message: Value, will_retry: bool) {
    super::emit(json!({"type":"agent_end","messages":[message],"willRetry":will_retry}));
}

fn settled(aborted: bool) {
    super::emit(json!({"type":"agent_settled","aborted":aborted}));
}

fn answer(text: &str, reason: &str, settle: bool) {
    message_start();
    text_delta(0, text);
    text_end(0, text);
    let message = assistant(text, reason);
    message_end(message.clone());
    agent_end(message, false);
    if settle {
        settled(false);
    }
}

fn large_agent_end(behavior: &str) {
    let mut messages = Vec::new();
    for index in 0..9 {
        let id = format!("image-{index}");
        let result = json!({"role":"toolResult","toolCallId":id,"toolName":"read",
            "content":[{"type":"text","text":"Read image/png"},
                {"type":"image","mimeType":"image/png","data":"x".repeat(350 * 1024)}]});
        super::emit(json!({"type":"tool_execution_start","toolCallId":id,
            "toolName":"read","args":{"path":format!("figure-{index}.png")}}));
        super::emit(json!({"type":"tool_execution_end","toolCallId":id,
            "toolName":"read","isError":false,"result":result}));
        message_end(result.clone());
        messages.push(result);
    }
    let mut final_message = assistant("Report submitted; figures are registered.", "stop");
    message_end(final_message.clone());
    if behavior == "large-agent-end-error" {
        final_message["stopReason"] = json!("error");
        final_message["errorMessage"] = json!("Provider failed after the last message snapshot");
    } else if behavior == "large-agent-end-missing-stop" {
        final_message.as_object_mut().unwrap().remove("stopReason");
    }
    messages.push(final_message);
    // Native Pi replays this entire low-level run, including every image,
    // after the authoritative individual message/tool events above.
    let aggregate = json!({"type":"agent_end","messages":messages,"willRetry":false});
    assert!(aggregate.to_string().len() > 3 * 1024 * 1024);
    super::emit(aggregate.clone());
    if behavior == "large-agent-end" {
        super::emit(aggregate);
        gate("allow-settled");
    }
    settled(false);
}

fn gate(name: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::path::Path::new(name).exists() {
        if Instant::now() >= deadline {
            std::process::exit(97);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn orphan() -> Child {
    Command::new(std::env::current_exe().unwrap())
        .arg("pi-child")
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// Started through a catalog recipe (`--mode rpc --session-id UUID -e FILE
/// [--model M]`) instead of with a behavior argument: records what it was
/// given and reports a session file below its working directory that the
/// first prompt creates, as Pi writes its session record lazily. The
/// behavior comes from an optional `pi-behavior.txt` in that directory.
pub fn catalog() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let extension = args
        .iter()
        .position(|argument| argument == "-e")
        .and_then(|index| args.get(index + 1))
        .and_then(|path| std::fs::read_to_string(path).ok());
    record(
        "pi-launch.json",
        &json!({"args":args,"extension":extension,
            "bridge_url":std::env::var("PRISMLAB_BRIDGE_URL").ok(),
            "bridge_token":std::env::var("PRISMLAB_BRIDGE_TOKEN").ok()}),
    );
    let behavior = std::fs::read_to_string("pi-behavior.txt").unwrap_or_default();
    serve(behavior.trim(), true);
}

pub fn run(behavior: &str) {
    serve(behavior, false);
}

fn serve(behavior: &str, catalog: bool) {
    let _child = (behavior == "stubborn").then(orphan);
    let session = std::env::args()
        .skip_while(|argument| argument != "--session-id")
        .nth(1)
        .unwrap();
    let session_file = std::env::current_dir()
        .unwrap()
        .join("pi-sessions")
        .join(format!("{session}.jsonl"));
    let mut prompts = 0_u64;
    let mut question_stopped = false;
    let mut question_responses = 0;
    let mut pending_commands = None;
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let frame: Value = serde_json::from_str(&line).unwrap();
        let mut commands = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("pi-commands.log")
            .unwrap();
        writeln!(commands, "{}", frame["type"].as_str().unwrap()).unwrap();
        match frame["type"].as_str() {
            Some("get_state") => {
                record("pi-state-request.json", &frame);
                if behavior == "handshake-silent" {
                    continue;
                }
                if behavior == "handshake-error" {
                    response(&frame, false, Value::Null);
                    continue;
                }
                let mut data = json!({"sessionId":session,"isStreaming":false,
                    "isCompacting":false,"pendingMessageCount":0,"messageCount":0});
                let record = std::env::current_dir().unwrap().join("pi-resume.jsonl");
                if record.exists() {
                    data["sessionFile"] = json!(record);
                }
                if catalog {
                    data["sessionFile"] = json!(session_file);
                }
                match behavior {
                    "wrong-session" => {
                        data["sessionId"] = json!("12345678-1234-4234-8234-123456789abc")
                    }
                    "busy-streaming" => data["isStreaming"] = json!(true),
                    "busy-compacting" => data["isCompacting"] = json!(true),
                    "busy-queue" => data["pendingMessageCount"] = json!(1),
                    "wrong-record" => {
                        data["sessionFile"] = json!(record.with_file_name("other.jsonl"))
                    }
                    "bad-state" => data["isStreaming"] = json!("not-a-boolean"),
                    // A full Pi Model object: only `id`/`provider` are kept.
                    "model" => {
                        data["model"] = json!({"id":"claude-opus-5-5","name":SECRET,
                            "provider":"magpie","baseUrl":format!("http://{SECRET}.invalid"),
                            "cost":{"input":3.0}})
                    }
                    "bad-model" => data["model"] = json!({"id":"line\nbreak","provider":7}),
                    "usage-unpriced" => {
                        data["model"] =
                            json!({"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}})
                    }
                    "usage-priced-zero" => {
                        data["model"] =
                            json!({"cost":{"input":1,"output":0,"cacheRead":0,"cacheWrite":0}})
                    }
                    _ => {}
                }
                response(&frame, true, data);
            }
            Some("get_commands") => {
                record("pi-commands-request.json", &frame);
                match behavior {
                    "skills-silent" => {}
                    "skills-late" => pending_commands = Some(frame),
                    "skills-exit" => return,
                    "skills-failed" => response(&frame, false, Value::Null),
                    "skills-invalid" => response(&frame, true, json!({"commands":7})),
                    "skills-wrong-command" => super::emit(
                        json!({"type":"response","id":frame["id"],"command":"prompt","success":true,"data":{"commands":[]}}),
                    ),
                    "skills-valid" => {
                        super::emit(
                            json!({"type":"response","id":"pi-3","command":"get_commands","success":true,"data":{"commands":[]}}),
                        );
                        response(
                            &frame,
                            true,
                            json!({"commands":[
                                {"source":"extension","name":SECRET,"description":SECRET},
                                {"source":"prompt","name":SECRET},
                                {"source":"skill","name":"skill:literature-review","description":SECRET,"sourceInfo":{"scope":"project","origin":"top-level","path":SECRET,"source":SECRET,"baseDir":SECRET}},
                                {"source":"skill","name":"skill:statistics","sourceInfo":{"scope":"user","origin":"package","changelogPath":SECRET}}
                            ]}),
                        );
                        // Even a malformed duplicate belongs to the settled
                        // observation request, not to an execution command.
                        super::emit(
                            json!({"type":"response","id":frame["id"],"command":"prompt","success":"PRIVATE_DUPLICATE"}),
                        );
                    }
                    _ => response(&frame, true, json!({"commands":[]})),
                }
            }
            Some("prompt") => {
                prompts += 1;
                if prompts == 2
                    && let Some(request) = pending_commands.take()
                {
                    response(
                        &request,
                        true,
                        json!({"commands":[{"source":"skill","name":"skill:late"}]}),
                    );
                }
                record("pi-prompt.json", &frame);
                if catalog {
                    std::fs::create_dir_all(session_file.parent().unwrap()).unwrap();
                    let mut file = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&session_file)
                        .unwrap();
                    writeln!(file, "{}", json!({"type":"message","prompt":prompts})).unwrap();
                }
                if behavior == "ack-gated" {
                    gate("allow-prompt");
                }
                if behavior == "rejected" {
                    response(&frame, false, Value::Null);
                    continue;
                }
                if behavior == "unknown-id" {
                    super::emit(
                        json!({"type":"response","id":"foreign-id","command":"prompt",
                        "success":false,"error":SECRET}),
                    );
                    continue;
                }
                if behavior == "wrong-command" {
                    super::emit(
                        json!({"type":"response","id":frame["id"],"command":"get_state",
                        "success":true,"data":{"secret":SECRET}}),
                    );
                    continue;
                }
                if behavior == "handled" || behavior == "queued" {
                    if behavior == "handled" {
                        // An input handler may start independent extension work
                        // before replying; none of it is this Lab prompt's run.
                        super::emit(json!({"type":"extension_independent_work","secret":SECRET}));
                    }
                    response(&frame, true, json!({"disposition":behavior}));
                    continue;
                }
                if behavior == "events-before-ack" {
                    message_start();
                    text_delta(0, "early text");
                    gate("allow-prompt");
                }
                if behavior == "thinking-before-ack" {
                    message_start();
                    thinking(0, "Early thought", true);
                    gate("allow-prompt");
                }
                response(
                    &frame,
                    true,
                    if behavior == "legacy" {
                        Value::Null
                    } else {
                        json!({"disposition":"started"})
                    },
                );
                super::emit(json!({"type":"agent_start"}));
                match behavior {
                    "large-agent-end" | "large-agent-end-error" | "large-agent-end-missing-stop" => {
                        large_agent_end(behavior);
                    }
                    "console" => console(),
                    "thinking-end-gated" => thinking_end_gated(),
                    "assistant-lifecycle" => {
                        message_start();
                        for kind in ["start", "text_start", "thinking_start", "toolcall_start", "toolcall_delta", "toolcall_end", "done"] {
                            assistant_hint(kind);
                        }
                        text_delta(0, "Known answer");
                        text_end(0, "Known answer");
                        let message = assistant("Known answer", "stop");
                        message_end(message.clone());
                        agent_end(message, false);
                        settled(false);
                    }
                    behavior if behavior.starts_with("usage-") => {
                        let mut message = assistant("Usage answer", "stop");
                        message["usage"]["cost"] = match behavior {
                            "usage-positive" => json!({"total":0.017,"metadata":SECRET}),
                            "usage-zero" | "usage-unpriced" | "usage-priced-zero" => json!({"total":0}),
                            "usage-negative" => json!({"total":-0.01}),
                            "usage-string" => json!({"total":"0.017"}),
                            _ => json!({"metadata":SECRET}),
                        };
                        message_end(message.clone());
                        agent_end(message, false);
                        settled(false);
                    }
                    "thinking-malformed-index" | "thinking-malformed-text" => {
                        message_start();
                        super::emit(json!({"type":"message_update","assistantMessageEvent":{
                            "type":"thinking_delta","contentIndex":if behavior=="thinking-malformed-index" {json!(-1)} else {json!(0)},
                            "delta":if behavior=="thinking-malformed-text" {json!({"secret":SECRET})} else {json!("text")}}}));
                        answer("Answer after malformed thought", "stop", true);
                    }
                    "thinking-malformed-snapshot" => {
                        let mut message = assistant("Answer after malformed thought", "stop");
                        message["content"].as_array_mut().unwrap().push(json!({"type":"thinking","thinking":false}));
                        message_end(message.clone());
                        agent_end(message, false);
                        settled(false);
                    }
                    "thinking-redacted" => {
                        message_start();
                        for event_type in ["thinking_delta", "thinking_end"] {
                            super::emit(json!({"type":"message_update","assistantMessageEvent":{
                                "type":event_type,"contentIndex":0,"delta":SECRET,"content":SECRET,
                                "partial":{"content":[{"type":"thinking","thinkingSignature":SECRET,"redacted":true}]}}}));
                        }
                        answer("Visible answer", "stop", true);
                    }
                    "thinking-before-ack" => {
                        let mut message = assistant("Answer", "stop");
                        message["content"] = json!([
                            {"type":"thinking","thinking":"Early thought"},
                            {"type":"text","text":"Answer"}
                        ]);
                        message_end(message.clone());
                        agent_end(message, false);
                        settled(false);
                    }
                    "hold" | "abort-gated" | "abort-error" => {
                        message_start();
                        text_delta(0, "Working");
                    }
                    "settle-gated" => {
                        answer("Finished low-level run", "stop", false);
                        gate("allow-settled");
                        settled(false);
                    }
                    "tools" | "tool-error" | "tool-after-text" => {
                        answer("Before tool", "toolUse", false);
                        super::emit(json!({"type":"tool_execution_start","toolCallId":"call-1",
                            "toolName":"read","args":{"path":"file.txt"}}));
                        super::emit(json!({"type":"tool_execution_update","toolCallId":"call-1",
                            "toolName":"read","args":{"path":"file.txt"},
                            "partialResult":{"content":[{"type":"text","text":"partial output"}]}}));
                        if behavior == "tool-after-text" {
                            answer("Not after the last tool event", "stop", false);
                        }
                        super::emit(json!({"type":"tool_execution_end","toolCallId":"call-1",
                            "toolName":"read","result":{"content":[{"type":"text","text":"complete output"}]},
                            "isError":behavior=="tool-error","durationMs":17}));
                        if behavior == "tool-after-text" {
                            settled(false);
                        } else {
                            answer("After tool", "stop", true);
                        }
                    }
                    "block-snapshots" => {
                        message_start();
                        text_delta(0, "draft");
                        text_end(0, "revised");
                        text_delta(1, " tail");
                        text_end(1, " tail");
                        let message = json!({"role":"assistant","content":[
                            {"type":"text","text":"revised"},{"type":"text","text":" tail"}],
                            "stopReason":"stop"});
                        message_end(message.clone());
                        agent_end(message, false);
                        settled(false);
                    }
                    "result-overflow" => {
                        message_start();
                        // Cross the 8 MiB result cache cap without crossing
                        // the transport's 1 MiB per-record limit.
                        let chunk = "x".repeat(128 * 1024);
                        for _ in 0..65 {
                            text_delta(0, &chunk);
                        }
                        text_end(0, "Short block snapshot after overflow");
                        let message = assistant("Authoritative short answer", "stop");
                        message_end(message.clone());
                        agent_end(message, false);
                        settled(false);
                    }
                    "unicode" => answer("left\u{2028}right\u{2029}end", "stop", true),
                    "malformed" => raw(&format!("{{ malformed {SECRET}")),
                    "oversized" => raw(&json!({"type":"unknown","payload":format!("{SECRET}{}", "x".repeat(8192))}).to_string()),
                    "unknown" => {
                        super::emit(json!({"type":"some_future_event","payload":{"secret":SECRET}}));
                        assistant_hint("some_future_assistant_event");
                        answer("Known answer", "stop", true);
                    }
                    "ui" | "ui-unknown" => {
                        for id in ["ui-1", "ui-2"] {
                            super::emit(json!({"type":"extension_ui_request","id":id,
                                "method":if behavior=="ui" {"confirm"} else {"unknown-dialog"},
                                "title":SECRET,"message":SECRET}));
                        }
                    }
                    "question-select" | "question-input" | "question-malformed" | "question-sequence" | "question-timeout" | "question-secret" | "question-duplicate" => {
                        super::emit(json!({"type":"tool_execution_start","toolCallId":"ask-1",
                            "toolName":"ask_user_question","args":{"questions":[{"question":"重试吗？"}]}}));
                        let mut request = json!({"type":"extension_ui_request","id":"question-1",
                            "method":"select","title":"[重试决策] 是否重试同一任务？",
                            "options":["1. 重试 — 同一任务新 Run","2. 不重试 — 如实结束","3. Type something."]});
                        if behavior == "question-input" {
                            request = json!({"type":"extension_ui_request","id":"question-1",
                                "method":"input","title":"请输入选择的编号，或自定义答复","placeholder":"1,3"});
                        } else if behavior == "question-malformed" {
                            request["options"] = json!([{"label":SECRET}]);
                        } else if behavior == "question-timeout" {
                            request["timeout"] = json!(1000);
                        } else if behavior == "question-secret" {
                            request["title"] = json!(super::env_secret());
                        }
                        super::emit(request.clone());
                        if behavior == "question-duplicate" { super::emit(request); }
                    }
                    "ui-notifications" => {
                        for repeat in 0..2 {
                            for method in ["setStatus", "notify", "setWidget", "setTitle", "set_editor_text"] {
                                super::emit(json!({"type":"extension_ui_request",
                                    "id":format!("ui-{prompts}-{repeat}-{method}"),"method":method,
                                    "statusKey":SECRET,"statusText":SECRET,"message":SECRET,
                                    "widgetKey":SECRET,"widgetLines":[SECRET],"title":SECRET,"text":SECRET}));
                            }
                        }
                        answer(&format!("Answer {prompts}"), "stop", false);
                        gate(&format!("allow-settled-{prompts}"));
                        settled(false);
                    }
                    "ui-missing-id" | "ui-invalid-id" => {
                        let mut request = json!({"type":"extension_ui_request",
                            "method":"unknown-dialog","message":SECRET});
                        if behavior == "ui-invalid-id" {
                            request["id"] = json!("");
                        }
                        super::emit(request);
                    }
                    "exit" | "exit-orphan" => {
                        answer("Output before exit", "stop", false);
                        let _child = (behavior == "exit-orphan").then(orphan);
                        std::process::exit(3);
                    }
                    "retry" => {
                        message_start();
                        text_delta(0, "Retryable result");
                        let message = assistant("Retryable result", "error");
                        message_end(message.clone());
                        agent_end(message, true);
                        super::emit(json!({"type":"auto_retry_start","attempt":1,"maxAttempts":3,
                            "delayMs":0,"errorMessage":SECRET}));
                        answer("Successful retry", "stop", true);
                    }
                    "error" | "length" | "pending" | "deferred" | "aborted" => answer("Terminal result", behavior, true),
                    "error-native" | "error-stderr" | "error-none" => {
                        if behavior == "error-stderr" {
                            super::complain("Error: provider connection reset by peer");
                        }
                        message_start();
                        let mut message = json!({"role":"assistant","content":[],"stopReason":"error"});
                        if behavior == "error-native" {
                            message["errorMessage"] = json!(format!(
                                "429 Too Many Requests: rate limit exceeded for key {}",
                                super::env_secret()
                            ));
                        }
                        message_end(message.clone());
                        agent_end(message, false);
                        settled(false);
                    }
                    "empty" => {
                        let message = assistant("", "stop");
                        message_end(message.clone());
                        agent_end(message, false);
                        settled(false);
                    }
                    "events-before-ack" => {
                        let message = assistant("early text", "stop");
                        message_end(message.clone());
                        agent_end(message, false);
                        settled(false);
                    }
                    _ => answer(&format!("Answer {prompts}"), "stop", true),
                }
            }
            Some("abort") => {
                record("pi-abort.json", &frame);
                // A control receipt cannot substitute for settlement evidence.
                response(&frame, true, Value::Null);
                if behavior.starts_with("question-") {
                    question_stopped = true;
                    continue;
                }
                if behavior == "abort-gated" {
                    gate("allow-settled");
                }
                // `abort-error`: the run settles with an error, not aborted.
                let aborted = behavior != "abort-error";
                let message = assistant("Working", if aborted { "aborted" } else { "error" });
                message_end(message.clone());
                agent_end(message, false);
                settled(aborted);
            }
            Some("extension_ui_response") => {
                record("pi-ui-response.json", &frame);
                if behavior.starts_with("question-") {
                    question_responses += 1;
                    if behavior == "question-sequence"
                        && question_responses < 3
                        && frame["cancelled"] != true
                    {
                        let request = if question_responses == 1 {
                            json!({"type":"extension_ui_request","id":"question-2","method":"input","title":"Type your answer:","placeholder":""})
                        } else {
                            json!({"type":"extension_ui_request","id":"question-3","method":"input","title":"选择所有适用项：1. A 2. B 3. C；用逗号分隔编号，或自定义答复","placeholder":"1,3"})
                        };
                        super::emit(request);
                        continue;
                    }
                    let text = if frame["cancelled"] == true {
                        "User declined to answer questions".to_owned()
                    } else {
                        format!("User has answered: {}", frame["value"].as_str().unwrap())
                    };
                    super::emit(json!({"type":"tool_execution_end","toolCallId":"ask-1",
                        "toolName":"ask_user_question","result":{"content":[{"type":"text","text":text}]},
                        "isError":false}));
                    answer(
                        "Continued after actual answer",
                        if question_stopped { "aborted" } else { "stop" },
                        true,
                    );
                }
            }
            _ => {}
        }
    }
    if behavior == "stubborn" {
        std::thread::sleep(Duration::from_secs(25));
    }
}
