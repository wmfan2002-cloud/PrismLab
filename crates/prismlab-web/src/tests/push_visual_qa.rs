//! Explicit browser QA input for feed push, not a production mock mode. It runs
//! the real service (scheduler, admission, push streams, lifecycle, static
//! files) with only the default Project's Agent channels synthetic, then
//! follows command files so a browser driver can time what the page shows.
//! Nothing here starts an external Agent, reads personal configuration or
//! calls a model. Scoped tool calls use the project's own stdio bridge.
//! Run with both variables set:
//!
//! `PRISMLAB_QA_DIR=<empty sandbox> PRISMLAB_QA_WEB=<built web dist>
//!  cargo test -p prismlab-web --lib -- --ignored --nocapture serve_push_visual_fixture`
//!
//! Commands are `<dir>/control/<name>.json`, executed in name order; each gets
//! `<name>.done` with the Lab clock time it was applied:
//! `{"say":{"instance":"main","id":"m1","text":"…"}}`,
//! `{"tool":{"instance":"worker","item":"t1","name":"Bash","done":false,"payload":{…}}}`,
//! `{"finish":{"instance":"worker"}}` (native turn completion, not task submission),
//! `{"unconfirmed_exit":{"instance":"worker"}}` (exit 0 without a native turn terminal),
//! `{"call":{"instance":"main","id":"m1","name":"lab_material_list","arguments":{}}}`,
//! `{"permission":{"instance":"worker","id":"p1","name":"Read","input":{...}}}`,
//! `{"question":{"instance":"worker","id":"q1","text":"…","input":{"kind":"form","questions":[...]}}}`,
//! `{"mcp_startup":{"instance":"worker","name":"docs","status":"ready"}}`,
//! `{"pi_skills":{"instance":"worker","report":{"status":"reported","entries":[],"truncated":false}}}`,
//! `{"usage":{"instance":"worker","report":{"source":"upstream","scope":"turn_total","token_coverage":"native_turn","input_includes_cache":true,"input_tokens":80,"output_tokens":20}}}`,
//! `{"hold_streams":4}`, `{"release_streams":true}`, `{"stop":true}`.
//! Set `PRISMLAB_QA_SCENARIO=materials` for material/version-oriented task copy.
//! `PRISMLAB_QA_SCENARIO=workflows` uses readable example names and marks the
//! entire isolated Project as example data, rather than appending QA to every Agent.
//! `PRISMLAB_QA_SCENARIO=tool_records` uses a synthetic Codex worker to verify
//! passive MCP reports and the separate Lab bridge invocation record.
//! `PRISMLAB_QA_SCENARIO=pi_tool_records` uses a synthetic Pi worker with a
//! sanitized Skill command report, not a real native catalogue query.
//! `PRISMLAB_QA_SCENARIO=fine_rules` leaves a scoped task proposal awaiting the
//! browser's approval. Permission commands inject codec-validated synthetic
//! facts only; they do not execute the represented file or shell operation.
//! `PRISMLAB_QA_SCENARIO=budget` uses budget-oriented task copy. Usage commands
//! enter the production event/ledger path, never write a budget total directly.
//! `PRISMLAB_QA_REOPEN=1` reopens saved QA state without creating another task;
//! resume then follows the production UI/API. `PRISMLAB_QA_SECONDS` optionally
//! sets the bounded serving time (default 1200, at most 7200 seconds).
//! `PRISMLAB_QA_PORT` optionally reuses a known free loopback port on reopen,
//! so the existing page can exercise real disconnect/authentication recovery.

use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn requirements(goal: &str, materials: bool) -> Value {
    json!({
        "goal": goal,
        "work_scope": "仅合成 QA 工作区，不读写个人配置、不调用真实模型",
        "deliverables": if materials { vec!["results/metrics.csv", "figures/comparison.png", "notes/findings.md"] } else { vec!["synthetic-push-notes.md"] },
        "acceptance_criteria": if materials { vec!["资料关联原任务与运行，旧版本保留，成果可在页面查看"] } else { vec!["推送到达后页面立即显示新记录"] }
    })
}

