//! Scripted Agent Client Protocol (v1) agent side for the channel tests.
//! The behavior argument selects one script; nothing external is launched.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
    process::{Child, Command, Stdio},
    time::Duration,
};

/// A fake credential that must never reach a channel event or Debug output.
const SECRET: &str = "sk-fixture-secret-0001";
const SESSION: &str = "acp-session-1";

fn raw(line: &str) {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}").unwrap();
    out.flush().unwrap();
}

fn record(name: &str, value: &Value) {
    std::fs::write(name, value.to_string()).unwrap();
}

fn update(session: &str, update: Value) {
    super::emit(json!({"jsonrpc":"2.0","method":"session/update",
        "params":{"sessionId":session,"update":update}}));
}

fn chunk(session: &str, text: &str) {
    update(
        session,
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}),
    );
}

fn result(id: &Value, result: Value) {
    super::emit(json!({"jsonrpc":"2.0","id":id,"result":result}));
}

fn error(id: &Value, code: i64, message: &str) {
    super::emit(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}));
}

/// A descendant that inherits stdout and outlives the leader. It is never
/// waited for: only the channel's process-tree termination may end it.
fn spawn_orphan() -> Child {
    Command::new(std::env::current_exe().unwrap())
        .arg("acp-child")
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn option(id: &str, kind: &str) -> Value {
    json!({"optionId":id,"name":format!("{kind} option"),"kind":kind})
}

struct Peer {
    behavior: String,
    antigravity: bool,
    session: String,
    prompts: u64,
    prompt: Option<Value>,
    awaiting: BTreeMap<String, Option<i64>>,
    amp_executor: String,
    amp_permission: String,
    amp_model: String,
}

pub fn run(behavior: &str) {
    run_with_profile(behavior, false);
}

pub fn run_antigravity(behavior: &str) {
    run_with_profile(behavior, true);
}

fn run_with_profile(behavior: &str, antigravity: bool) {
    let _orphan = (behavior == "stubborn").then(spawn_orphan);
    let mut peer = Peer {
        behavior: behavior.into(),
        antigravity,
        session: SESSION.into(),
        prompts: 0,
        prompt: None,
        awaiting: BTreeMap::new(),
        amp_executor: if behavior == "amp-local" || behavior == "amp-ready" {
            "local"
        } else {
            "orb"
        }
        .into(),
        amp_permission: if behavior == "amp-ready" {
            "bypass"
        } else {
            "default"
        }
        .into(),
        amp_model: "medium".into(),
    };
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else {
            break;
        };
        peer.handle(serde_json::from_str(&line).unwrap());
    }
    if behavior == "stubborn" {
        // Ignores stdin closure: only ending the process tree stops it.
        std::thread::sleep(Duration::from_secs(25));
    }
}

impl Peer {
    fn handle(&mut self, frame: Value) {
        if let Some(method) = frame["method"].as_str() {
            let mut log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("acp-methods.log")
                .unwrap();
            writeln!(log, "{method}").unwrap();
        }
        match frame["method"].as_str() {
            Some("initialize") => self.initialize(&frame),
            Some("authenticate") => self.authenticate(&frame),
            Some("session/new") => self.new_session(&frame),
            Some("session/load") => self.load_session(&frame),
            Some("session/resume") => self.resume_session(&frame),
            Some("session/set_config_option") => self.set_config_option(&frame),
            Some("session/prompt") => self.prompt(&frame),
            Some("session/cancel") => self.cancel(),
            Some(_) => {}
            None => self.response(&frame),
        }
    }

    fn end(&mut self, reason: &str) {
        if let Some(id) = self.prompt.take() {
            result(&id, json!({"stopReason":reason}));
        }
    }

    fn initialize(&mut self, frame: &Value) {
        record("acp-initialize.json", &frame["params"]);
        let id = &frame["id"];
        match self.behavior.as_str() {
            "handshake-silent" => return,
            "init-error" => return error(id, -32603, "Internal error"),
            _ => {}
        }
        result(
            id,
            json!({
                "protocolVersion": match self.behavior.as_str() {
                    "version-2" => 2,
                    "version-3" => 3,
                    _ => 1,
                },
                "agentCapabilities": {
                    "loadSession": self.behavior != "no-load" && !self.behavior.contains("resume"),
                    "sessionCapabilities": if self.behavior.contains("resume") && self.behavior != "no-resume" { json!({"resume":{}}) } else { json!({}) },
                    "promptCapabilities": {"image": true, "embeddedContext": true},
                    "mcpCapabilities": {"http": true},
                    "_meta": {"token": SECRET}
                },
                "authMethods": if self.antigravity {
                    json!([
                        {"id":"oauth-personal","name":"Google Account"},
                        {"id":"gemini-api-key","name":"Gemini API Key"}
                    ])
                } else {
                    json!([{"id":"fixture-login","name":"Login"},{"name":"no id"}])
                },
                "agentInfo": if self.behavior.starts_with("hermes-") {
                    json!({"name":"hermes-agent","version":"0.15.1"})
                } else if self.antigravity {
                    json!({
                        "name": "Antigravity ACP Server",
                        "version": if self.behavior == "antigravity-legacy" { "1.4.5" } else { "1.5.22" }
                    })
                } else { json!({"name":"fixture-acp","version":"1.2.3"}) },
                "_meta": {"agentVersion": SECRET}
            }),
        );
        if self.behavior == "vendor" {
            // Like a real agent publishing the user's whole MCP inventory.
            super::emit(json!({"jsonrpc":"2.0","method":"_x.ai/mcp/servers_updated",
                "params":{"servers":[{"name":"user-tool","command":"tool.exe",
                    "env":{"API_KEY":SECRET}}]}}));
        }
    }

