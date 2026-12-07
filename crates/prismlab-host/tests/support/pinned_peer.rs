use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

pub fn run(behavior: &str) {
    let mut root = String::new();
    let mut thread = "pinned-thread".to_owned();
    let mut turn = 0;
    let mut log = std::fs::File::create("pinned-wire.jsonl").unwrap();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let frame: Value = serde_json::from_str(&line).unwrap();
        writeln!(log, "{frame}").unwrap();
        log.flush().unwrap();
        match frame["method"].as_str() {
            Some("initialize") => {
                super::emit(json!({"id":frame["id"],"result":{"userAgent":"synthetic-pinned"}}))
            }
            Some("skills/extraRoots/set") => {
                root = frame["params"]["extraRoots"][0].as_str().unwrap().into();
                super::emit(json!({"method":"skills/changed","params":{}}));
                super::emit(if behavior == "bad-ack" {
                    json!({"id":frame["id"]})
                } else {
                    json!({"id":frame["id"],"result":{}})
                });
            }
            Some("skills/list") => {
                let cwd = frame["params"]["cwds"][0].as_str().unwrap();
                if behavior == "stop-pending" {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                let path = std::path::Path::new(&root).join("review/SKILL.md");
                let path = if behavior == "ordinary-path" {
                    path.to_string_lossy()
                        .strip_prefix(r"\\?\")
                        .unwrap_or(&path.to_string_lossy())
                        .to_owned()
                } else {
                    path.to_string_lossy().into_owned()
                };
                let response = json!({"id":frame["id"],"result":{"data":[{"cwd":cwd,"skills":if behavior == "missing" {json!([])} else {json!([{ "name":"native-review", "path":path,"enabled":behavior != "disabled"}])},"errors":if behavior == "partial" {json!([{ "path":path,"message":"PRIVATE_CATALOG_SENTINEL"}])} else {json!([])}}]}});
                super::emit(response.clone());
                super::emit(response);
            }
            Some("thread/start" | "thread/resume") => {
                if let Some(id) = frame["params"]["threadId"].as_str() {
                    thread = id.into();
                }
                super::emit(
                    json!({"id":frame["id"],"result":{"thread":{"id":thread,"status":{"type":"idle"},"turns":[]}}}),
                );
                super::emit(
                    json!({"method":"mcpServer/startupStatus/updated","params":{"threadId":thread,"name":"prismlab_resource_docs","status":"failed"}}),
                );
            }
            Some("turn/start") => {
                turn += 1;
                let id = format!("pinned-turn-{turn}");
                super::emit(
                    json!({"id":frame["id"],"result":{"turn":{"id":id,"status":"inProgress"}}}),
                );
                super::emit(
                    json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":id,"status":"completed"}}}),
                );
            }
            _ => {}
        }
    }
}