fn fine_requirements() -> Value {
    json!({
        "goal": "【合成 QA】核对精细模式的任务工具规则",
        "work_scope": "仅合成 QA 工作区的 src 目录；不调用真实 Agent，不执行实际 shell 命令",
        "deliverables": ["src/allowed.txt"],
        "acceptance_criteria": ["批准前不派发，范围内动作依冻结规则处理，其他动作等待确认，旧修订保留"],
        "fine_rules": {
            "mode": "task_approved",
            "edit_roots": ["src"],
            "test_commands": [{"directory": ".", "command": "cargo test --offline"}]
        }
    })
}

fn budget_requirements() -> Value {
    json!({
        "goal": "【合成 QA】核对报告用量护栏",
        "work_scope": "仅在隔离 QA 项目注入协议事件，不调用真实模型、不改写预算合计",
        "deliverables": ["本次 QA 的用量、阻断与恢复观察"],
        "acceptance_criteria": ["达到上限时不启动新轮", "在途结果仍可保存", "未知用量不当成零", "追加授权不解除暂停"]
    })
}

fn peer_with_turn(factory: &SyntheticFactory, instance: &str) -> Option<Arc<Mutex<Peer>>> {
    factory
        .0
        .lock()
        .unwrap()
        .values()
        .find(|peer| {
            let peer = peer.lock().unwrap();
            !peer.closed
                && !peer.turns.is_empty()
                && peer
                    .context
                    .as_ref()
                    .is_some_and(|context| context.instance.instance_id == instance)
        })
        .cloned()
}

/// Use the actual codec's validated input, as the native channel does. The
/// fixture controls event timing but never runs the requested operation.
/// Commands arriving before the first native input remain queued on disk.
fn queue_permission(factory: &SyntheticFactory, request: &Value) -> Option<String> {
    use prismlab_runtime::claude::{ClaudeCodec, ClaudeEvent};

    let peer = peer_with_turn(factory, request["instance"].as_str().unwrap())?;
    let mut peer = peer.lock().unwrap();
    let turn_key = peer.turns.last()?.clone();
    let native = NativeSessionId::new("10000000-0000-4000-8000-000000000001").unwrap();
    let mut codec = ClaudeCodec::new(native).unwrap();
    codec.initialize("init").unwrap();
    codec
        .receive(json!({"type":"control_response","response":{"subtype":"success","request_id":"init","response":{}}}))
        .unwrap();
    let mut echo = codec
        .user_input("20000000-0000-4000-8000-000000000001", "synthetic QA input")
        .unwrap()
        .into_value();
    echo["isReplay"] = json!(true);
    codec.receive(echo).unwrap();
    let event = codec
        .receive(json!({"type":"control_request","request_id":request["id"],"request":{"subtype":"can_use_tool","tool_name":request["name"],"tool_use_id":request["id"],"input":request["input"]}}))
        .unwrap();
    let ClaudeEvent::PermissionRequested {
        request_id,
        tool_name,
        input,
        ..
    } = event
    else {
        panic!("expected a synthetic permission request");
    };
    let approval_id = format!("{turn_key}:{request_id}");
    peer.events.push_back(ChannelEvent::PermissionRequested {
        turn_key,
        request_id,
        kind: tool_name,
        tool_item_id: request["id"].as_str().map(str::to_owned),
        payload: input.into_value(),
    });
    Some(approval_id)
}

fn queue_unconfirmed_exit(factory: &SyntheticFactory, request: &Value) -> Option<String> {
    let peer = peer_with_turn(factory, request["instance"].as_str().unwrap())?;
    let mut peer = peer.lock().unwrap();
    let turn_key = peer.turns.last()?.clone();
    peer.events.extend([
        ChannelEvent::Diagnostic {
            code: "native_write_requires_reconciliation",
        },
        ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }),
    ]);
    peer.closed = true;
    Some(turn_key)
}

fn queue_usage(factory: &SyntheticFactory, request: &Value) -> Option<String> {
    let peer = peer_with_turn(factory, request["instance"].as_str().unwrap())?;
    let mut peer = peer.lock().unwrap();
    let turn_key = peer.turns.last()?.clone();
    peer.events.push_back(ChannelEvent::UsageUpdated {
        turn_key: turn_key.clone(),
        usage: request.get("report").expect("usage command report").clone(),
    });
    Some(turn_key)
}