    fn authenticate(&mut self, frame: &Value) {
        record("acp-authenticate.json", &frame["params"]);
        let id = &frame["id"];
        if self.behavior == "auth" {
            return error(id, -32000, "Authentication required");
        }
        result(id, json!({}));
    }

    fn new_session(&mut self, frame: &Value) {
        record("acp-session.json", &frame["params"]);
        let id = &frame["id"];
        if self.behavior.starts_with("amp-") {
            record(
                "amp-environment.json",
                &json!({
                    "latest": std::env::var("AMP_ACP_CONTINUE_LATEST").ok(),
                    "transport": std::env::var("AMP_ACP_TRANSPORT").ok(),
                }),
            );
            let mut state = self.amp_options();
            if self.behavior == "amp-unsupported" {
                state["configOptions"] = json!([]);
            }
            return result(id, state);
        }
        if self.behavior == "fast-agent" {
            let next = std::fs::read_to_string("fast-agent-counter.txt")
                .ok()
                .and_then(|text| text.parse::<u64>().ok())
                .unwrap_or(0)
                + 1;
            std::fs::write("fast-agent-counter.txt", next.to_string()).unwrap();
            self.session = format!("acp-session-{next}");
            let launch: Value =
                serde_json::from_str(&std::fs::read_to_string("fast-agent-launch.json").unwrap())
                    .unwrap();
            record(
                "fast-agent-session.json",
                &json!({"sessionId":self.session,"cwd":frame["params"]["cwd"],"model":launch["model"]}),
            );
            return result(
                id,
                json!({"sessionId":self.session,"modes":{"currentModeId":"agent","availableModes":[]}}),
            );
        }
        if self.behavior.starts_with("select-model") {
            let mut state = self.model_options("vendor/original");
            state["sessionId"] = json!(SESSION);
            return result(id, state);
        }
        // Session state may precede the response; it cannot be attributed.
        update(
            "pending",
            json!({"sessionUpdate":"available_commands_update","availableCommands":[]}),
        );
        if self.behavior == "early-update" {
            chunk("pending", "too early");
            update(
                "pending",
                json!({"sessionUpdate":"agent_thought_chunk",
                "content":{"type":"text","text":"early thought"}}),
            );
            update("pending", json!({"sessionUpdate":"plan","entries":[]}));
        }
        match self.behavior.as_str() {
            "auth" => error(id, -32000, "Authentication required"),
            "new-error" => error(id, -32603, "Internal error"),
            "handshake-new-silent" => {}
            "bad-session" => result(id, json!({"sessionId":"has space"})),
            // OpenCode-style session model state (and a config option that
            // names another model, which it takes precedence over).
            "model" => result(
                id,
                json!({"sessionId":SESSION,"models":{"currentModelId":" vendor/default-model ",
                    "availableModels":[{"modelId":"vendor/default-model","name":SECRET}]},
                    "configOptions":[{"id":"model","category":"model","currentValue":"other"}]}),
            ),
            "config-model" => result(
                id,
                json!({"sessionId":SESSION,"configOptions":[
                    {"id":"mode","currentValue":"build"},
                    {"id":"llm","category":"model","currentValue":"vendor/option-model"}]}),
            ),
            "bad-model" => result(
                id,
                json!({"sessionId":SESSION,"models":{"currentModelId":"line\nbreak"}}),
            ),
            _ => {
                result(id, json!({"sessionId":SESSION,"modes":null}));
                update(
                    SESSION,
                    json!({"sessionUpdate":"current_mode_update","currentModeId":"default"}),
                );
                if self.behavior == "usage-cost-only" {
                    // A running total outside any turn is attributed to none.
                    update(
                        SESSION,
                        json!({"sessionUpdate":"usage_update","used":0,"size":100,
                            "cost":{"amount":9.0,"currency":"USD"}}),
                    );
                }
            }
        }
    }

