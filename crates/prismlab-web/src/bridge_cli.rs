//! Command-line mode of the bridge executable, for Agents that reach the Lab
//! tools by running a shell command (`lab_tools: shell_cli`). The Agent finds
//! this program in `PRISMLAB_CLI`; the endpoint and run-scoped capability come
//! from the same owned process environment as the MCP relay.
//!
//! It mirrors the role-scoped tools the Lab lists for this run's channel and
//! interprets nothing: authorization, control mode, budget and review stay on
//! the server, exactly as for an MCP `tools/call`. A `--request-id` becomes
//! the JSON-RPC id, so a retry within the same turn replays the saved result.
//! The capability, the endpoint and input file paths are never printed.

use std::{
    ffi::OsString,
    io::{Read, Write},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{endpoint, post};

/// The Lab accepts at most 128 KiB per request, envelope included.
const MAX_REQUEST: usize = 128 * 1024;
const MAX_REQUEST_ID: usize = 64;
const MAX_TOOL_NAME: usize = 64;

const EXIT_REJECTED: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_UNKNOWN: u8 = 3;

const HELP: &str = r#"PrismLab Lab tools client

Calls the Lab tools of the run that started you. The Lab checks every call with
the same authorization, control-mode, budget and review rules as its MCP bridge;
this client decides nothing itself.

Usage
  help                   This text.
  tools                  The Lab tools your role may call now (JSON).
  help <tool>            One tool's description and JSON input schema.
  call <tool> [--input <file|->] [--request-id <id>]
                         Call a tool. The input is one JSON object, read from a
                         file or, with "-", from stdin. Without --input it is {}.

Running it
  bash/zsh     "$PRISMLAB_CLI" call lab_task_status --input -  <<< '{}'
  PowerShell   & $env:PRISMLAB_CLI call lab_task_status --input args.json
  cmd          "%PRISMLAB_CLI%" call lab_task_status --input args.json
  Prefer an input file or stdin to inline JSON: shell quoting breaks JSON easily.
  Write input files outside the shared workspace, for example in the system temp
  directory. Files may be UTF-8 (with or without BOM) or UTF-16 with a BOM.
  Windows PowerShell 5.1 pipes text to programs as ASCII unless $OutputEncoding
  is UTF-8, so use a file there for any non-ASCII text.

Results and errors
  stdout   On success: {"ok":true,"tool":...,"request_id":...,"result":...}.
           "result" is the tool's answer, parsed as JSON when it is JSON.
  stderr   On failure: {"error":{"code":...,"message":...,"request_id":...}}.
  exit 0   The Lab accepted and ran the command. It does NOT mean the task
           succeeded or that a submitted result was accepted: read "result".
  exit 1   The Lab refused or postponed the call. Read "message" and follow
           its prerequisite; for busy admission, retry the same request id.
  exit 2   Usage error in this command line or its input. Nothing was sent.
  exit 3   No complete answer from the Lab: the call may or may not have taken
           effect. Retry once with the same --request-id; the Lab returns the
           saved result of a call it already ran in this turn instead of
           running it twice.

Request ids
  --request-id <id> (1-64 of A-Z a-z 0-9 . _ : -) makes a retry within your
  current turn safe. Without it the client makes a fresh id and reports it in
  its output, so a retry can still reuse it.

Rules
  A tool named lab_<name> in your instructions is "call lab_<name>". Plain text
  or the end of your turn is not a Lab call.
  Never print, echo, copy or write PRISMLAB_BRIDGE_TOKEN, PRISMLAB_BRIDGE_URL
  or your environment. The token belongs to this run and stops working when
  its channel closes.
"#;

enum Command {
    Help,
    Tools,
    ToolHelp(String),
    Call {
        tool: String,
        input: Option<String>,
        request_id: Option<String>,
    },
}

struct Failure {
    exit: u8,
    code: &'static str,
    message: String,
    request_id: Option<String>,
}

impl Failure {
    fn usage(code: &'static str, message: &str) -> Self {
        Self {
            exit: EXIT_USAGE,
            code,
            message: format!("{message} Run `help` for usage."),
            request_id: None,
        }
    }
}

/// Runs one command and returns the process exit code. The caller selects
/// this mode for any argument; no arguments means a person at a terminal.
pub async fn run_bridge_cli(arguments: Vec<OsString>) -> u8 {
    match run(arguments).await {
        Ok(output) => match write(&mut std::io::stdout().lock(), &output) {
            Ok(()) => 0,
            Err(_) => {
                let _ = write(
                    &mut std::io::stderr().lock(),
                    &json!({"error":{"code":"output_unavailable","message":"The answer could not be written to stdout. Retain this request id and check its recorded result before repeating.","request_id":output["request_id"]}}),
                );
                EXIT_UNKNOWN
            }
        },
        Err(failure) => {
            let mut error = json!({"code": failure.code, "message": failure.message});
            if let Some(id) = failure.request_id {
                error["request_id"] = id.into();
            }
            match write(&mut std::io::stderr().lock(), &json!({"error": error})) {
                Ok(()) => failure.exit,
                Err(_) => EXIT_UNKNOWN,
            }
        }
    }
}

fn write(out: &mut impl Write, value: &Value) -> std::io::Result<()> {
    let text = match value {
        Value::String(text) => text.clone(),
        value => serde_json::to_string_pretty(value).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "bridge output encoding failed",
            )
        })?,
    };
    out.write_all(text.as_bytes())
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
}