/// Synthetic presentation input only; protocol parsing is verified by the
/// runtime/host suites. It still traverses the durable production question path.
fn queue_question(factory: &SyntheticFactory, request: &Value) -> Option<String> {
    let peer = peer_with_turn(factory, request["instance"].as_str().unwrap())?;
    let mut peer = peer.lock().unwrap();
    let turn_key = peer.turns.last()?.clone();
    let request_id = request["id"].as_str().unwrap().to_owned();
    peer.events.push_back(ChannelEvent::QuestionRequested {
        turn_key: turn_key.clone(),
        request_id: request_id.clone(),
        question: request["text"].as_str().unwrap().to_owned(),
        input: serde_json::from_value(request["input"].clone()).unwrap(),
    });
    Some(format!("{turn_key}:question:{request_id}"))
}

fn queue_mcp_startup(factory: &SyntheticFactory, request: &Value) -> Option<String> {
    let peer = peer_with_turn(factory, request["instance"].as_str().unwrap())?;
    let mut peer = peer.lock().unwrap();
    let session = peer.context.as_ref()?.session_id.clone();
    let name = request["name"].as_str().unwrap().to_owned();
    peer.events.push_back(ChannelEvent::McpStartupStatus {
        native_session: NativeSessionId::new(format!("native-{session}")).unwrap(),
        name: name.clone(),
        status: serde_json::from_value(request["status"].clone()).unwrap(),
    });
    Some(name)
}

fn queue_pi_skills(factory: &SyntheticFactory, request: &Value) -> Option<String> {
    let peer = peer_with_turn(factory, request["instance"].as_str().unwrap())?;
    let mut peer = peer.lock().unwrap();
    let session = peer.context.as_ref()?.session_id.clone();
    peer.events.push_back(ChannelEvent::PiSkillsReported {
        native_session: NativeSessionId::new(format!("native-{session}")).unwrap(),
        report: serde_json::from_value(request["report"].clone()).unwrap(),
    });
    Some("pi-skill-commands".into())
}

#[test]
fn unconfirmed_exit_commands_wait_for_a_native_turn() {
    let factory = SyntheticFactory::default();
    let request = json!({"instance":"worker"});
    assert!(queue_unconfirmed_exit(&factory, &request).is_none());
    let peer = Arc::new(Mutex::new(Peer::default()));
    factory
        .0
        .lock()
        .unwrap()
        .insert("starting".into(), peer.clone());
    assert!(queue_unconfirmed_exit(&factory, &request).is_none());
    assert!(!peer.lock().unwrap().closed);
    assert!(peer.lock().unwrap().events.is_empty());
}

#[test]
fn pi_skill_commands_wait_for_a_native_turn() {
    let factory = SyntheticFactory::default();
    let request =
        json!({"instance":"worker","report":{"status":"reported","entries":[],"truncated":false}});
    assert!(queue_pi_skills(&factory, &request).is_none());
    let peer = Arc::new(Mutex::new(Peer::default()));
    factory
        .0
        .lock()
        .unwrap()
        .insert("starting".into(), peer.clone());
    assert!(queue_pi_skills(&factory, &request).is_none());
    assert!(peer.lock().unwrap().events.is_empty());
}

#[test]
fn mcp_commands_wait_for_a_native_turn() {
    let factory = SyntheticFactory::default();
    let request = json!({"instance":"worker","name":"docs","status":"ready"});
    assert!(queue_mcp_startup(&factory, &request).is_none());
    let peer = Arc::new(Mutex::new(Peer::default()));
    factory
        .0
        .lock()
        .unwrap()
        .insert("starting".into(), peer.clone());
    assert!(queue_mcp_startup(&factory, &request).is_none());
    assert!(peer.lock().unwrap().events.is_empty());
}

#[test]
fn question_commands_wait_for_a_native_turn() {
    let factory = SyntheticFactory::default();
    let request = json!({"instance":"worker","id":"early","text":"范围？","input":{"kind":"input","placeholder":null}});
    assert!(queue_question(&factory, &request).is_none());
    let peer = Arc::new(Mutex::new(Peer::default()));
    factory
        .0
        .lock()
        .unwrap()
        .insert("starting".into(), peer.clone());
    assert!(queue_question(&factory, &request).is_none());
    assert!(peer.lock().unwrap().events.is_empty());
}