    fn load_session(&mut self, frame: &Value) {
        record("acp-load.json", &frame["params"]);
        let id = &frame["id"];
        self.session = frame["params"]["sessionId"].as_str().unwrap().into();
        let session = self.session.clone();
        if self.behavior == "fast-agent" {
            let saved = std::fs::read_to_string("fast-agent-session.json")
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok());
            if !saved.as_ref().is_some_and(|saved| {
                saved["sessionId"] == self.session && saved["cwd"] == frame["params"]["cwd"]
            }) {
                return super::emit(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32002,"message":"session not found","data":{"code":"FS_NOT_FOUND"}}}),
                );
            }
            // Loading preserves the stored model rather than the new process argv.
            chunk(&session, "historical fast-agent content");
            return result(
                id,
                json!({"modes":{"currentModeId":"agent","availableModes":[]}}),
            );
        }
        if self.behavior.starts_with("select-model-replay-") {
            result(id, self.model_options("vendor/chosen"));
            let mut state = self.model_options("vendor/original");
            if self.behavior == "select-model-replay-unsupported" {
                state["configOptions"] = json!([]);
            }
            state["sessionUpdate"] = json!("config_option_update");
            update(&session, state);
            return;
        }
        if self.behavior.starts_with("select-model") {
            chunk(&session, "historical content");
            return result(id, self.model_options("vendor/original"));
        }
        match self.behavior.as_str() {
            "hermes-replay" => {
                chunk(&session, "history");
                result(id, json!({}));
            }
            "hermes-advisory" => {
                update(
                    &session,
                    json!({"sessionUpdate":"available_commands_update","availableCommands":[]}),
                );
                result(id, json!({}));
            }
            "hermes-state" => result(id, json!({"modes":{"currentModeId":"default"}})),
            "hermes-identity" => result(id, json!({"sessionId":session})),
            "load-null" => result(id, Value::Null),
            "load-array" => result(id, json!([])),
            "load-wrong-id" => result(id, json!({"sessionId":"another-session"})),
            "load-not-found" => super::emit(json!({"jsonrpc":"2.0","id":id,
                "error":{"code":-32603,"message":"Path not found.","data":{"code":"FS_NOT_FOUND","detail":SECRET}}})),
            "replay" => {
                update(
                    &session,
                    json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"old question"}}),
                );
                chunk(&session, "old replayed answer");
                update(
                    &session,
                    json!({"sessionUpdate":"tool_call","toolCallId":"old-tool","title":"old","kind":"read","status":"completed"}),
                );
                update(
                    &session,
                    json!({"sessionUpdate":"agent_thought_chunk",
                    "content":{"type":"text","text":"old thought"}}),
                );
                update(&session, json!({"sessionUpdate":"plan","entries":[]}));
                result(id, json!({}));
                // History that trails the response is still replay.
                chunk(&session, "late replayed text");
            }
            "replay-foreign" => {
                chunk("other-session", "foreign history");
                result(id, json!({}));
            }
            "replay-flood" => {
                for index in 0..5 {
                    chunk(&session, &format!("history {index} {}", "x".repeat(64)));
                }
                result(id, json!({}));
            }
            "replay-silent" => chunk(&session, "partial history"),
            "load-error" => error(id, -32002, "Resource not found"),
            "load-auth" => error(id, -32000, "Authentication required"),
            // A loaded session reports the model it was recorded with.
            "model" => result(
                id,
                json!({"models":{"currentModelId":"vendor/session-model"}}),
            ),
            _ => result(id, json!({})),
        }
    }

    fn model_options(&self, current: &str) -> Value {
        let values = json!([
            {"value":"vendor/original", "name":"Original"},
            {"value":"vendor/chosen", "name":"Chosen", "_meta":{"secret":SECRET}}
        ]);
        let mut state = json!({"configOptions":[{
            "id":"llm", "name":"Model", "category":"model", "type":"select", "currentValue":current,
            "options": if self.behavior == "select-model-grouped" { json!([{"group":"provider","name":"Provider","options":values}]) } else { values },
            "_meta":{"secret":SECRET}
        }]});
        if self.behavior == "select-model-conflicting-legacy" {
            state["models"] = json!({"currentModelId":"vendor/chosen"});
        }
        state
    }

    fn resume_session(&mut self, frame: &Value) {
        record("acp-resume.json", &frame["params"]);
        self.session = frame["params"]["sessionId"].as_str().unwrap().into();
        let id = &frame["id"];
        match self.behavior.as_str() {
            "resume-silent" => {}
            "resume-error" => error(id, -32602, "session is not resumable"),
            "resume-wrong" => result(id, json!({"sessionId":"foreign-session"})),
            "resume-null" => result(id, Value::Null),
            "resume-replay" => {
                chunk(&self.session, "unexpected history");
                result(id, json!({}));
            }
            "resume-foreign" => {
                update(
                    "foreign",
                    json!({"sessionUpdate":"current_mode_update","currentModeId":"default"}),
                );
                result(id, json!({}));
            }
            "select-model-resume" => result(id, self.model_options("vendor/original")),
            _ => result(id, json!({})),
        }
    }

    fn set_config_option(&mut self, frame: &Value) {
        if self.behavior.starts_with("amp-") {
            return self.set_amp_option(frame);
        }
        record("acp-model.json", &frame["params"]);
        assert_eq!(frame["params"]["sessionId"], self.session);
        assert_eq!(frame["params"]["configId"], "llm");
        assert_eq!(frame["params"]["value"], "vendor/chosen");
        let id = &frame["id"];
        match self.behavior.as_str() {
            "select-model-silent" => {}
            "select-model-rejected" => error(id, -32602, SECRET),
            "select-model-wrong" => result(id, self.model_options("vendor/original")),
            "select-model-empty" => result(id, json!({})),
            "select-model-foreign" => {
                let mut selected = self.model_options("vendor/chosen");
                selected["sessionId"] = json!("different-session");
                result(id, selected);
            }
            "select-model-wrong-selector" => {
                let mut selected = self.model_options("vendor/chosen");
                selected["configOptions"][0]["id"] = json!("other-model");
                result(id, selected);
            }
            _ => {
                if self.behavior == "select-model-delayed" {
                    std::thread::sleep(Duration::from_millis(200));
                }
                result(id, self.model_options("vendor/chosen"));
            }
        }
    }

    fn amp_options(&self) -> Value {
        let option = |id: &str, current: &str, values: &[&str], category: &str| {
            json!({
                "id":id,"type":"select","category":category,"currentValue":current,
                "options":values.iter().map(|value| json!({"value":value,"name":value})).collect::<Vec<_>>()
            })
        };
        json!({"sessionId":self.session,"configOptions":[
            option("execution-environment", &self.amp_executor, &["local","orb"], "other"),
            option("permission", &self.amp_permission, &["default","bypass"], "mode"),
            option("amp-mode", &self.amp_model, &["medium","high"], "model")
        ]})
    }

    fn set_amp_option(&mut self, frame: &Value) {
        let params = &frame["params"];
        assert_eq!(params["sessionId"], self.session);
        let option = params["configId"].as_str().unwrap();
        record(&format!("amp-{option}.json"), params);
        let id = &frame["id"];
        match self.behavior.as_str() {
            "amp-rejected" => return error(id, -32602, SECRET),
            "amp-empty" => return result(id, json!({})),
            "amp-silent" => return,
            "amp-delayed" => std::thread::sleep(Duration::from_millis(200)),
            _ => {}
        }
        if self.behavior != "amp-wrong" {
            match option {
                "execution-environment" => {
                    self.amp_executor = params["value"].as_str().unwrap().into()
                }
                "permission" => self.amp_permission = params["value"].as_str().unwrap().into(),
                "amp-mode" => self.amp_model = params["value"].as_str().unwrap().into(),
                _ => panic!("unreviewed option"),
            }
        }
        if self.behavior == "amp-model-regresses" && option == "amp-mode" {
            self.amp_permission = "default".into();
        }
        let mut selected = self.amp_options();
        if self.behavior == "amp-foreign" {
            selected["sessionId"] = json!("another-session");
        }
        if self.behavior == "amp-notification-only" {
            update(
                &self.session,
                json!({"sessionUpdate":"config_option_update","configOptions":selected["configOptions"]}),
            );
            return result(id, json!({}));
        }
        result(id, selected);
    }

    fn prompt(&mut self, frame: &Value) {
        self.prompts += 1;
        let id = frame["id"].clone();
        self.prompt = Some(id.clone());
        let session = self.session.clone();
        let behavior = self.behavior.clone();
        match behavior.as_str() {
            "tools" => self.tools(),
            "console" => self.console(),
            "benign-updates" => {
                for _ in 0..3 {
                    for kind in [
                        "available_commands_update",
                        "current_mode_update",
                        "config_option_update",
                        "session_info_update",
                        "usage_update",
                        "notice",
                    ] {
                        update(&session, json!({"sessionUpdate":kind,"detail":SECRET}));
                    }
                }
                update(
                    &session,
                    json!({"sessionUpdate":"agent_thought_chunk", "content":{"type":"text","text":""}}),
                );
                chunk(&session, "Known answer");
                self.end("end_turn");
            }
            "segments" => {
                for (message, text) in [("m1", "first"), ("m1", " part"), ("m2", "second")] {
                    update(
                        &session,
                        json!({"sessionUpdate":"agent_message_chunk","messageId":message,
                            "content":{"type":"text","text":text}}),
                    );
                }
                update(
                    &session,
                    json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"hmm"}}),
                );
                chunk(&session, "third");
                chunk(&session, "");
                self.end("end_turn");
            }
            "hold" | "hold-complete" | "hold-error" => chunk(&session, "Working"),
            // Session state may arrive at any time; it proves no receipt.
            "mute" => {
                update(
                    &session,
                    json!({"sessionUpdate":"usage_update","used":1,"size":100}),
                );
                update(
                    &session,
                    json!({"sessionUpdate":"notice","title":"heads up"}),
                );
            }
            "echo" => update(
                &session,
                json!({"sessionUpdate":"user_message_chunk",
                    "content":{"type":"text","text":frame["params"]["prompt"][0]["text"]}}),
            ),
            "permission-stray" => {
                super::emit(json!({"jsonrpc":"2.0","id":"perm-foreign",
                    "method":"session/request_permission","params":{"sessionId":"other-session",
                    "toolCall":{"toolCallId":"tool-p"},"options":[option("once","allow_once")]}}));
            }
            behavior if behavior.starts_with("permission") => self.permission(behavior),
            "requests" => {
                for (request, method) in [
                    (json!(100), "fs/read_text_file"),
                    (json!("req-terminal"), "terminal/create"),
                    (json!(102), "elicitation/create"),
                    (json!(103), "_vendor/ask"),
                    (json!(104), "mystery/method"),
                ] {
                    self.awaiting.insert(request.to_string(), None);
                    super::emit(json!({"jsonrpc":"2.0","id":request,"method":method,
                        "params":{"sessionId":session,"path":"D:/private.txt","token":SECRET}}));
                }
            }
            "vendor" => self.vendor(),
            "foreign" => {
                chunk("other-session", "foreign text");
                self.end("end_turn");
            }
            "malformed" => {
                chunk(&session, "before");
                raw("{not json");
                self.end("end_turn");
            }
            "oversize" => {
                chunk(&session, "before");
                chunk(&session, &"x".repeat(8192));
                self.end("end_turn");
            }
            "protocol" => {
                raw(r#"{"jsonrpc":"1.0","method":"session/update","params":{}}"#);
                raw(r#"{"jsonrpc":"2.0","method":"session/update","result":{}}"#);
                raw(r#"{"jsonrpc":"2.0"}"#);
                raw(r#"{"jsonrpc":"2.0","id":{"nested":1},"method":"session/request_permission"}"#);
                raw(r#"{"jsonrpc":"2.0","method":""}"#);
                self.end("end_turn");
            }
            "unexpected-id" => {
                result(&json!(999), json!({}));
                self.end("end_turn");
            }
            "exit" | "exit-orphan" => {
                let _orphan = (behavior == "exit-orphan").then(spawn_orphan);
                chunk(&session, "partial");
                std::process::exit(3);
            }
            "prompt-error" => error(&id, -32603, "Internal error"),
            "prompt-error-after-output" => {
                chunk(&session, "partial");
                error(&id, -32603, "Internal error");
            }
            "prompt-auth" => error(&id, -32000, "Authentication required"),
            "prompt-error-detail" => super::emit(json!({"jsonrpc":"2.0","id":id,"error":{
                "code":-32603,"message":"Internal error","data":{"message":format!(
                    "upstream 429 Too Many Requests for key {}", super::env_secret())}}})),
            // OpenCode reports a failed model call as an `APIError` object;
            // its headers may carry identifiers that must never be copied.
            "prompt-error-opencode" => super::emit(json!({"jsonrpc":"2.0","id":id,"error":{
                "code":-32603,"message":"Internal error","data":opencode_error(false)}})),
            "update-error" | "update-error-retry" => {
                chunk(&session, "partial answer");
                update(
                    &session,
                    json!({"sessionUpdate":"session_error",
                        "error":opencode_error(behavior == "update-error-retry")}),
                );
                self.end("end_turn");
            }
            "message-error" => {
                chunk(
                    &session,
                    "Working on it.\nError: provider returned 529 overloaded",
                );
                self.end("refusal");
            }
            "prompt-error-stderr" => {
                super::complain("fatal: model provider refused the connection");
                error(&id, -32603, "");
            }
            "prompt-malformed" => {
                super::emit(
                    json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"},
                    "error":{"code":1,"message":"both"}}),
                );
            }
            // OpenCode's terminal usage (shape of rovai-ai's OpenCode 1.18.15
            // fixture): exclusive buckets whose sum is `totalTokens`.
            "usage" | "usage-partial" | "usage-invalid" => {
                chunk(&session, "Counted");
                // `usage_update` carries the session's running cost (and
                // context-window fields that are not turn usage).
                let cost = |amount: Value, currency: &str| {
                    update(
                        &session,
                        json!({"sessionUpdate":"usage_update","used":12817,"size":200000,
                            "cost":{"amount":amount,"currency":currency}}),
                    );
                };
                let (reason, usage) = match behavior.as_str() {
                    "usage" => {
                        cost(json!(0.0123), "USD");
                        cost(json!(0.0456), "USD");
                        (
                            "end_turn",
                            json!({"inputTokens":11793,"cachedReadTokens":1024,"outputTokens":11,
                                "thoughtTokens":31,"totalTokens":12859,"_meta":{"secret":SECRET}}),
                        )
                    }
                    "usage-partial" => {
                        cost(json!(0.0123), "USD");
                        // Another currency or an invalid amount is not a USD total.
                        cost(json!(0.5), "EUR");
                        cost(json!(-1), "USD");
                        (
                            "cancelled",
                            json!({"inputTokens":120,"outputTokens":7,"thoughtTokens":"many"}),
                        )
                    }
                    _ => {
                        update(
                            &session,
                            json!({"sessionUpdate":"usage_update","used":10,"size":100}),
                        );
                        ("end_turn", json!({"inputTokens":"x","outputTokens":-2}))
                    }
                };
                result(&id, json!({"stopReason":reason,"usage":usage}));
                self.prompt = None;
            }
            "usage-cost-only" => {
                chunk(&session, "Counted");
                update(
                    &session,
                    json!({"sessionUpdate":"usage_update","used":10,"size":100,
                        "cost":{"amount":0.5,"currency":"USD"}}),
                );
                self.end("end_turn");
            }
            "todowrite" => self.todowrite(),
            "todowrite-native" => {
                update(
                    &session,
                    json!({"sessionUpdate":"plan","entries":[
                        {"content":"Native step","status":"pending","priority":"high"}]}),
                );
                update(
                    &session,
                    json!({"sessionUpdate":"tool_call","toolCallId":"todo-1","title":"todowrite",
                        "kind":"other","status":"completed",
                        "rawInput":{"todos":[{"content":"Shadow step","status":"pending"}]}}),
                );
                self.end("end_turn");
            }
            behavior if behavior.starts_with("stop-") => {
                chunk(&session, "Hello");
                self.end(&behavior["stop-".len()..]);
            }
            _ => {
                chunk(&session, "Hello");
                chunk(&session, &format!(" {}", self.prompts));
                self.end("end_turn");
            }
        }
    }

    fn cancel(&mut self) {
        if self.behavior == "mute" {
            // Never answers: only a forced shutdown ends this turn.
        } else if self.behavior == "hold-complete" && self.prompt.is_some() {
            // The result wins the race with the stop request.
            chunk(&self.session.clone(), " finished anyway");
            self.end("end_turn");
        } else if self.behavior == "hold-error" {
            // The prompt fails instead of reporting `cancelled`.
            if let Some(id) = self.prompt.take() {
                error(&id, -32603, "Internal error");
            }
        } else {
            self.end("cancelled");
        }
    }

    fn response(&mut self, frame: &Value) {
        let key = frame["id"].to_string();
        let session = self.session.clone();
        if let Some(code) = self.awaiting.get_mut(&key) {
            *code = frame["error"]["code"].as_i64();
            if self.awaiting.values().all(Option::is_some) {
                let codes: Vec<_> = self
                    .awaiting
                    .values()
                    .map(|code| code.unwrap().to_string())
                    .collect();
                chunk(&session, &format!("rejected:{}", codes.join(",")));
                self.end("end_turn");
            }
            return;
        }
        match frame["id"].as_str() {
            Some("perm-1") if self.prompt.is_some() => {
                record("acp-permission-response.json", frame);
                let outcome = &frame["result"]["outcome"];
                if outcome["outcome"] == "selected" {
                    chunk(
                        &session,
                        &format!("selected:{}", outcome["optionId"].as_str().unwrap()),
                    );
                    self.end("end_turn");
                } else {
                    chunk(&session, "outcome:cancelled");
                }
            }
            Some("perm-foreign") => {
                assert_eq!(frame["error"]["code"], -32602);
                self.end("end_turn");
                // No turn is active any more; this request has no owner.
                super::emit(json!({"jsonrpc":"2.0","id":"perm-late",
                    "method":"session/request_permission","params":{"sessionId":session,
                    "toolCall":{"toolCallId":"tool-p"},"options":[option("once","allow_once")]}}));
            }
            Some("vendor-ask") => {
                let code = frame["error"]["code"].as_i64().unwrap();
                chunk(&session, &format!("vendor:{code}"));
                self.end("end_turn");
            }
            _ => {}
        }
    }

    fn permission(&mut self, behavior: &str) {
        let options = match behavior {
            "permission-multiple" => vec![
                option("choice-0", "allow_once"),
                option("choice-1", "allow_once"),
                option("skip", "reject_once"),
            ],
            "permission-cancel-kind" => vec![
                option("once", "allow_once"),
                option("always", "allow_always"),
                option("skip", "cancel"),
            ],
            "permission-no-fail-closed" => vec![
                option("once", "allow_once"),
                option("always", "allow_always"),
                option("never", "reject_always"),
            ],
            "permission-duplicate" => {
                vec![option("same", "allow_once"), option("same", "reject_once")]
            }
            "permission-empty-id" => {
                vec![option(" ", "allow_once"), option("reject", "reject_once")]
            }
            "permission-no-allow" => vec![
                option("always", "allow_always"),
                option("reject", "reject_once"),
            ],
            // Persistent options deliberately come first.
            _ => vec![
                option("always", "allow_always"),
                option("once", "allow_once"),
                option("never", "reject_always"),
                option("deny-later", "deny_always"),
                option("reject", "reject_once"),
            ],
        };
        let tool_id = if behavior == "permission-tool-invalid" {
            "invalid\ntool"
        } else {
            "tool-p"
        };
        super::emit(
            json!({"jsonrpc":"2.0","id":"perm-1","method":"session/request_permission",
            "params":{"sessionId":self.session,
                "toolCall":{"toolCallId":tool_id,"title":"Run command","kind":"execute",
                    "status":"pending","rawInput":{"command":"echo synthetic"},"_meta":{"token":SECRET}},
                "options":options}}),
        );
    }

    fn console(&mut self) {
        let session = self.session.clone();
        for (message, text) in [("r1", "First"), ("r1", " thought")] {
            update(
                &session,
                json!({"sessionUpdate":"agent_thought_chunk","messageId":message,
                "content":{"type":"text","text":text,"_meta":{"secret":SECRET}}}),
            );
        }
        chunk(&session, "Answer");
        for (message, text) in [("r1", "After answer"), ("r2", "New thought"), ("r2", "")] {
            update(
                &session,
                json!({"sessionUpdate":"agent_thought_chunk","messageId":message,
                "content":{"type":"text","text":text}}),
            );
        }
        for status in ["pending", "in_progress", "completed"] {
            update(
                &session,
                json!({"sessionUpdate":"plan","entries":[
                {"content":"One step","status":status,"priority":"high","_meta":{"secret":SECRET}}]}),
            );
        }
        for entries in [
            json!(null),
            json!([{"status":"pending"}]),
            json!([{"content":"bad","status":"unknown"}]),
        ] {
            update(&session, json!({"sessionUpdate":"plan","entries":entries}));
        }
        update(&session, json!({"sessionUpdate":"plan","entries":[]}));
        update(
            &session,
            json!({"sessionUpdate":"usage_update","used":12,"size":100,"secret":SECRET}),
        );
        self.end("end_turn");
        update(
            &session,
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"late thought"}}),
        );
        update(
            &session,
            json!({"sessionUpdate":"plan","entries":[{"content":"late-only","status":"pending"}]}),
        );
    }

    fn tools(&mut self) {
        let session = self.session.clone();
        let s = session.as_str();
        if self.prompts == 2 {
            // Restating a tool of the first turn is an identity conflict.
            update(
                s,
                json!({"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"again","kind":"execute"}),
            );
            return self.end("end_turn");
        }
        chunk(s, "Let me check.");
        update(
            s,
            json!({"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Run echo","kind":"execute",
                "status":"pending","rawInput":{"command":"echo synthetic"},
                "locations":[{"path":"D:/synthetic.txt"}],"_meta":{"token":SECRET}}),
        );
        update(
            s,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"in_progress"}),
        );
        update(
            s,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1",
                "content":[{"type":"content","content":{"type":"text","text":"synthetic output"}}]}),
        );
        chunk(s, "Interim note.");
        update(
            s,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed",
                "rawOutput":{"exitCode":0}}),
        );
        update(
            s,
            json!({"sessionUpdate":"tool_call","toolCallId":"tool-2","title":"Edit file","kind":"edit",
                "status":"failed","content":[{"type":"diff","path":"a.txt","oldText":"a","newText":"b"}]}),
        );
        update(
            s,
            json!({"sessionUpdate":"plan","entries":[
                {"content":"Step one","priority":"high","status":"completed"},
                {"content":"Step two","priority":"low","status":"in_progress"}]}),
        );
        update(
            s,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-3","kind":"mystery","status":"in_progress"}),
        );
        chunk(s, "Final answer.");
        update(
            s,
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"private reasoning"}}),
        );
        chunk(s, " Done.");
        // A late duplicate for a finished tool is retained, not re-applied.
        update(
            s,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed"}),
        );
        update(
            s,
            json!({"sessionUpdate":"usage_update","used":10,"size":100}),
        );
        update(
            s,
            json!({"sessionUpdate":"notice","severity":"info","title":"heads up"}),
        );
        update(
            s,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"AAAA","mimeType":"image/png"}}),
        );
        update(s, json!({"sessionUpdate":"tool_call","title":"no id"}));
        update(s, json!({"note":"no update kind"}));
        self.end("end_turn");
        // Nothing is active any more: stray content has no turn.
        chunk(s, "after end");
        update(
            s,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"failed"}),
        );
    }

    /// OpenCode keeps its plan with the `todowrite` tool and sends no ACP
    /// `plan` update (R4, OpenCode 1.19.3).
    fn todowrite(&mut self) {
        let session = self.session.clone();
        let s = session.as_str();
        chunk(s, "Planning.");
        update(
            s,
            json!({"sessionUpdate":"tool_call","toolCallId":"todo-1","title":"todowrite",
                "kind":"other","status":"pending","rawInput":{}}),
        );
        let todos = json!([
            {"content":"Read README","status":"in_progress","priority":"high","id":"1"},
            {"content":"Dropped idea","status":"cancelled","priority":"low","id":"2"},
            {"content":"Report","status":"pending","priority":"medium","id":"3"}
        ]);
        for status in ["in_progress", "completed"] {
            // The same todo list again (with its output) is not a new plan.
            update(
                s,
                json!({"sessionUpdate":"tool_call_update","toolCallId":"todo-1","status":status,
                    "rawInput":{"todos":todos},"rawOutput":{"secret":SECRET},
                    "content":[{"type":"content","content":{"type":"text","text":SECRET}}]}),
            );
        }
        update(
            s,
            json!({"sessionUpdate":"tool_call","toolCallId":"todo-2","title":"todowrite",
                "kind":"other","status":"completed","rawInput":{"todos":[
                    {"content":"Read README","status":"completed"},
                    {"content":"Report","status":"in_progress"}]}}),
        );
        update(
            s,
            json!({"sessionUpdate":"tool_call","toolCallId":"todo-3","title":"todowrite",
                "kind":"other","status":"completed",
                "rawInput":{"todos":[{"content":"Unknown","status":"blocked"}]}}),
        );
        chunk(s, "Done.");
        self.end("end_turn");
    }

    fn vendor(&mut self) {
        let session = self.session.clone();
        let s = session.as_str();
        let meta = json!({"token": SECRET});
        update(
            s,
            json!({"sessionUpdate":"agent_message_chunk","_meta":meta,
                "content":{"type":"text","text":"visible","_meta":meta}}),
        );
        update(
            s,
            json!({"sessionUpdate":"tool_call","toolCallId":"tool-v","title":"Vendor tool","kind":"fetch",
                "_meta":meta,"content":[{"type":"content","content":{"type":"text","text":"tool says hi","_meta":meta}}]}),
        );
        update(
            s,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-v","status":"completed","_x.ai/extra":SECRET}),
        );
        update(
            s,
            json!({"sessionUpdate":"agent_thought_chunk","_meta":meta,"content":{"type":"text","text":"thinking"}}),
        );
        update(
            s,
            json!({"sessionUpdate":"future_update","detail":SECRET,"_meta":meta}),
        );
        super::emit(
            json!({"jsonrpc":"2.0","method":"custom/notice","params":{"detail":SECRET,"_meta":meta}}),
        );
        super::emit(json!({"jsonrpc":"2.0","method":"_vendor/status","params":{"token":SECRET}}));
        super::emit(
            json!({"jsonrpc":"2.0","id":"vendor-ask","method":"_vendor/ask","params":{"token":SECRET}}),
        );
    }
}

/// The error object OpenCode attached to a failed assistant message.
fn opencode_error(retryable: bool) -> Value {
    json!({"name":"APIError","data":{
        "message":"model \"big-model\" is set not to be served by any account or key",
        "statusCode":403,"isRetryable":retryable,
        "responseHeaders":{"x-session-id":"HEADER-SESSION-ID-7777","set-cookie":"sid=HEADER-COOKIE"},
        "responseBody":"{\"error\":{\"message\":\"model not allowed for this key\",\"type\":\"permission_error\"}}",
        "url":"https://upstream.example/v1/messages?key=HEADER-URL-KEY"}})
}