async fn run(arguments: Vec<OsString>) -> Result<Value, Failure> {
    let command = parse(arguments)?;
    if matches!(command, Command::Help) {
        return Ok(Value::String(HELP.into()));
    }
    let (uri, token) = endpoint().map_err(|_| {
        Failure::usage(
            "bridge_environment_unavailable",
            "PRISMLAB_BRIDGE_URL or PRISMLAB_BRIDGE_TOKEN is missing or invalid in this process: \
             only a shell started by a Lab run with the shell client has them. Nothing was sent.",
        )
    })?;
    match command {
        Command::Help => Ok(Value::String(HELP.into())),
        Command::Tools => {
            let tools = list(&uri, &token).await?;
            let tools: Vec<Value> = tools
                .iter()
                .map(|tool| json!({"name": tool["name"], "summary": summary(tool)}))
                .collect();
            Ok(json!({
                "tools": tools,
                "next": "Run `help <tool>` for a tool's input schema, then `call <tool> --input <file|->`."
            }))
        }
        Command::ToolHelp(name) => {
            let tools = list(&uri, &token).await?;
            let tool = tools
                .iter()
                .find(|tool| tool["name"] == name.as_str())
                .ok_or_else(|| Failure {
                    exit: EXIT_REJECTED,
                    code: "tool_not_listed",
                    message: format!(
                        "The Lab does not list {name} for your role now. Run `tools` for the ones you may call."
                    ),
                    request_id: None,
                })?;
            Ok(json!({
                "name": tool["name"],
                "description": tool["description"],
                "input_schema": tool["inputSchema"],
                "usage": format!("call {name} --input <file|-> [--request-id <id>]"),
            }))
        }
        Command::Call {
            tool,
            input,
            request_id,
        } => {
            let arguments = match input.as_deref() {
                Some(source) => read_input(source)?,
                None => json!({}),
            };
            let request_id = request_id.unwrap_or_else(fresh_request_id);
            call(&uri, &token, &tool, arguments, request_id).await
        }
    }
}