#[test]
fn usage_commands_wait_for_a_native_turn() {
    let factory = SyntheticFactory::default();
    let request = json!({"instance":"worker","report":{"source":"upstream"}});
    assert!(queue_usage(&factory, &request).is_none());
    let peer = Arc::new(Mutex::new(Peer::default()));
    factory
        .0
        .lock()
        .unwrap()
        .insert("starting".into(), peer.clone());
    assert!(queue_usage(&factory, &request).is_none());
    assert!(peer.lock().unwrap().events.is_empty());
}

#[test]
fn permission_commands_wait_for_a_native_turn() {
    let factory = SyntheticFactory::default();
    let request = json!({"instance":"worker","id":"early","name":"Read","input":{"file_path":"C:/synthetic/input.txt"}});
    assert!(queue_permission(&factory, &request).is_none());

    let peer = Arc::new(Mutex::new(Peer::default()));
    factory
        .0
        .lock()
        .unwrap()
        .insert("starting".into(), peer.clone());
    assert!(queue_permission(&factory, &request).is_none());
    assert!(peer.lock().unwrap().events.is_empty());
}

/// Occupies one push slot the way another page would. A slot a closed page
/// still holds is freed once the service notices, so a refusal is retried
/// for a few seconds.
async fn hold_stream(address: &str, token: &str, project: &str) -> Option<tokio::net::TcpStream> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
        socket
            .write_all(
                format!(
                    "GET /api/v1/projects/{project}/feed/stream HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut head = [0u8; 64];
        let read = socket.read(&mut head).await.unwrap();
        if head[..read].starts_with(b"HTTP/1.1 200") {
            return Some(socket);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    None
}

#[test]
#[ignore = "serves a live synthetic Project for browser QA until a stop command"]
fn serve_push_visual_fixture() {
    let root = PathBuf::from(std::env::var_os("PRISMLAB_QA_DIR").expect("PRISMLAB_QA_DIR"));
    let web = PathBuf::from(std::env::var_os("PRISMLAB_QA_WEB").expect("PRISMLAB_QA_WEB"));
    let scenario = std::env::var("PRISMLAB_QA_SCENARIO").unwrap_or_default();
    let tool_records = scenario == "tool_records";
    let pi_tool_records = scenario == "pi_tool_records";
    let evidence = scenario == "evidence";
    let workflows = scenario == "workflows" || tool_records || pi_tool_records || evidence;
    let materials = scenario == "materials" || workflows;
    let fine = scenario == "fine_rules";
    let budget = scenario == "budget";
    let reopen = std::env::var("PRISMLAB_QA_REOPEN").is_ok_and(|value| value == "1");
    let port = std::env::var("PRISMLAB_QA_PORT")
        .ok()
        .map(|value| value.parse::<u16>().expect("PRISMLAB_QA_PORT"))
        .unwrap_or(0);
    let seconds = std::env::var("PRISMLAB_QA_SECONDS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(1200);
    assert!((1..=7200).contains(&seconds));
    let workspace = root.join(if workflows {
        "界面验收 · 示例数据"
    } else {
        "workspace"
    });
    fs::create_dir_all(&workspace).unwrap();
    for name in ["private", "control"] {
        fs::create_dir_all(root.join(name)).unwrap();
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async move {
        let project = "push-qa";
        let factory = SyntheticFactory::default();
        let server = crate::LocalServer::bind_with_channels(
            crate::Config {
                workspace: workspace.clone(),
                private_state: root.join("private"),
                project: ProjectId::new(project).unwrap(),
                web_dir: web,
                port,
                ready_file: None,
                parent_stdin: false,
                agent_config_root: None,
            },
            Box::new(factory.clone()),
        )
        .await
        .unwrap();
        let state = server.default_project();
        if evidence {
            let program = bridge_binary().with_file_name(if cfg!(windows) { "prismlab-web.exe" } else { "prismlab-web" });
            assert!(program.is_file(), "build the production PDF helper before visual QA");
            *state.pdf_helper_override.lock().unwrap() = Some(crate::pdf_evidence::PdfHelper::from_executable(program));
        }
        if !reopen {
            if fine {
                fs::create_dir_all(root.join("workspace/src")).unwrap();
                fs::write(root.join("workspace/src/allowed.txt"), "synthetic before\n")
                    .unwrap();
                fs::write(root.join("workspace/input.txt"), "synthetic input\n").unwrap();
            }
            let mut owner = state.owned.lock().unwrap();
            if evidence {
                use lopdf::{Document, Stream, dictionary};
                let mut pdf = Document::with_version("1.5");
                let pages_id = pdf.new_object_id();
                let font = pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
                let resources = pdf.add_object(dictionary! {"Font"=>dictionary! {"F1"=>font}});
                let mut pages = Vec::new();
                for (title, text) in [("Research Notes", "Synthetic evidence for interface review."), ("Evidence - page 2", "The second physical page retains its exact source identity.")] {
                    let content = pdf.add_object(Stream::new(dictionary! {}, format!("BT /F1 24 Tf 50 710 Td ({title}) Tj /F1 12 Tf 0 -40 Td ({text}) Tj ET").into_bytes()));
                    let page = pdf.add_object(dictionary! {"Type"=>"Page","Parent"=>pages_id,"Contents"=>content,"Resources"=>resources,"MediaBox"=>vec![0.into(),0.into(),600.into(),800.into()]});
                    pages.push(page.into());
                }
                pdf.objects.insert(pages_id,dictionary! {"Type"=>"Pages","Kids"=>pages,"Count"=>2}.into());
                let catalog=pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages_id});pdf.trailer.set("Root",catalog);pdf.save(workspace.join("evidence-paper.pdf")).unwrap();
                for (id,title,content) in [
                    ("evidence-note","检索实验记录 · 引用示例",json!({"kind":"markdown","text":"# 检索实验记录\r\n以下是用于界面验收的合成数据。\r\n方法 A：验证得分 0.81，保持相同样本划分。\r\n方法 B：验证得分 0.84，增加重排序步骤。\r\n🧪 下一步：核对误差与重复运行结果。\r\n"})),
                    ("evidence-paper","研究附录 · PDF 两页示例",json!({"kind":"workspace_file","path":"evidence-paper.pdf"})),
                ] {
                    owner.write_project_material(&format!("seed-{id}"),id,None,serde_json::from_value(json!({"title":title,"category":"证据","tags":["合成示例"],"content":content,"change_note":"建立界面验收样本","origin":null,"inputs":[]})).unwrap()).unwrap();
                }
            }
            if workflows {
                fs::write(workspace.join("VERIFICATION.md"), "# 界面验收环境\n\n本项目使用示例数据和内存合成通道；没有调用真实 Agent、模型或外部服务。实例名称展示正常产品用法，不代表真实运行证据。\n").unwrap();
            }
            let coordinator = if workflows {
                ("main", AgentRuntime::Codex, "研究协调")
            } else if fine {
                ("main", AgentRuntime::Claude, "Claude 主控 · 合成 QA")
            } else {
                ("main", AgentRuntime::Codex, "Codex 主控 · 合成 QA")
            };
            for (id, runtime, label) in [
                coordinator,
                ("worker", if pi_tool_records { AgentRuntime::Catalog("pi".into()) } else if tool_records { AgentRuntime::Codex } else { AgentRuntime::Claude }, if workflows { "方法复核" } else { "Claude Code 执行者 · 合成 QA" }),
            ] {
                owner
                    .put_instance(
                        &format!("instance-{id}"),
                        0,
                        AgentInstance {
                            reasoning_effort: None, reasoning_native_reset: false,
                            service_tier: None,
                            fast_mode: None,
                            ultracode: None,
                            instance_id: id.into(),
                            version: 0,
                            label: label.into(),
                            runtime,
                            model: None,
                            role_description: None,
                            profile: None,
                        },
                    )
                    .unwrap();
            }
            let version = owner.state().unwrap().version;
            owner
                .select_coordinator(
                    "select-main",
                    version,
                    "main",
                    vec!["worker".into()],
                    if fine { ControlMode::Fine } else { ControlMode::Automatic },
                )
                .unwrap();
            let version = owner.state().unwrap().version;
            owner
                .authorize("synthetic-only", version, true, true, 30)
                .unwrap();
            let version = owner.state().unwrap().version;
            owner
                .send(
                    "qa-user-message",
                    version,
                    if workflows {
                        "请整理检索实验的已有材料，比较三组方法的质量与耗时。先核对结果与输入版本，再讨论是否需要补充实验。"
                    } else if fine {
                        "【合成 QA】请提出任务工具规则，在页面批准后再派发。只检查规则展示、冻结和审批状态，不运行真实 Agent 或命令。"
                    } else if budget {
                        "【合成 QA】核对报告用量护栏：只注入合成用量，验证新轮准入、结果保存和未知用量恢复，不运行真实模型。"
                    } else if materials {
                        "【合成 QA】请派一位执行者核对研究资料与成果：保存输入版本、登记结果表和图表，并确认旧版本仍可查看。仅使用示例数据，不运行真实 Agent。"
                    } else {
                        "【合成 QA】请派一位执行者核对推送：新记录应在主对话与执行者卡片上即时出现。只检查界面，不运行真实 Agent。"
                    },
                )
                .unwrap();
            for _ in 0..3 {
                owner.tick().unwrap();
            }
            let main = factory.context("main");
            let task_requirements = if fine {
                fine_requirements()
            } else if budget {
                budget_requirements()
            } else {
                requirements(if workflows { "复核检索实验的结果与输入版本" } else if materials { "【合成 QA】核对资料版本与成果展示" } else { "【合成 QA】核对推送失效通知" }, materials)
            };
            owner
                .bridge(
                    &main.bridge_token,
                    tool(
                        json!(1),
                        "lab_dispatch",
                        json!({"instance_id":"worker","requirements":task_requirements}),
                    ),
                )
                .unwrap()
                .unwrap();
            factory.text(
                "main",
                "qa-intro",
                if workflows {
                    "我会先让方法复核核查结果表与资料版本。我负责汇总可比较的结论，并把仍缺少的证据单独列出。"
                } else if fine {
                    "【合成 QA】已提出派发：批准读取、src 内编辑，以及固定目录中的 cargo test --offline。请在页面核对并批准；本夹具只注入合成协议事实，不实际执行工具。"
                } else if budget {
                    "【合成 QA】已派发报告用量核对任务。后续报告由合成原生事件进入持久账本，不直接改写预算合计。"
                } else if materials {
                    "【合成 QA】已派发资料与成果核对任务。工作区里的报告、结果表和图表均为验收示例；接下来核对登记、版本、任务关联与内容展示。"
                } else {
                    "【合成 QA】已派发一项推送核对任务。后续文字由 QA 驱动按时间写入，用来比较推送与轮询的显示延迟。"
                },
            );
            for _ in 0..3 {
                owner.tick().unwrap();
            }
            if !fine {
                factory.text("worker", "qa-worker-intro", if workflows { "先核对三组方法的结果表、样本划分与计时口径，再把结果整理成可追溯的报告。" } else if materials { "【合成 QA】开始核对示例资料与成果，保持任务和版本归属。" } else if budget { "【合成 QA】开始核对报告用量与准入状态；这里的报告均为合成测试输入。" } else { "【合成 QA】开始核对推送。" });
                for _ in 0..3 {
                    owner.tick().unwrap();
                }
            }
        }
        // The service alone owns the Project from here, as in production.
        drop(state);
        let url = server.launch_url();
        let address = server.address().to_string();
        let token = url.rsplit("token=").next().unwrap().to_owned();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let running = tokio::spawn(server.run_until(async {
            let _ = stopped.await;
        }));
        let fine_test_command = fine.then(|| {
            prismlab_host::approved_test_command(
                &root.join("workspace"),
                &prismlab_application::FineTestCommand {
                    directory: ".".into(),
                    command: "cargo test --offline".into(),
                },
            )
            .unwrap()
        });
        fs::write(
            root.join("launch.json"),
            serde_json::to_vec_pretty(&json!({
                "url": url, "project_id": project, "pid": std::process::id(),
                "scenario": if pi_tool_records { "pi_tool_records" } else if tool_records { "tool_records" } else if workflows { "workflows" } else if fine { "fine_rules" } else if budget { "budget" } else if materials { "materials" } else { "push" },
                "fine_test_command": fine_test_command,
                "reopened": reopen,
                "purpose": "synthetic browser QA; never evidence of real Agent/model execution",
            }))
            .unwrap(),
        )
        .unwrap();
        println!("QA ready: {}", root.join("launch.json").display());
        let control = root.join("control");
        let mut held = vec![];
        let mut stop = Some(stop);
        let deadline = Instant::now() + Duration::from_secs(seconds);
        'commands: while Instant::now() < deadline {
            let mut names = fs::read_dir(&control)
                .unwrap()
                .filter_map(|entry| {
                    let path = entry.ok()?.path();
                    (path.extension()? == "json").then_some(path)
                })
                .filter(|path| !path.with_extension("done").exists())
                .collect::<Vec<_>>();
            names.sort();
            for path in names {
                let Ok(command) = serde_json::from_slice::<Value>(&fs::read(&path).unwrap()) else {
                    // Still being written; read it on the next round.
                    continue;
                };
                let mut result = json!("ok");
                if let Some(say) = command.get("say") {
                    factory.text(
                        say["instance"].as_str().unwrap(),
                        say["id"].as_str().unwrap(),
                        say["text"].as_str().unwrap(),
                    );
                } else if let Some(tool) = command.get("tool") {
                    factory.tool(
                        tool["instance"].as_str().unwrap(),
                        tool["item"].as_str().unwrap(),
                        tool["name"].as_str().unwrap(),
                        tool["done"].as_bool().unwrap(),
                        tool["payload"].clone(),
                    );
                } else if let Some(finish) = command.get("finish") {
                    factory.finish(finish["instance"].as_str().unwrap());
                } else if let Some(exit) = command.get("unconfirmed_exit") {
                    let Some(turn_id) = queue_unconfirmed_exit(&factory, exit) else {
                        continue;
                    };
                    result = json!({"turn_id":turn_id});
                } else if let Some(usage) = command.get("usage") {
                    let Some(turn_id) = queue_usage(&factory, usage) else {
                        continue;
                    };
                    result = json!({"turn_id":turn_id});
                } else if let Some(question) = command.get("question") {
                    let Some(id) = queue_question(&factory, question) else {
                        continue;
                    };
                    result = json!({"question_id":id});
                } else if let Some(mcp) = command.get("mcp_startup") {
                    let Some(name) = queue_mcp_startup(&factory, mcp) else {
                        continue;
                    };
                    result = json!({"server_name":name});
                } else if let Some(skills) = command.get("pi_skills") {
                    let Some(name) = queue_pi_skills(&factory, skills) else {
                        continue;
                    };
                    result = json!({"observation":name});
                } else if let Some(permission) = command.get("permission") {
                    let Some(approval_id) = queue_permission(&factory, permission) else {
                        continue;
                    };
                    result = json!({"approval_id":approval_id});
                } else if let Some(call) = command.get("call") {
                    let context = factory.context(call["instance"].as_str().unwrap());
                    let responses = run_bridge(
                        &format!("http://{address}/api/bridge/v1"),
                        &context.bridge_token,
                        vec![tool(
                            call["id"].clone(),
                            call["name"].as_str().unwrap(),
                            call["arguments"].clone(),
                        )],
                    )
                    .await;
                    result = json!(responses);
                } else if let Some(count) = command.get("hold_streams") {
                    for _ in 0..count.as_u64().unwrap() {
                        held.extend(hold_stream(&address, &token, project).await);
                    }
                    result = json!(held.len());
                } else if command.get("release_streams").is_some() {
                    held.clear();
                } else if command.get("stop").is_some() {
                    let applied = now_ms();
                    fs::write(path.with_extension("done"), json!({"at_ms":applied}).to_string())
                        .unwrap();
                    if let Some(stop) = stop.take() {
                        let _ = stop.send(());
                    }
                    break 'commands;
                } else {
                    result = json!("unknown command");
                }
                fs::write(
                    path.with_extension("done"),
                    json!({"at_ms":now_ms(),"result":result}).to_string(),
                )
                .unwrap();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        drop(held);
        if let Some(stop) = stop.take() {
            let _ = stop.send(());
        }
        let outcome = tokio::time::timeout(Duration::from_secs(20), running).await;
        let finished = now_ms();
        fs::write(
            root.join("stopped.json"),
            json!({"at_ms":finished,"run_until":format!("{outcome:?}")}).to_string(),
        )
        .unwrap();
        println!("QA stopped: {outcome:?}");
    });
}