fn parse(arguments: Vec<OsString>) -> Result<Command, Failure> {
    let arguments = arguments
        .into_iter()
        .map(|argument| {
            argument.into_string().map_err(|_| {
                Failure::usage("argument_not_unicode", "An argument is not valid Unicode.")
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["help" | "--help" | "-h"] => Ok(Command::Help),
        ["tools"] => Ok(Command::Tools),
        ["help", tool] | ["call", tool, "--help" | "-h"] => {
            Ok(Command::ToolHelp(tool_name(tool)?.into()))
        }
        ["call", tool, options @ ..] => {
            let tool = tool_name(tool)?.to_owned();
            let (mut input, mut request_id) = (None, None);
            let mut rest = options.iter();
            while let Some(option) = rest.next() {
                let (name, inline) = match option.split_once('=') {
                    Some((name, value)) if name.starts_with("--") => (name, Some(value)),
                    _ => (*option, None),
                };
                let slot = match name {
                    "--input" => &mut input,
                    "--request-id" => &mut request_id,
                    _ => {
                        return Err(Failure::usage(
                            "unknown_option",
                            "`call` accepts only --input and --request-id.",
                        ));
                    }
                };
                let value = match inline {
                    Some(value) => value,
                    None => rest.next().copied().ok_or_else(|| {
                        Failure::usage("option_value_missing", "An option is missing its value.")
                    })?,
                };
                if slot.replace(value.to_owned()).is_some() {
                    return Err(Failure::usage(
                        "option_repeated",
                        "An option is given more than once.",
                    ));
                }
            }
            if input.as_deref().is_some_and(str::is_empty) {
                return Err(Failure::usage(
                    "input_missing",
                    "--input needs a file path or - for stdin.",
                ));
            }
            if let Some(id) = &request_id
                && !valid_request_id(id)
            {
                return Err(Failure::usage(
                    "request_id_invalid",
                    "--request-id must be 1-64 characters of A-Z a-z 0-9 . _ : -.",
                ));
            }
            Ok(Command::Call {
                tool,
                input,
                request_id,
            })
        }
        _ => Err(Failure::usage("unknown_command", "Unknown command.")),
    }
}

fn tool_name(name: &str) -> Result<&str, Failure> {
    let valid = !name.is_empty()
        && name.len() <= MAX_TOOL_NAME
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    if valid {
        Ok(name)
    } else {
        Err(Failure::usage(
            "tool_name_invalid",
            "A tool name has only a-z, 0-9 and _ (for example lab_task_status).",
        ))
    }
}

fn valid_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_REQUEST_ID
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

/// Unique for this process and moment; one call per process.
fn fresh_request_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("cli-{nanos:x}-{:x}", std::process::id())
}

fn summary(tool: &Value) -> String {
    let text = tool["description"].as_str().unwrap_or_default();
    let end = text
        .char_indices()
        .find(|(index, ch)| {
            *ch == '.' && text[index + 1..].starts_with(|next: char| next.is_whitespace())
        })
        .map_or(text.len(), |(index, _)| index + 1);
    text[..end].trim().to_owned()
}

/// One JSON object from a file or stdin. The path is never echoed.
fn read_input(source: &str) -> Result<Value, Failure> {
    let limit = MAX_REQUEST as u64;
    let mut bytes = Vec::new();
    let read = if source == "-" {
        std::io::stdin()
            .lock()
            .take(limit + 1)
            .read_to_end(&mut bytes)
    } else {
        std::fs::File::open(source).and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
    };
    read.map_err(|_| Failure::usage("input_unreadable", "The --input source could not be read."))?;
    if bytes.len() > MAX_REQUEST {
        return Err(Failure::usage(
            "input_too_large",
            "The input is larger than the Lab accepts (128 KiB).",
        ));
    }
    let text = decode(&bytes).ok_or_else(|| {
        Failure::usage(
            "input_encoding",
            "The input is not UTF-8, or UTF-16 with a byte order mark.",
        )
    })?;
    let value: Value = serde_json::from_str(text.trim())
        .map_err(|_| Failure::usage("input_not_json", "The input is not valid JSON."))?;
    if !value.is_object() {
        return Err(Failure::usage(
            "input_not_object",
            "The input must be one JSON object holding the tool's arguments.",
        ));
    }
    Ok(value)
}

/// UTF-8 with an optional BOM, or UTF-16 with its BOM (what Windows
/// PowerShell's `Out-File` writes by default).
fn decode(bytes: &[u8]) -> Option<String> {
    let utf16 = |rest: &[u8], little: bool| {
        if !rest.len().is_multiple_of(2) {
            return None;
        }
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|pair| {
                if little {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        String::from_utf16(&units).ok()
    };
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8(rest.to_vec()).ok()
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        utf16(rest, true)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        utf16(rest, false)
    } else {
        String::from_utf8(bytes.to_vec()).ok()
    }
}

async fn list(uri: &axum::http::Uri, token: &str) -> Result<Vec<Value>, Failure> {
    let request = json!({"jsonrpc": "2.0", "id": fresh_request_id(), "method": "tools/list"});
    let result = exchange(uri, token, &request, None).await?;
    let tools = result["tools"]
        .as_array()
        .filter(|tools| {
            tools.len() <= 256
                && tools.iter().all(|tool| {
                    tool["name"]
                        .as_str()
                        .is_some_and(|name| tool_name(name).is_ok())
                        && tool["inputSchema"].is_object()
                })
        })
        .ok_or_else(|| Failure {
            exit: EXIT_UNKNOWN,
            code: "lab_answer_unreadable",
            message:
                "The Lab's tool menu was incomplete or malformed. Retain the request and reconnect."
                    .into(),
            request_id: None,
        })?;
    Ok(tools.clone())
}

async fn call(
    uri: &axum::http::Uri,
    token: &str,
    tool: &str,
    arguments: Value,
    request_id: String,
) -> Result<Value, Failure> {
    let request = json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "method": "tools/call",
        "params": {"name": tool, "arguments": arguments},
    });
    if !serde_json::to_vec(&request).is_ok_and(|body| body.len() <= MAX_REQUEST) {
        return Err(Failure::usage(
            "input_too_large",
            "The request is larger than the Lab accepts (128 KiB).",
        ));
    }
    let result = exchange(uri, token, &request, Some(&request_id)).await?;
    let text = result["content"]
        .as_array()
        .map(|content| {
            content
                .iter()
                .filter_map(|item| item["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    match result["isError"].as_bool() {
        Some(false) => {}
        Some(true) => {
            let unknown = text.starts_with("[outcome_unknown:");
            return Err(Failure {
                exit: if unknown { EXIT_UNKNOWN } else { EXIT_REJECTED },
                code: if unknown {
                    "lab_outcome_unknown"
                } else {
                    "lab_rejected"
                },
                message: if text.trim().is_empty() {
                    "The Lab rejected the call without a message.".into()
                } else {
                    text
                },
                request_id: Some(request_id),
            });
        }
        // Never reported as success: the outcome is unknown.
        None => {
            return Err(Failure {
                exit: EXIT_UNKNOWN,
                code: "lab_answer_unreadable",
                message: "The Lab's answer had no outcome; the call may or may not have taken \
                          effect. Retry once with the same --request-id."
                    .into(),
                request_id: Some(request_id),
            });
        }
    }
    let answer = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
    Ok(json!({"ok": true, "tool": tool, "request_id": request_id, "result": answer}))
}

/// The JSON-RPC `result` of one request, or the classified failure.
async fn exchange(
    uri: &axum::http::Uri,
    token: &str,
    request: &Value,
    request_id: Option<&str>,
) -> Result<Value, Failure> {
    let failure = |exit, code, message: &str| Failure {
        exit,
        code,
        message: message.into(),
        request_id: request_id.map(str::to_owned),
    };
    let unknown = "No complete answer from the Lab; the call may or may not have taken effect. \
                   Retry once with the same --request-id.";
    let (status, bytes) = post(uri, token, request)
        .await
        .map_err(|_| failure(EXIT_UNKNOWN, "lab_unreachable", unknown))?;
    if status == StatusCode::UNAUTHORIZED {
        return Err(failure(
            EXIT_REJECTED,
            "bridge_token_rejected",
            "The Lab no longer accepts this run's bridge token: the channel is closed or \
             stopping, or this shell does not belong to a running Lab session. Do not retry.",
        ));
    }
    let body: Option<Value> = serde_json::from_slice(&bytes).ok();
    if !status.is_success() {
        // The Lab's error bodies hold fixed codes and messages only.
        let message = body
            .as_ref()
            .and_then(|body| body["error"]["message"].as_str())
            .unwrap_or("The Lab refused the request.");
        let retry_safe = body
            .as_ref()
            .is_some_and(|body| body["error"]["retry_safe"] == true);
        let outcome_unknown = body
            .as_ref()
            .is_some_and(|body| body["error"]["outcome_unknown"] == true);
        return Err(if retry_safe && !outcome_unknown {
            failure(
                EXIT_REJECTED,
                "lab_busy",
                &format!("{message} Admission did not begin; retry with the same --request-id."),
            )
        } else if status.is_server_error() || outcome_unknown {
            failure(
                EXIT_UNKNOWN,
                "lab_unavailable",
                &format!("{message} {unknown}"),
            )
        } else {
            failure(EXIT_REJECTED, "lab_refused", message)
        });
    }
    let body = body.ok_or_else(|| failure(EXIT_UNKNOWN, "lab_answer_unreadable", unknown))?;
    if body["jsonrpc"] != "2.0"
        || body.get("id") != request.get("id")
        || body.get("result").is_some() == body.get("error").is_some()
    {
        return Err(failure(EXIT_UNKNOWN, "lab_answer_unreadable", unknown));
    }
    if let Some(error) = body.get("error") {
        return Err(failure(
            if error["data"]["outcome_unknown"] == true {
                EXIT_UNKNOWN
            } else {
                EXIT_REJECTED
            },
            if error["data"]["outcome_unknown"] == true {
                "lab_outcome_unknown"
            } else {
                "lab_rpc_error"
            },
            error["message"]
                .as_str()
                .unwrap_or("The Lab refused the request."),
        ));
    }
    body.get("result")
        .cloned()
        .ok_or_else(|| failure(EXIT_UNKNOWN, "lab_answer_unreadable", unknown))
}
