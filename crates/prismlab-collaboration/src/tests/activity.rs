use super::output::{HEAD_MAX, HELD_MAX, TAIL_MAX, UNVERIFIED_LINE};
use super::*;
use crate::{ActivityOutput, DurationSource, MessageAuthor, PlanStepStatus as Step, TurnState};
use serde_json::json;

fn turn() -> ChatTurn {
    ChatTurn {
        id: "turn-1".into(),
        instance_id: "main".into(),
        session_id: "session".into(),
        attempt_id: "attempt".into(),
        role: MessageAuthor::Coordinator,
        task_id: Some("task-1".into()),
        run_id: Some("run-1".into()),
        revision: Some(2),
        messages: vec!["input".into()],
        redelivered: vec![],
        continuation_of: None,
        auto_continued_by: None,
        state: TurnState::Running,
        native_turn_id: None,
        summary_only: false,
        last_activity_at_ms: None,
        context: None,
    }
}

fn entry() -> ActivityEntry {
    ActivityEntry::new("act:turn-1:item".into(), &turn())
}

fn observe(entry: &mut ActivityEntry, name: &str, completed: bool, payload: Value) -> bool {
    entry.observe(name, completed, &payload, None, Some(100))
}

fn record(entry: &mut ActivityEntry) -> ActivityRecord {
    entry.snapshot().0
}

fn details(entry: &mut ActivityEntry) -> Vec<ActivityDetailText> {
    entry.snapshot().1.unwrap_or_default()
}

/// Everything that would be stored for this item, including detail bodies.
fn stored(entry: &mut ActivityEntry) -> String {
    let (record, details) = entry.snapshot();
    let mut text = serde_json::to_string(&record).unwrap();
    for detail in details.unwrap_or_default() {
        text.push_str(&serde_json::to_string(&detail).unwrap());
    }
    text
}

fn head(entry: &mut ActivityEntry) -> String {
    record(entry)
        .output
        .map(|output| output.head)
        .unwrap_or_default()
}

fn shown(label: &str, value: &str) -> ActivityField {
    ActivityField {
        label: label.into(),
        value: Some(value.into()),
        hidden: false,
    }
}

fn hidden(label: &str) -> ActivityField {
    ActivityField {
        label: label.into(),
        value: None,
        hidden: true,
    }
}

#[test]
fn command_deltas_append_and_the_final_snapshot_replaces_output() {
    let mut tool = entry();
    assert!(observe(
        &mut tool,
        "commandExecution",
        false,
        json!({"type":"commandExecution","command":"cargo test","cwd":"D:/work","status":"inProgress"})
    ));
    let started = record(&mut tool);
    assert_eq!(started.status, ActivityStatus::Started);
    assert_eq!(started.kind, ActivityKind::Command);
    assert_eq!(started.tool_name, "commandExecution");
    assert_eq!(started.summary, "cargo test");
    assert_eq!(started.input, vec![shown("命令", "cargo test")]);
    assert_eq!(started.cwd.as_deref(), Some("D:/work"));
    assert_eq!(started.started_at_ms, Some(100));
    assert_eq!(started.task_id.as_deref(), Some("task-1"));
    assert_eq!(started.run_id.as_deref(), Some("run-1"));
    assert_eq!(started.revision, Some(2));
    assert!(started.output.is_none());
    assert!(tool.output("commandExecution", "first\n", true));
    assert!(tool.output("commandExecution", "second\n", true));
    let streaming = record(&mut tool).output.unwrap();
    assert_eq!(streaming.head, "first\nsecond\n");
    assert_eq!(streaming.total_bytes, 13);
    assert_eq!(record(&mut tool).status, ActivityStatus::Started);
    assert!(tool.observe(
        "commandExecution",
        true,
        &json!({"type":"commandExecution","command":"cargo test","cwd":"D:/work","aggregatedOutput":"final result","exitCode":1,"status":"failed"}),
        Some(8213),
        Some(9000),
    ));
    let done = record(&mut tool);
    assert_eq!(done.status, ActivityStatus::Failed);
    assert_eq!(done.exit_code, Some(1));
    assert_eq!(done.output.as_ref().unwrap().head, "final result");
    assert_eq!(done.ended_at_ms, Some(9000));
    assert_eq!(done.duration(), Some((8213, DurationSource::Native)));
    assert!(tool.is_terminal());
    assert!(!tool.output("commandExecution", "late duplicate\n", true));
    assert!(!observe(
        &mut tool,
        "commandExecution",
        true,
        json!({"type":"commandExecution","command":"cargo test","status":"completed"})
    ));
    assert_eq!(head(&mut tool), "final result");
    assert!(!stored(&mut tool).contains("first"));
}

#[test]
fn exit_status_alone_decides_success_and_declined_items_did_not_run() {
    let mut tool = entry();
    observe(
        &mut tool,
        "commandExecution",
        true,
        json!({"type":"commandExecution","command":"ls","status":"completed","exitCode":0}),
    );
    assert_eq!(record(&mut tool).status, ActivityStatus::Completed);
    let mut tool = entry();
    observe(
        &mut tool,
        "commandExecution",
        true,
        json!({"type":"commandExecution","command":"rm -r x","status":"declined"}),
    );
    let declined = record(&mut tool);
    assert_eq!(declined.status, ActivityStatus::Declined);
    assert_eq!(declined.exit_code, None);
    let mut tool = entry();
    observe(
        &mut tool,
        "commandExecution",
        false,
        json!({"type":"commandExecution","command":["not","a","string"],"cwd":7}),
    );
    let odd = record(&mut tool);
    assert!(odd.flags.unsupported_shape);
    assert!(odd.input.is_empty() && odd.cwd.is_none());
}

#[test]
fn claude_results_keep_arguments_and_only_an_explicit_error_fails() {
    let mut tool = entry();
    tool.observe(
        "Bash",
        false,
        &json!({"type":"tool_use","input":{"command":"echo ok","env":{"PRIVATE":"must not show"}}}),
        None,
        Some(10),
    );
    tool.observe(
        "Bash",
        true,
        &json!({"type":"tool_result","content":"the word failed in plain text","is_error":false}),
        None,
        Some(25),
    );
    let done = record(&mut tool);
    assert_eq!(done.status, ActivityStatus::Completed);
    assert_eq!(done.kind, ActivityKind::Command);
    assert_eq!(done.tool_name, "Bash");
    assert_eq!(done.input, vec![shown("命令", "echo ok"), hidden("env")]);
    assert_eq!(done.flags.hidden_fields, 1);
    assert_eq!(done.duration(), Some((15, DurationSource::Lab)));
    assert!(!stored(&mut tool).contains("must not show"));
    let mut failing = entry();
    observe(
        &mut failing,
        "Bash",
        true,
        json!({"type":"tool_result","content":"actual error","is_error":true}),
    );
    assert_eq!(record(&mut failing).status, ActivityStatus::Failed);
    assert_eq!(record(&mut failing).duration(), None);
}

#[test]
fn lab_tool_errors_are_readable_but_meta_environment_and_unknown_shapes_are_not() {
    let mut tool = entry();
    observe(
        &mut tool,
        "mcpToolCall",
        true,
        json!({"type":"mcpToolCall","server":"prismlab","tool":"lab_submit","arguments":{"adopted_revision":1,"summary":"ready"},"error":{"message":"user rejected MCP tool call"},"status":"failed","_meta":{"credential":"never"},"environment":{"PATH":"not shown"}}),
    );
    let done = record(&mut tool);
    assert_eq!(done.kind, ActivityKind::LabTool);
    assert_eq!(done.tool_name, "mcp__prismlab__lab_submit");
    assert_eq!(done.status, ActivityStatus::Failed);
    assert_eq!(done.summary, "ready");
    assert_eq!(
        done.input,
        vec![shown("采用修订", "1"), shown("摘要", "ready")]
    );
    assert_eq!(head(&mut tool), "user rejected MCP tool call");
    let text = stored(&mut tool);
    assert!(!text.contains("never") && !text.contains("not shown"));
    let mut future = entry();
    observe(
        &mut future,
        "futureTool",
        true,
        json!({"type":"futureTool","output":"unsafe dump"}),
    );
    let unknown = record(&mut future);
    assert!(unknown.flags.unsupported_shape);
    assert_eq!(unknown.kind, ActivityKind::Other);
    assert!(unknown.output.is_none() && unknown.input.is_empty());
    assert!(!stored(&mut future).contains("unsafe dump"));
}

#[test]
fn split_credential_lines_are_held_and_redacted_before_storage() {
    let mut tool = entry();
    tool.output("commandExecution", "API_KE", true);
    let held = record(&mut tool).output.unwrap();
    assert_eq!((held.total_bytes, held.held_bytes), (0, 6));
    assert!(!stored(&mut tool).contains("API_KE"));
    tool.output(
        "commandExecution",
        "Y=sensitive-value\nordinary output\nPATH=private-path\nPath=mixed-case-path\n",
        true,
    );
    let text = stored(&mut tool);
    assert!(!text.contains("sensitive-value") && !text.contains("private-path"));
    assert!(!text.contains("mixed-case-path"));
    assert_eq!(
        head(&mut tool),
        format!("{HIDDEN}\nordinary output\n{HIDDEN}\n{HIDDEN}\n")
    );
    assert_eq!(record(&mut tool).status, ActivityStatus::OutputOnly);
    assert_eq!(record(&mut tool).kind, ActivityKind::Command);
}

#[test]
fn credential_shapes_are_hidden_in_output_inputs_and_diffs() {
    let mut tool = entry();
    tool.output(
        "commandExecution",
        "ok\nAuthorization: Basic dXNlcjpwYXNz\ncurl https://user:pass@example.com/x\nGET https://example.com/a?key=v\n-----BEGIN OPENSSH PRIVATE KEY-----\n",
        true,
    );
    tool.output("commandExecution", "b3BlbnNzaC1rZXk\n", true);
    tool.output(
        "commandExecution",
        "-----END OPENSSH PRIVATE KEY-----\nexport TOKEN_VALUE=abc\nafter\n",
        true,
    );
    assert_eq!(
        head(&mut tool),
        format!(
            "ok\n{HIDDEN}\n{HIDDEN}\n{HIDDEN}\n{HIDDEN}\n{HIDDEN}\n{HIDDEN}\n{HIDDEN}\nafter\n"
        )
    );
    let text = stored(&mut tool);
    for secret in [
        "dXNlcjpwYXNz",
        "user:pass",
        "key=v",
        "b3BlbnNzaC1rZXk",
        "abc",
    ] {
        assert!(!text.contains(secret), "{secret}");
    }
    let mut edit = entry();
    observe(
        &mut edit,
        "Write",
        false,
        json!({"type":"tool_use","input":{"file_path":"src/config.rs","content":"let a = 1;\nDATABASE_URL=postgres://u:p@h/db\n"}}),
    );
    let diff = &details(&mut edit)[0];
    assert!(diff.text.contains("+let a = 1;"));
    assert!(diff.text.contains(&format!("+{HIDDEN}")));
    assert!(!stored(&mut edit).contains("u:p@h"));
    let mut url = entry();
    observe(
        &mut url,
        "WebFetch",
        false,
        json!({"type":"tool_use","input":{"url":"https://user:secret@example.com/docs","prompt":"summarize"}}),
    );
    let fetched = record(&mut url);
    assert_eq!(fetched.input, vec![hidden("网址"), hidden("prompt")]);
    assert_eq!(fetched.summary, "");
    assert!(!stored(&mut url).contains("secret@"));
}

#[test]
fn codex_file_changes_list_each_file_and_keep_private_files_without_content() {
    let mut tool = entry();
    observe(
        &mut tool,
        "fileChange",
        true,
        json!({"type":"fileChange","status":"completed","changes":[
            {"path":"src/main.rs","kind":{"type":"update","move_path":null},"diff":"@@ -1 +1 @@\n-old\n+ new line\n"},
            {"path":".env","kind":{"type":"add"},"diff":"PRIVATE=not-visible"},
            {"path":"docs/new.md","kind":{"type":"add"},"diff":"hello\nworld\n"},
            {"path":"a.rs","kind":{"type":"update","move_path":"b.rs"},"diff":"@@ -2 +2 @@\n-x\n+y\n"},
            {"path":"gone.txt","kind":"delete","diff":"bye\n"},
            {"path":"notes.txt","kind":{"type":"mystery"}},
            {"kind":{"type":"add"}}
        ]}),
    );
    let done = record(&mut tool);
    assert_eq!(done.kind, ActivityKind::FileChange);
    assert_eq!(done.status, ActivityStatus::Completed);
    assert_eq!(done.summary, "7 个文件");
    assert!(done.flags.private_file && done.flags.unsupported_shape);
    let files = done
        .files
        .iter()
        .map(|file| {
            (
                file.path.clone().unwrap(),
                file.hidden,
                file.change,
                file.additions,
                file.deletions,
                file.detail_id.clone(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        files,
        vec![
            (
                "src/main.rs".into(),
                false,
                FileChangeKind::Modified,
                Some(1),
                Some(1),
                Some("d1".into())
            ),
            (".env".into(), true, FileChangeKind::Added, None, None, None),
            (
                "docs/new.md".into(),
                false,
                FileChangeKind::Added,
                Some(2),
                Some(0),
                Some("d2".into())
            ),
            (
                "a.rs".into(),
                false,
                FileChangeKind::Renamed,
                Some(1),
                Some(1),
                Some("d3".into())
            ),
            (
                "gone.txt".into(),
                false,
                FileChangeKind::Deleted,
                Some(0),
                Some(1),
                Some("d4".into())
            ),
            (
                "notes.txt".into(),
                false,
                FileChangeKind::Unknown,
                None,
                None,
                None
            ),
        ]
    );
    let bodies = details(&mut tool);
    assert_eq!(
        bodies[0].text,
        "--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-old\n+ new line\n"
    );
    assert_eq!(
        bodies[1].text,
        "--- a/docs/new.md\n+++ b/docs/new.md\n@@ -0,0 +1,2 @@\n+hello\n+world\n"
    );
    assert_eq!(
        bodies[3].text,
        "--- a/gone.txt\n+++ b/gone.txt\n@@ -1,1 +0,0 @@\n-bye\n"
    );
    assert_eq!(done.details.len(), 4);
    assert_eq!(done.details[1].bytes, bodies[1].text.len() as u64);
    assert!(!stored(&mut tool).contains("not-visible"));
    let mut one = entry();
    observe(
        &mut one,
        "fileChange",
        false,
        json!({"type":"fileChange","changes":[{"path":"src/lib.rs","kind":{"type":"update"},"diff":"+a\n"}]}),
    );
    assert_eq!(record(&mut one).summary, "src/lib.rs");
    let mut bad = entry();
    observe(&mut bad, "fileChange", false, json!({"type":"fileChange"}));
    assert!(record(&mut bad).flags.unsupported_shape);
}

#[test]
fn diffs_are_bounded_per_file_and_per_call_and_listing_is_bounded() {
    let big = (0..3000)
        .map(|n| format!("+added line number {n:05} with some padding text"))
        .collect::<Vec<_>>()
        .join("\n");
    let changes = (0..5)
        .map(|n| json!({"path":format!("src/file{n}.rs"),"kind":{"type":"update"},"diff":big}))
        .collect::<Vec<_>>();
    let mut tool = entry();
    observe(
        &mut tool,
        "fileChange",
        true,
        json!({"type":"fileChange","status":"completed","changes":changes}),
    );
    let bodies = details(&mut tool);
    assert_eq!(bodies.len(), 5);
    assert!(bodies.iter().all(|detail| detail.truncated));
    assert!(
        bodies
            .iter()
            .all(|detail| detail.text.len() <= FILE_DIFF_MAX)
    );
    assert!(bodies.iter().map(|detail| detail.text.len()).sum::<usize>() <= CALL_DIFF_MAX);
    assert!(bodies[4].text.len() < 4096);
    // True counts come from the native diff, not from the bounded text.
    assert_eq!(record(&mut tool).files[0].additions, Some(3000));
    let many = (0..70)
        .map(|n| json!({"path":format!("f{n}"),"kind":{"type":"add"}}))
        .collect::<Vec<_>>();
    let mut listed = entry();
    observe(
        &mut listed,
        "fileChange",
        true,
        json!({"type":"fileChange","status":"completed","changes":many}),
    );
    let done = record(&mut listed);
    assert_eq!(done.files.len(), FILES_MAX);
    assert_eq!(done.summary, "70 个文件");
}

#[test]
fn claude_edits_become_unified_diffs_and_private_files_keep_only_the_path() {
    let mut tool = entry();
    observe(
        &mut tool,
        "Edit",
        false,
        json!({"type":"tool_use","input":{"file_path":"src/lib.rs","old_string":"a\nb\nc\n","new_string":"a\nB\nc\nd\n","replace_all":false}}),
    );
    let started = record(&mut tool);
    assert_eq!(started.kind, ActivityKind::FileChange);
    assert_eq!(started.summary, "src/lib.rs");
    assert_eq!(
        started.input,
        vec![shown("路径", "src/lib.rs"), shown("全部替换", "false")]
    );
    let file = &started.files[0];
    assert_eq!(
        (
            file.change,
            file.additions,
            file.deletions,
            file.detail_id.as_deref()
        ),
        (FileChangeKind::Modified, Some(2), Some(1), Some("d1"))
    );
    assert_eq!(
        details(&mut tool)[0].text,
        "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,4 @@\n a\n-b\n+B\n c\n+d\n"
    );
    observe(
        &mut tool,
        "Edit",
        true,
        json!({"type":"tool_result","content":"The file src/lib.rs has been updated."}),
    );
    assert_eq!(record(&mut tool).status, ActivityStatus::Completed);
    assert_eq!(record(&mut tool).files.len(), 1);
    let mut private = entry();
    observe(
        &mut private,
        "Write",
        false,
        json!({"type":"tool_use","input":{"file_path":"D:/work/.env.local","content":"PLAIN=value-not-visible"}}),
    );
    observe(
        &mut private,
        "Write",
        true,
        json!({"type":"tool_result","content":"wrote value-not-visible"}),
    );
    let done = record(&mut private);
    assert!(done.flags.private_file);
    assert_eq!(done.files[0].path.as_deref(), Some("D:/work/.env.local"));
    assert!(done.files[0].hidden && done.files[0].detail_id.is_none());
    assert_eq!(head(&mut private), HIDDEN);
    assert!(!stored(&mut private).contains("value-not-visible"));
    let mut write = entry();
    observe(
        &mut write,
        "Write",
        false,
        json!({"type":"tool_use","input":{"file_path":"notes/new.md","content":"one\ntwo\n"}}),
    );
    let file = &record(&mut write).files[0];
    // An overwritten file's old content is unknown: no deletion count.
    assert_eq!(
        (file.change, file.additions, file.deletions),
        (FileChangeKind::Unknown, Some(2), None)
    );
}

#[test]
fn multi_edit_and_notebook_edit_follow_the_reviewed_whitelist() {
    let mut tool = entry();
    observe(
        &mut tool,
        "MultiEdit",
        false,
        json!({"type":"tool_use","input":{"file_path":"src/a.rs","edits":[
            {"old_string":"x","new_string":"y"},
            {"old_string":"p\nq","new_string":"p"}
        ]}}),
    );
    let record_ = record(&mut tool);
    assert_eq!(record_.input, vec![shown("路径", "src/a.rs")]);
    assert_eq!(
        (record_.files[0].additions, record_.files[0].deletions),
        (Some(1), Some(2))
    );
    assert_eq!(
        details(&mut tool)[0].text,
        "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-x\n+y\n@@ -1,2 +1,1 @@\n p\n-q\n"
    );
    let mut malformed = entry();
    observe(
        &mut malformed,
        "MultiEdit",
        false,
        json!({"type":"tool_use","input":{"file_path":"src/a.rs","edits":[{"old_string":"x"}]}}),
    );
    let bad = record(&mut malformed);
    assert!(bad.flags.unsupported_shape && bad.files.is_empty());
    let mut missing = entry();
    observe(
        &mut missing,
        "Edit",
        false,
        json!({"type":"tool_use","input":{"old_string":"x","new_string":"y"}}),
    );
    assert!(record(&mut missing).flags.unsupported_shape);
    let mut notebook = entry();
    observe(
        &mut notebook,
        "NotebookEdit",
        false,
        json!({"type":"tool_use","input":{"notebook_path":"nb/analysis.ipynb","cell_id":"c1","edit_mode":"replace","new_source":"df = load()"}}),
    );
    let edited = record(&mut notebook);
    assert_eq!(edited.summary, "nb/analysis.ipynb");
    assert_eq!(
        edited.input,
        vec![
            shown("路径", "nb/analysis.ipynb"),
            shown("单元", "c1"),
            shown("编辑方式", "replace"),
            hidden("new_source"),
        ]
    );
    assert_eq!(edited.files[0].change, FileChangeKind::Modified);
    assert!(edited.files[0].detail_id.is_none() && edited.files[0].additions.is_none());
    assert!(!stored(&mut notebook).contains("df = load()"));
}

#[test]
fn todo_lists_become_display_plans_and_sub_agents_show_only_their_description() {
    let mut tool = entry();
    observe(
        &mut tool,
        "TodoWrite",
        false,
        json!({"type":"tool_use","input":{"todos":[
            {"content":"复现失败用例","status":"completed","activeForm":"复现中"},
            {"content":"核对召回率计算","status":"in_progress"},
            {"content":"整理复核报告","status":"pending"},
            {"content":"API_KEY=hidden-plan","status":"pending"},
            {"content":"未知状态","status":"blocked"},
            {"status":"pending"}
        ]}}),
    );
    let planned = record(&mut tool);
    assert_eq!(planned.kind, ActivityKind::Plan);
    assert!(planned.input.is_empty() && planned.summary.is_empty());
    assert!(planned.flags.unsupported_shape);
    let steps = planned
        .plan
        .unwrap()
        .into_iter()
        .map(|step| (step.text, step.status))
        .collect::<Vec<_>>();
    assert_eq!(
        steps,
        vec![
            ("复现失败用例".into(), Step::Completed),
            ("核对召回率计算".into(), Step::InProgress),
            ("整理复核报告".into(), Step::Pending),
            (HIDDEN.into(), Step::Pending),
            ("未知状态".into(), Step::Pending),
        ]
    );
    let mut bad = entry();
    observe(
        &mut bad,
        "TodoWrite",
        false,
        json!({"type":"tool_use","input":{"todos":"x"}}),
    );
    assert!(record(&mut bad).flags.unsupported_shape);
    for name in ["Task", "Agent"] {
        let mut agent = entry();
        observe(
            &mut agent,
            name,
            false,
            json!({"type":"tool_use","input":{"description":"复核检索","subagent_type":"general","prompt":"long private plan"}}),
        );
        let started = record(&mut agent);
        assert_eq!(started.kind, ActivityKind::SubAgent);
        assert_eq!(started.summary, "复核检索");
        assert_eq!(
            started.input,
            vec![
                shown("说明", "复核检索"),
                shown("子代理类型", "general"),
                hidden("prompt")
            ]
        );
        assert!(!stored(&mut agent).contains("long private plan"));
    }
}

#[test]
fn third_party_tools_show_service_tool_and_keys_but_never_values() {
    let mut claude = entry();
    observe(
        &mut claude,
        "mcp__github__search_issues",
        false,
        json!({"type":"tool_use","input":{"query":"secret query","repo":"x","api_key":"k"}}),
    );
    let started = record(&mut claude);
    assert_eq!(started.kind, ActivityKind::Mcp);
    assert_eq!(started.tool_name, "mcp__github__search_issues");
    assert_eq!(started.summary, "github · search_issues");
    assert_eq!(
        started.input,
        vec![hidden("[字段已隐藏]"), hidden("query"), hidden("repo")]
    );
    assert_eq!(started.flags.hidden_fields, 3);
    assert!(!stored(&mut claude).contains("secret query"));
    let mut codex = entry();
    observe(
        &mut codex,
        "mcpToolCall",
        true,
        json!({"type":"mcpToolCall","server":"github","tool":"search_issues","status":"completed","arguments":{"query":"secret query"},"result":{"content":[{"type":"text","text":"found 3"},{"type":"image","data":"…"}]}}),
    );
    let done = record(&mut codex);
    assert_eq!(done.summary, "github · search_issues");
    assert_eq!(done.tool_name, "mcp__github__search_issues");
    assert_eq!(done.input, vec![hidden("query")]);
    assert_eq!(head(&mut codex), "found 3\n[图片]");
    // A Lab-looking tool on another server, or with no server, is not the Lab.
    for payload in [
        json!({"type":"mcpToolCall","server":"other","tool":"lab_question","arguments":{"question":"leak?"}}),
        json!({"type":"mcpToolCall","tool":"lab_question","arguments":{"question":"leak?"}}),
    ] {
        let mut lookalike = entry();
        observe(&mut lookalike, "mcpToolCall", false, payload);
        let item = record(&mut lookalike);
        assert_eq!(item.kind, ActivityKind::Mcp);
        assert_eq!(item.input, vec![hidden("question")]);
        assert!(!stored(&mut lookalike).contains("leak?"));
    }
    let mut no_server = entry();
    observe(
        &mut no_server,
        "mcpToolCall",
        false,
        json!({"type":"mcpToolCall","tool":"x","arguments":[1]}),
    );
    assert!(record(&mut no_server).flags.unsupported_shape);
}

#[test]
fn lab_dispatch_and_dynamic_tools_use_the_reviewed_projection() {
    let mut tool = entry();
    observe(
        &mut tool,
        "mcp__prismlab__lab_dispatch",
        false,
        json!({"type":"tool_use","input":{"instance_id":"claude-one","requirements":{"goal":"复核检索实验","work_scope":"tests/","deliverables":["报告"],"acceptance_criteria":["可复现"],"extra":"no"}}}),
    );
    let dispatch = record(&mut tool);
    assert_eq!(dispatch.kind, ActivityKind::LabTool);
    assert_eq!(dispatch.summary, "复核检索实验");
    assert_eq!(
        dispatch.input,
        vec![
            shown("执行者", "claude-one"),
            shown("目标", "复核检索实验"),
            shown("范围", "tests/"),
            shown("交付", "[报告]"),
            shown("验收", "[可复现]"),
        ]
    );
    let mut dynamic = entry();
    observe(
        &mut dynamic,
        "dynamicToolCall",
        true,
        json!({"type":"dynamicToolCall","tool":"Bash","arguments":{"command":"ls"},"success":false,"contentItems":[{"type":"inputText","text":"denied"}]}),
    );
    let ran = record(&mut dynamic);
    assert_eq!(
        (ran.kind, ran.tool_name.as_str()),
        (ActivityKind::Command, "Bash")
    );
    assert_eq!(ran.status, ActivityStatus::Failed);
    assert_eq!(ran.input, vec![shown("命令", "ls")]);
    assert_eq!(head(&mut dynamic), "denied");
    let mut anonymous = entry();
    observe(
        &mut anonymous,
        "dynamicToolCall",
        false,
        json!({"type":"dynamicToolCall"}),
    );
    assert_eq!(record(&mut anonymous).kind, ActivityKind::Other);
    let mut unlisted = entry();
    observe(
        &mut unlisted,
        "dynamicToolCall",
        false,
        json!({"type":"dynamicToolCall","tool":"futureTool","arguments":{"x":"value"}}),
    );
    let future = record(&mut unlisted);
    assert!(future.flags.unsupported_shape);
    assert_eq!(future.input, vec![hidden("x")]);
}

#[test]
fn searches_reads_and_names_map_to_display_kinds() {
    for (name, kind) in [
        ("Read", ActivityKind::Read),
        ("read_file", ActivityKind::Read),
        ("Glob", ActivityKind::Search),
        ("Grep", ActivityKind::Search),
        ("WebSearch", ActivityKind::Web),
        ("exec_command", ActivityKind::Command),
        ("lab_review", ActivityKind::LabTool),
        ("mcp__prismlab__lab_unknown", ActivityKind::Mcp),
        ("mcp__prismlab__lab_question", ActivityKind::LabTool),
        ("Unknown", ActivityKind::Other),
    ] {
        assert_eq!(tool_kind(name), kind, "{name}");
    }
    let mut search = entry();
    observe(
        &mut search,
        "webSearch",
        true,
        json!({"type":"webSearch","query":"sqlite json_each"}),
    );
    let found = record(&mut search);
    assert_eq!(
        (found.kind, found.summary.as_str()),
        (ActivityKind::Web, "sqlite json_each")
    );
    assert_eq!(found.input, vec![shown("查询", "sqlite json_each")]);
    let mut empty = entry();
    observe(&mut empty, "webSearch", false, json!({"type":"webSearch"}));
    assert!(record(&mut empty).flags.unsupported_shape);
    let mut grep = entry();
    let keys = argument_fields("Grep").unwrap();
    let input = keys
        .iter()
        .map(|key| ((*key).to_owned(), json!("v")))
        .collect::<Map<_, _>>();
    observe(
        &mut grep,
        "Grep",
        false,
        json!({"type":"tool_use","input":Value::Object(input)}),
    );
    let grep = record(&mut grep);
    assert_eq!(grep.summary, "v");
    assert_eq!(
        grep.input.iter().filter(|field| !field.hidden).count(),
        VISIBLE_FIELDS
    );
    assert_eq!(grep.flags.hidden_fields, 1);
    assert_eq!(grep.input[1], shown("范围", "v"));
    let mut read = entry();
    observe(
        &mut read,
        "read_file",
        false,
        json!({"type":"tool_use","input":{"path":"README.md"}}),
    );
    assert_eq!(record(&mut read).summary, "README.md");
    let mut odd = entry();
    observe(
        &mut odd,
        "Read",
        false,
        json!({"type":"tool_use","input":"README.md"}),
    );
    assert!(record(&mut odd).flags.unsupported_shape);
}

#[test]
fn private_native_reads_hide_content_but_task_ids_remain_readable() {
    let mut tool = entry();
    observe(
        &mut tool,
        "Read",
        false,
        json!({"type":"tool_use","input":{"file_path":"D:/private/auth.json"}}),
    );
    observe(
        &mut tool,
        "Read",
        true,
        json!({"type":"tool_result","content":"an otherwise unidentified value"}),
    );
    let done = record(&mut tool);
    assert!(done.flags.private_file);
    assert_eq!(done.summary, "D:/private/auth.json");
    assert!(!stored(&mut tool).contains("unidentified value"));
    assert_eq!(safe_text("task-1 run-2", 256), "task-1 run-2");
    let synthetic = format!("value {}{}", "sk-", "synthetic-not-a-real-key");
    assert!(!safe_text(&synthetic, 256).contains("synthetic-not-a-real-key"));
    assert_eq!(safe_path("D:/secrets/token.txt"), None);
    assert!(private_path("C:\\Users\\me\\.ssh\\id_ed25519"));
    let mut odd = entry();
    observe(
        &mut odd,
        "Bash",
        true,
        json!({"type":"tool_result","content":42}),
    );
    assert!(record(&mut odd).flags.unsupported_shape);
}

#[test]
fn all_lab_argument_projections_follow_the_published_tool_schemas() {
    use crate::{MessageAuthor, tool_descriptions};
    use std::collections::{BTreeMap, BTreeSet};
    // A tool published to both roles (`lab_task_status`) may take fewer
    // arguments for one of them; the projection covers all of them.
    let mut published = BTreeMap::<String, BTreeSet<String>>::new();
    for role in [MessageAuthor::Coordinator, MessageAuthor::Executor] {
        for tool in tool_descriptions(role) {
            published
                .entry(tool["name"].as_str().unwrap().to_owned())
                .or_default()
                .extend(
                    tool["inputSchema"]["properties"]
                        .as_object()
                        .unwrap()
                        .keys()
                        .cloned(),
                );
        }
    }
    for (name, published) in published {
        let projected: BTreeSet<_> = argument_fields(&name)
            .unwrap_or_else(|| panic!("missing activity projection for {name}"))
            .iter()
            .map(|key| (*key).to_owned())
            .collect();
        assert_eq!(projected, published, "projection drifted for {name}");
        assert_ne!(label(&name, "anything-unlisted"), "");
        for key in projected {
            assert!(!label(&name, &key).is_empty());
        }
    }
}

#[test]
fn publication_and_governance_tools_have_readable_bounded_lab_projections() {
    for (name, arguments, summary, label) in [
        (
            "lab_publish_material",
            json!({"material_id":"report", "version":"2", "unlisted":"do-not-display"}),
            "report",
            "资料",
        ),
        (
            "lab_import_material",
            json!({"publication_id":"published-1", "material_id":"local", "unlisted":"do-not-display"}),
            "published-1",
            "发布版本",
        ),
        (
            "lab_dispatch_rule_task",
            json!({"rule_ref":{"rule_id":"review","version":"1"},"requirements":{"goal":"Check results"},"unlisted":"do-not-display"}),
            "Check results",
            "分工规则",
        ),
        (
            "lab_record_side_effect_check",
            json!({"task_id":"task-1","conclusion":"needs_reconciliation","unlisted":"do-not-display"}),
            "task-1",
            "核对结论",
        ),
    ] {
        let mut activity = entry();
        observe(
            &mut activity,
            "mcpToolCall",
            false,
            json!({
                "type":"mcpToolCall", "server":"prismlab", "tool":name, "arguments":arguments,
            }),
        );
        let result = record(&mut activity);
        assert_eq!(result.kind, ActivityKind::LabTool, "{name}");
        assert_eq!(result.summary, summary, "{name}");
        assert!(
            result
                .input
                .iter()
                .any(|field| field.label == label && !field.hidden)
        );
        assert!(!result.flags.unsupported_shape);
        assert_eq!(result.flags.hidden_fields, 1);
        assert!(!stored(&mut activity).contains("do-not-display"));
    }
}

#[test]
fn bounded_arguments_and_result_blocks_mark_omissions() {
    let mut tool = entry();
    observe(
        &mut tool,
        "mcpToolCall",
        false,
        json!({
            "type":"mcpToolCall", "server":"prismlab", "tool":"lab_submit", "arguments":{
                "adopted_revision":1, "summary":"ready", "artifacts":vec!["result"; 65],
                "checks":[], "remaining_work":[]
            }
        }),
    );
    let artifacts = record(&mut tool)
        .input
        .into_iter()
        .find(|field| field.label == "产物")
        .unwrap();
    assert!(artifacts.value.unwrap().contains("[其余 1 项未展开]"));
    let fields = (0..65)
        .map(|n| (format!("field-{n:02}"), json!(n)))
        .collect();
    assert!(safe_value(&Value::Object(fields), 0).contains("[其余 1 个字段未展开]"));
    assert_eq!(
        safe_value(&json!([[[[[[[[1]]]]]]]]), 0)
            .matches("[嵌套内容未展开]")
            .count(),
        1
    );
    assert!(safe_value(&json!({"Environment":{"A":"b"}}), 0).contains(HIDDEN));
    observe(
        &mut tool,
        "mcpToolCall",
        true,
        json!({
            "type":"mcpToolCall", "server":"prismlab", "tool":"lab_submit",
            "result":{"content":vec![json!({"type":"text","text":"result"}); 129]}
        }),
    );
    assert!(head(&mut tool).contains("[其余 1 项返回内容未展开]"));
    let long = "x".repeat(SUMMARY_CHARS + 10);
    let summary = summarize(Some(&long));
    assert_eq!(summary.chars().count(), SUMMARY_CHARS);
    assert!(summary.ends_with('…'));
    assert_eq!(summarize(Some("first\nsecond")), "first…");
    assert_eq!(summarize(Some("first\n  \n")), "first");
    assert_eq!(summarize(None), "");
    assert!(clip(&"你".repeat(10), 7).starts_with("你你\n[内容已截断]"));
}

#[test]
fn output_keeps_a_bounded_head_and_tail_with_true_totals() {
    let mut tool = entry();
    let line = format!("{}\n", "a".repeat(1023));
    for _ in 0..200 {
        tool.output("commandExecution", &line, true);
    }
    tool.output("commandExecution", "last line\n", true);
    let output = record(&mut tool).output.unwrap();
    assert_eq!(output.total_bytes, 200 * 1024 + 10);
    assert_eq!(output.head.len(), HEAD_MAX);
    assert!(output.tail.len() <= TAIL_MAX && output.tail.ends_with("last line\n"));
    assert_eq!(
        output.head.len() as u64 + output.omitted_bytes + output.tail.len() as u64,
        output.total_bytes
    );
    assert!(output.truncated());
    assert!(output.tail.starts_with('a'));
    let preview = output.preview(8 * 1024);
    assert!(preview.len() <= 8 * 1024 && preview.ends_with("last line\n"));
    assert!(preview.starts_with('a'));
    let mut wide = entry();
    let text = "你".repeat(TAIL_MAX / 3 + HEAD_MAX);
    wide.output("commandExecution", &text, false);
    let output = record(&mut wide).output.unwrap();
    assert_eq!(output.total_bytes, text.len() as u64);
    assert!(output.head.is_empty() && output.tail.len() <= TAIL_MAX);
    assert!(output.tail.chars().all(|ch| ch == '你'));
    let small = ActivityOutput {
        head: "line1\nline2\n".into(),
        ..ActivityOutput::default()
    };
    assert_eq!(small.preview(8), "line2\n");
    assert_eq!(small.preview(64), "line1\nline2\n");
    assert!(!small.truncated());
}

#[test]
fn unverifiable_lines_are_withheld_and_restored_items_do_not_reveal_a_lost_line() {
    let mut tool = entry();
    tool.output("commandExecution", &"x".repeat(HELD_MAX + 1), true);
    tool.output("commandExecution", "rest\nnext\n", true);
    assert_eq!(head(&mut tool), format!("{UNVERIFIED_LINE}\nnext\n"));
    tool.output("commandExecution", &"y".repeat(HELD_MAX + 1), true);
    observe(
        &mut tool,
        "commandExecution",
        true,
        json!({"type":"commandExecution","command":"x","status":"completed"}),
    );
    assert_eq!(
        head(&mut tool),
        format!("{UNVERIFIED_LINE}\nnext\n{UNVERIFIED_LINE}")
    );
    assert!(!stored(&mut tool).contains("xxxx") && !stored(&mut tool).contains("yyyy"));
    let mut partial = entry();
    observe(
        &mut partial,
        "commandExecution",
        false,
        json!({"type":"commandExecution","command":"x"}),
    );
    partial.output("commandExecution", "done\nPARTIAL", true);
    let saved = record(&mut partial);
    assert_eq!(saved.output.as_ref().unwrap().held_bytes, 7);
    // A restart loses the unfinished line; its remainder is not shown alone.
    let mut restored = ActivityEntry::restore(saved);
    restored.output("commandExecution", "=REMAINDER\nafter\n", true);
    assert_eq!(
        head(&mut restored),
        format!("done\n{UNVERIFIED_LINE}\nafter\n")
    );
    assert!(!stored(&mut restored).contains("REMAINDER"));
    let mut pending = entry();
    pending.output("commandExecution", "unfinished", true);
    observe(
        &mut pending,
        "commandExecution",
        true,
        json!({"type":"commandExecution","command":"x","status":"completed"}),
    );
    assert_eq!(head(&mut pending), "unfinished");
}

#[test]
fn a_private_key_block_stays_hidden_across_deltas_and_restarts() {
    let mut tool = entry();
    tool.output(
        "commandExecution",
        "-----BEGIN RSA PRIVATE KEY-----\n",
        true,
    );
    let saved = record(&mut tool);
    assert!(saved.output.as_ref().unwrap().secret_block);
    let mut restored = ActivityEntry::restore(saved);
    restored.output("commandExecution", "MIIEpAIBAAKCAQEA\n", true);
    restored.output(
        "commandExecution",
        "-----END RSA PRIVATE KEY-----\nvisible\n",
        true,
    );
    assert_eq!(
        head(&mut restored),
        format!("{HIDDEN}\n{HIDDEN}\n{HIDDEN}\nvisible\n")
    );
    let mut redactor = Redactor::default();
    assert_eq!(
        redactor.line("-----BEGIN KEY----- inline -----END KEY-----"),
        HIDDEN
    );
    assert!(!redactor.secret_block);
    assert_eq!(redactor.line("tab\tand\u{7}bell"), "tab\tandbell");
}

#[test]
fn line_diffs_are_exact_and_fall_back_when_the_change_is_too_large() {
    let same = diff::line_diff("a\nb\n", "a\nb\n");
    assert_eq!(
        (same.hunks.as_str(), same.additions, same.deletions),
        ("", 0, 0)
    );
    let old = (0..40).map(|n| format!("line {n}")).collect::<Vec<_>>();
    let mut new = old.clone();
    new[5] = "changed 5".into();
    new[30] = "changed 30".into();
    let two = diff::line_diff(&old.join("\n"), &new.join("\n"));
    assert_eq!(two.hunks.matches("@@ ").count(), 2);
    assert!(two.hunks.starts_with("@@ -3,7 +3,7 @@\n line 2\n"));
    assert_eq!((two.additions, two.deletions), (2, 2));
    let removed = (0..1100)
        .map(|n| format!("old {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let added = (0..1000)
        .map(|n| format!("new {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let large = diff::line_diff(&removed, &added);
    assert_eq!((large.additions, large.deletions), (1000, 1100));
    assert!(large.hunks.starts_with("@@ -1,1100 +1,1000 @@\n-old 0\n"));
    assert_eq!(
        diff::count_unified("--- a\n+++ b\n@@\n+x\n-y\n-z\n ctx\n"),
        (1, 2)
    );
}

fn acp(kind: &str, extra: Value) -> Value {
    let mut payload = json!({"type":"acp_tool_call","kind":kind});
    for (key, value) in extra.as_object().unwrap() {
        payload[key] = value.clone();
    }
    payload
}

#[test]
fn acp_commands_show_reviewed_raw_input_and_hide_environment() {
    let mut tool = entry();
    observe(
        &mut tool,
        "execute",
        false,
        acp(
            "execute",
            json!({"title":"Run tests","status":"pending","rawInput":{"command":"cargo test",
                "cwd":"D:/work","description":"run","env":{"API_TOKEN":"never-show-this"}}}),
        ),
    );
    let started = record(&mut tool);
    assert_eq!(started.kind, ActivityKind::Command);
    assert_eq!(started.tool_name, "execute");
    assert_eq!(started.status, ActivityStatus::Started);
    assert_eq!(started.summary, "cargo test");
    assert_eq!(
        started.input,
        vec![
            shown("命令", "cargo test"),
            shown("工作目录", "D:/work"),
            shown("说明", "run"),
            hidden("env")
        ]
    );
    assert_eq!(started.cwd.as_deref(), Some("D:/work"));
    assert_eq!(started.flags.hidden_fields, 1);
    assert!(!started.flags.unsupported_shape);
    assert!(tool.output("execute", "line one\nAPI_KEY=never-show-this\n", false));
    assert_eq!(head(&mut tool), format!("line one\n{HIDDEN}\n"));
    observe(
        &mut tool,
        "execute",
        true,
        acp(
            "execute",
            json!({"status":"failed","rawInput":{"command":"cargo test"},"rawOutput":{"stderr":"never-show-this"},
                "content":[{"type":"content","content":{"type":"text","text":"final\nTOKEN=never-show-this"}},
                    {"type":"terminal","terminalId":"t1"}]}),
        ),
    );
    let done = record(&mut tool);
    assert_eq!(done.status, ActivityStatus::Failed);
    assert_eq!(
        head(&mut tool),
        format!("final\n{HIDDEN}\n[此类返回内容尚未支持展示]")
    );
    assert!(!stored(&mut tool).contains("never-show-this"));

    let mut titled = entry();
    observe(
        &mut titled,
        "execute",
        false,
        acp("execute", json!({"title":"Run tests"})),
    );
    assert_eq!(record(&mut titled).summary, "Run tests");
    let mut secret_title = entry();
    observe(
        &mut secret_title,
        "execute",
        false,
        acp("execute", json!({"title":"export TOKEN=never-show-this"})),
    );
    assert_eq!(record(&mut secret_title).summary, "");
    assert!(!stored(&mut secret_title).contains("never-show-this"));
    let mut odd = entry();
    observe(
        &mut odd,
        "execute",
        false,
        acp("execute", json!({"rawInput":"cargo test"})),
    );
    let odd = record(&mut odd);
    assert!(odd.flags.unsupported_shape && odd.input.is_empty());
}

#[test]
fn acp_edits_reuse_bounded_line_diffs_and_hide_private_files() {
    let mut tool = entry();
    observe(
        &mut tool,
        "edit",
        false,
        acp("edit", json!({"title":"Edit files","status":"pending"})),
    );
    assert_eq!(record(&mut tool).summary, "Edit files");
    observe(
        &mut tool,
        "edit",
        true,
        acp(
            "edit",
            json!({"status":"completed","content":[
                {"type":"diff","path":"src/lib.rs","oldText":"a\nb\nc\n","newText":"a\nB\nc\nd\n"},
                {"type":"diff","path":"D:/work/.env","oldText":"A=1","newText":"SECRET_KEY=never-show-this"},
                {"type":"diff","path":"notes/new.md","oldText":null,"newText":"one\ntwo\n"},
                {"type":"diff","newText":"no path"}
            ]}),
        ),
    );
    let done = record(&mut tool);
    assert_eq!(done.kind, ActivityKind::FileChange);
    assert_eq!(done.status, ActivityStatus::Completed);
    assert_eq!(done.summary, "4 个文件");
    assert!(done.flags.private_file && done.flags.unsupported_shape);
    let files = done
        .files
        .iter()
        .map(|file| {
            (
                file.path.clone().unwrap(),
                file.hidden,
                file.change,
                file.additions,
                file.deletions,
                file.detail_id.clone(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        files,
        vec![
            (
                "src/lib.rs".into(),
                false,
                FileChangeKind::Modified,
                Some(2),
                Some(1),
                Some("d1".into())
            ),
            (
                "D:/work/.env".into(),
                true,
                FileChangeKind::Modified,
                None,
                None,
                None
            ),
            (
                "notes/new.md".into(),
                false,
                FileChangeKind::Added,
                Some(2),
                Some(0),
                Some("d2".into())
            ),
        ]
    );
    let bodies = details(&mut tool);
    assert_eq!(
        bodies[0].text,
        "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,4 @@\n a\n-b\n+B\n c\n+d\n"
    );
    assert_eq!(
        bodies[1].text,
        "--- a/notes/new.md\n+++ b/notes/new.md\n@@ -0,0 +1,2 @@\n+one\n+two\n"
    );
    assert!(!stored(&mut tool).contains("never-show-this"));

    let mut moved = entry();
    observe(
        &mut moved,
        "move",
        true,
        acp(
            "move",
            json!({"status":"failed","content":[{"type":"diff","path":"b.rs","oldText":"x","newText":"x"}]}),
        ),
    );
    let moved = record(&mut moved);
    assert_eq!(moved.status, ActivityStatus::Failed);
    assert_eq!(moved.summary, "b.rs");
    assert_eq!(moved.files[0].change, FileChangeKind::Renamed);
    let mut deleted = entry();
    observe(
        &mut deleted,
        "delete",
        false,
        acp(
            "delete",
            json!({"locations":[{"path":"old.txt"},{"path":"D:/work/.env.local"}]}),
        ),
    );
    let deleted = record(&mut deleted);
    assert_eq!(deleted.summary, "2 个文件");
    assert!(deleted.flags.private_file);
    assert_eq!(
        deleted
            .files
            .iter()
            .map(|file| (file.change, file.hidden, file.detail_id.clone()))
            .collect::<Vec<_>>(),
        vec![
            (FileChangeKind::Deleted, false, None),
            (FileChangeKind::Deleted, true, None)
        ]
    );
}

#[test]
fn acp_reads_searches_fetches_and_unknown_tools_use_reviewed_fields() {
    let mut read = entry();
    observe(
        &mut read,
        "read",
        false,
        acp(
            "read",
            json!({"title":"Read README","rawInput":{"file_path":"README.md","limit":10,"extra":"x"}}),
        ),
    );
    let started = record(&mut read);
    assert_eq!(
        (started.kind, started.summary.as_str()),
        (ActivityKind::Read, "README.md")
    );
    assert_eq!(
        started.input,
        vec![
            shown("路径", "README.md"),
            shown("行数", "10"),
            hidden("extra")
        ]
    );
    let mut absolute = entry();
    observe(
        &mut absolute,
        "read",
        false,
        acp(
            "read",
            json!({"title":"Read notes","rawInput":{"absolute_path":"D:/work/notes.md"}}),
        ),
    );
    let absolute = record(&mut absolute);
    assert_eq!(absolute.summary, "Read notes");
    assert_eq!(absolute.input, vec![shown("路径", "D:/work/notes.md")]);
    // A private read keeps its path but never its output.
    let mut private = entry();
    observe(
        &mut private,
        "read",
        false,
        acp("read", json!({"rawInput":{"path":"D:/work/.env"}})),
    );
    assert!(private.output("read", "PLAIN_LOOKING never-show-this\n", false));
    assert_eq!(head(&mut private), HIDDEN);
    observe(
        &mut private,
        "read",
        true,
        acp(
            "read",
            json!({"status":"completed","rawInput":{"path":"D:/work/.env"},
                "content":[{"type":"content","content":{"type":"text","text":"also never-show-this"}}]}),
        ),
    );
    assert!(record(&mut private).flags.private_file);
    assert_eq!(head(&mut private), HIDDEN);
    assert!(!stored(&mut private).contains("never-show-this"));

    let mut search = entry();
    observe(
        &mut search,
        "search",
        false,
        acp(
            "search",
            json!({"rawInput":{"pattern":"fn main","path":"src"}}),
        ),
    );
    let search = record(&mut search);
    assert_eq!(
        (search.kind, search.summary.as_str()),
        (ActivityKind::Search, "fn main")
    );
    assert_eq!(
        search.input,
        vec![shown("模式", "fn main"), shown("范围", "src")]
    );
    let mut fetch = entry();
    observe(
        &mut fetch,
        "fetch",
        false,
        acp(
            "fetch",
            json!({"rawInput":{"url":"https://example.com/doc?key=never-show-this"}}),
        ),
    );
    let fetched = record(&mut fetch);
    assert_eq!(fetched.kind, ActivityKind::Web);
    assert_eq!(fetched.input, vec![hidden("网址")]);
    assert!(!stored(&mut fetch).contains("never-show-this"));
    for kind in ["other", "think", "future_kind"] {
        let mut unknown = entry();
        observe(
            &mut unknown,
            kind,
            false,
            acp(
                kind,
                json!({"title":"Query service","rawInput":{"query":"never-show-this","api_key":"k"}}),
            ),
        );
        let item = record(&mut unknown);
        assert_eq!(item.kind, ActivityKind::Other, "{kind}");
        assert_eq!(item.summary, "Query service");
        assert_eq!(item.input, vec![hidden("[字段已隐藏]"), hidden("query")]);
        assert!(!stored(&mut unknown).contains("never-show-this"));
    }
    let mut thought = entry();
    observe(
        &mut thought,
        "think",
        true,
        acp(
            "think",
            json!({"title":"Plan next step","status":"completed",
                "content":[{"type":"content","content":{"type":"image","data":"AAAA"}}]}),
        ),
    );
    assert_eq!(record(&mut thought).summary, "Plan next step");
    assert_eq!(head(&mut thought), "[此类返回内容尚未支持展示]");
}

#[test]
fn acp_plans_become_display_plans_and_each_snapshot_replaces_the_last() {
    let mut plan = entry();
    observe(
        &mut plan,
        "plan",
        false,
        json!({"type":"acp_plan","entries":[
            {"content":"Step one","priority":"high","status":"completed"},
            {"content":"API_KEY=hidden-plan","priority":"low","status":"pending"}
        ]}),
    );
    let first = record(&mut plan);
    assert_eq!(
        (first.kind, first.tool_name.as_str()),
        (ActivityKind::Plan, "plan")
    );
    let steps = |record: &ActivityRecord| {
        record
            .plan
            .clone()
            .unwrap()
            .into_iter()
            .map(|step| (step.text, step.status))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        steps(&first),
        vec![
            ("Step one".into(), Step::Completed),
            (HIDDEN.into(), Step::Pending)
        ]
    );
    observe(
        &mut plan,
        "plan",
        false,
        json!({"type":"acp_plan","entries":[
            {"content":"Step one","priority":"high","status":"completed"},
            {"content":"Step two","priority":"low","status":"in_progress"}
        ]}),
    );
    assert_eq!(
        steps(&record(&mut plan)),
        vec![
            ("Step one".into(), Step::Completed),
            ("Step two".into(), Step::InProgress)
        ]
    );
    assert!(!stored(&mut plan).contains("hidden-plan"));
}

#[test]
fn reasoning_uses_the_output_redactor_and_snapshots_replace_without_ending() {
    let mut item = entry();
    assert!(item.reasoning("First line\nAPI_", true, false, Some(10)));
    assert_eq!(details(&mut item)[0].text, "First line\n");
    assert!(!stored(&mut item).contains("API_"));
    assert!(item.reasoning("KEY=never-persist\n", true, false, Some(11)));
    let detail = details(&mut item).remove(0);
    assert_eq!(detail.kind, ActivityDetailKind::Reasoning);
    assert_eq!(detail.text, format!("First line\n{HIDDEN}\n"));
    assert!(!stored(&mut item).contains("never-persist"));
    assert!(item.reasoning("replacement\nPRIVATE", false, false, Some(12)));
    assert_eq!(details(&mut item)[0].text, "replacement\n");
    assert!(item.reasoning("=hidden-value\nlast", true, false, Some(13)));
    assert!(item.finish_stream(Some(20)));
    let (record, details) = item.snapshot();
    assert_eq!(record.status, ActivityStatus::Completed);
    assert_eq!(record.started_at_ms, Some(10));
    assert_eq!(record.ended_at_ms, Some(20));
    assert_eq!(
        details.unwrap()[0].text,
        format!("replacement\n{HIDDEN}\nlast")
    );
    assert!(!item.reasoning("late", true, false, Some(21)));
    assert!(!item.finish_stream(Some(22)));
}

#[test]
fn reasoning_is_utf8_bounded_and_restores_redaction_state_not_unfinished_text() {
    let mut item = entry();
    let large = "分析数据而不改变原有结果。\n".repeat(5000);
    item.reasoning(&large, true, false, Some(1));
    item.finish_stream(Some(2));
    let (large_record, large_details) = item.snapshot();
    let detail = &large_details.unwrap()[0];
    assert!(detail.truncated && detail.text.len() <= REASONING_MAX);
    let output = large_record.output.unwrap();
    assert_eq!(output.total_bytes, large.len() as u64);
    assert_eq!(
        output.head.len() + output.tail.len() + REASONING_OMISSION.len(),
        detail.text.len()
    );
    assert!(detail.text.contains(REASONING_OMISSION));
    assert_eq!(
        output.head.len() as u64 + output.omitted_bytes + output.tail.len() as u64,
        output.total_bytes
    );

    let mut item = entry();
    item.reasoning(
        "-----BEGIN PRIVATE KEY-----\nprivate-key-body\nunfinished",
        true,
        false,
        Some(1),
    );
    let mut restored = ActivityEntry::restore(record(&mut item));
    restored.reasoning(
        "-lost-suffix\nmore-private\n-----END PRIVATE KEY-----\npublic\n",
        true,
        false,
        Some(2),
    );
    let detail = details(&mut restored).remove(0);
    for secret in [
        "private-key-body",
        "unfinished",
        "lost-suffix",
        "more-private",
    ] {
        assert!(!detail.text.contains(secret));
    }
    assert!(detail.text.contains(UNVERIFIED_LINE));
    assert!(detail.text.ends_with("public\n"));
}

#[test]
fn native_plan_updates_use_safe_text_and_keep_steps_when_the_stream_ends() {
    let mut item = entry();
    let steps = vec![
        ChannelPlanStep {
            text: "TOKEN=private-plan".into(),
            status: ChannelPlanStepStatus::Pending
        };
        PLAN_MAX + 1
    ];
    assert!(item.update_plan(&steps, Some(10)));
    let projected = record(&mut item);
    assert_eq!(projected.kind, ActivityKind::Plan);
    assert_eq!(projected.plan.as_ref().unwrap().len(), PLAN_MAX);
    assert!(projected.flags.unsupported_shape);
    assert_eq!(projected.plan.as_ref().unwrap()[0].text, HIDDEN);
    assert!(item.update_plan(
        &[ChannelPlanStep {
            text: "Check files".into(),
            status: ChannelPlanStepStatus::InProgress
        }],
        Some(11)
    ));
    item.finish_stream(Some(12));
    let projected = record(&mut item);
    assert_eq!(
        projected.plan.unwrap()[0].status,
        PlanStepStatus::InProgress
    );
    assert!(!projected.flags.unsupported_shape);
    assert!(!item.update_plan(&[], Some(13)));
}

#[test]
fn a_private_key_header_split_by_restart_cannot_reveal_the_next_line() {
    let header = concat!("-----BE", "GIN PRIVATE KEY-----");
    let footer = concat!("-----E", "ND PRIVATE KEY-----");
    for cut in 1..header.len() {
        let mut item = entry();
        item.reasoning(&header[..cut], true, false, Some(1));
        let snapshot = record(&mut item);
        assert!(snapshot.output.as_ref().unwrap().secret_block);
        // Only the redaction flag survives, never the unfinished header.
        assert!(snapshot.output.as_ref().unwrap().head.is_empty());
        assert!(snapshot.output.as_ref().unwrap().tail.is_empty());
        let mut restored = ActivityEntry::restore(snapshot);
        restored.reasoning(
            &format!(
                "{}\nMIIE-nonmatching-private-body\n{footer}\npublic\n",
                &header[cut..]
            ),
            true,
            false,
            Some(2),
        );
        let body = details(&mut restored).remove(0).text;
        assert!(
            !body.contains("MIIE-nonmatching-private-body"),
            "header cut {cut}"
        );
        assert!(body.contains(UNVERIFIED_LINE));
        assert!(body.ends_with("public\n"));
    }
}

#[test]
fn a_discarded_long_line_preserves_split_private_key_header_safety() {
    let header = concat!("-----BE", "GIN PRIVATE KEY-----");
    let footer = concat!("-----E", "ND PRIVATE KEY-----");
    for restore in [false, true] {
        let mut item = entry();
        item.reasoning(
            &format!("{}{}", "x".repeat(HELD_MAX), &header[..7]),
            true,
            false,
            Some(1),
        );
        if restore {
            item = ActivityEntry::restore(record(&mut item));
        }
        item.reasoning(
            &format!(
                "{}\nMIIE-oversized-line-private-body\n{footer}\npublic\n",
                &header[7..]
            ),
            true,
            false,
            Some(2),
        );
        let body = details(&mut item).remove(0).text;
        assert!(!body.contains("MIIE-oversized-line-private-body"));
        assert!(body.ends_with("public\n"));
    }
    // The header may begin only after the line was already discarded.
    let mut tool = entry();
    tool.output("Bash", &"x".repeat(HELD_MAX + 1), true);
    tool.output("Bash", &header[..7], true);
    tool.output(
        "Bash",
        &format!(
            "{}\nMIIE-discard-private-body\n{footer}\npublic\n",
            &header[7..]
        ),
        true,
    );
    assert!(!stored(&mut tool).contains("MIIE-discard-private-body"));
    assert!(head(&mut tool).ends_with("public\n"));
}

#[test]
fn an_unverifiable_long_reasoning_line_marks_truncation_but_a_hidden_secret_does_not() {
    let mut item = entry();
    item.reasoning(&"x".repeat(HELD_MAX + 1), true, false, Some(1));
    item.finish_stream(Some(2));
    let (projected, bodies) = item.snapshot();
    let detail = bodies.unwrap().remove(0);
    assert!(detail.truncated);
    assert_eq!(detail.text, UNVERIFIED_LINE);
    let output = projected.output.unwrap();
    assert_eq!(output.omitted_bytes, 0);
    assert_eq!(output.total_bytes, UNVERIFIED_LINE.len() as u64);
    assert!(!output.preview(8192).is_empty());

    let mut item = entry();
    item.reasoning("API_KEY=must-hide\n", true, false, Some(1));
    item.finish_stream(Some(2));
    assert!(!details(&mut item)[0].truncated);
}

#[test]
fn reasoning_length_truncation_survives_deltas_and_restart_but_a_snapshot_resets_it() {
    let mut item = entry();
    item.reasoning(&"x".repeat(HELD_MAX + 1), true, false, Some(1));
    assert!(details(&mut item)[0].truncated);
    item.reasoning("\nsafe continuation\n", true, false, Some(2));
    let record = record(&mut item);
    assert!(record.details[0].truncated);
    let mut restored = ActivityEntry::restore(record);
    restored.reasoning("after restart\n", true, false, Some(3));
    assert!(details(&mut restored)[0].truncated);
    restored.reasoning("replacement\n", false, false, Some(4));
    let details = details(&mut restored);
    assert!(!details[0].truncated);
    assert_eq!(details[0].text, "replacement\n");
}

#[test]
fn acp_lab_bridge_tools_use_the_lab_whitelist_and_the_shared_display_name() {
    // OpenCode titles the bridge tool `prismlab_<tool>` with ToolKind other.
    for (title, kind) in [
        ("prismlab_lab_task_status", "other"),
        ("mcp__prismlab__lab_task_status", "think"),
    ] {
        let mut status = entry();
        observe(
            &mut status,
            kind,
            true,
            acp(
                kind,
                json!({"title":title,"status":"completed","rawInput":{"task_id":"task-7","note":"never-show-this"},
                    "content":[{"type":"content","content":{"type":"text","text":"{\"state\":\"running\"}"}}]}),
            ),
        );
        let done = record(&mut status);
        assert_eq!(done.kind, ActivityKind::LabTool, "{title}");
        assert_eq!(done.tool_name, "mcp__prismlab__lab_task_status");
        assert_eq!(done.summary, "task-7");
        assert_eq!(done.input, vec![shown("任务", "task-7"), hidden("note")]);
        assert_eq!(done.flags.hidden_fields, 1);
        assert_eq!(done.status, ActivityStatus::Completed);
        assert_eq!(head(&mut status), "{\"state\":\"running\"}");
        assert!(!stored(&mut status).contains("never-show-this"));
    }
    let mut review = entry();
    observe(
        &mut review,
        "other",
        true,
        acp(
            "other",
            json!({"title":"prismlab_lab_review","status":"failed","rawInput":{
                "task_id":"task-7","expected_version":"12","revision":1,"submission_id":"s-1",
                "outcome":"accepted","rationale":"两项检查均通过","assessments":[]}}),
        ),
    );
    let failed = record(&mut review);
    assert_eq!(failed.tool_name, "mcp__prismlab__lab_review");
    assert_eq!(failed.status, ActivityStatus::Failed);
    assert_eq!(failed.summary, "accepted");
    assert!(failed.input.iter().all(|field| !field.hidden));
    assert!(failed.input.contains(&shown("理由", "两项检查均通过")));
    // A dispatch shows its goal like the Claude/Codex projection.
    let mut dispatch = entry();
    observe(
        &mut dispatch,
        "other",
        false,
        acp(
            "other",
            json!({"title":"prismlab_lab_dispatch","rawInput":{"instance_id":"worker",
                "requirements":{"goal":"复核检索实验","work_scope":"tests/"}}}),
        ),
    );
    let dispatched = record(&mut dispatch);
    assert_eq!(dispatched.summary, "复核检索实验");
    assert_eq!(
        dispatched.input,
        vec![
            shown("执行者", "worker"),
            shown("目标", "复核检索实验"),
            shown("范围", "tests/")
        ]
    );
    // Not a reviewed Lab tool, another server, or a ToolKind with its own
    // projection: argument names only, or that projection.
    for (title, kind) in [
        ("prismlab_lab_unknown", "other"),
        ("prismlab_task_status", "other"),
        ("github_lab_task_status", "other"),
        ("prismlab_lab_task_status", "execute"),
    ] {
        let mut other = entry();
        observe(
            &mut other,
            kind,
            false,
            acp(
                kind,
                json!({"title":title,"rawInput":{"task_id":"never-show-this"}}),
            ),
        );
        let item = record(&mut other);
        assert_ne!(item.kind, ActivityKind::LabTool, "{title} {kind}");
        assert_eq!(item.tool_name, kind);
        assert!(!stored(&mut other).contains("never-show-this"), "{title}");
    }
}

#[test]
fn an_acp_lab_tool_keeps_its_projection_when_a_later_snapshot_changes_the_title() {
    // OpenCode's lifecycle: pending (title = tool, empty input), running
    // (input), completed with the MCP result title, which is empty.
    let mut status = entry();
    observe(
        &mut status,
        "other",
        false,
        acp(
            "other",
            json!({"title":"prismlab_lab_task_status","status":"pending","rawInput":{}}),
        ),
    );
    assert_eq!(record(&mut status).kind, ActivityKind::LabTool);
    observe(
        &mut status,
        "other",
        false,
        acp(
            "other",
            json!({"title":"prismlab_lab_task_status","status":"in_progress",
                "rawInput":{"task_id":"task-7"}}),
        ),
    );
    observe(
        &mut status,
        "other",
        true,
        acp(
            "other",
            json!({"title":"","status":"completed","rawInput":{"task_id":"task-7"},
                "rawOutput":{"output":"never-show-this"}}),
        ),
    );
    let done = record(&mut status);
    assert_eq!(
        (done.kind, done.tool_name.as_str(), done.summary.as_str()),
        (
            ActivityKind::LabTool,
            "mcp__prismlab__lab_task_status",
            "task-7"
        )
    );
    assert_eq!(done.input, vec![shown("任务", "task-7")]);
    assert_eq!(done.status, ActivityStatus::Completed);
    assert!(!stored(&mut status).contains("never-show-this"));

    // An earlier match never carries over to a ToolKind with its own
    // projection, and an unrelated call never borrows another's match.
    let mut other = entry();
    observe(
        &mut other,
        "other",
        true,
        acp(
            "other",
            json!({"title":"","status":"completed","rawInput":{"task_id":"never-show-this"}}),
        ),
    );
    assert_eq!(record(&mut other).kind, ActivityKind::Other);
    assert!(!stored(&mut other).contains("never-show-this"));
    let mut switched = entry();
    observe(
        &mut switched,
        "other",
        false,
        acp(
            "other",
            json!({"title":"prismlab_lab_task_status","status":"pending"}),
        ),
    );
    observe(
        &mut switched,
        "execute",
        false,
        acp(
            "execute",
            json!({"title":"","status":"in_progress","rawInput":{"command":"ls"}}),
        ),
    );
    let switched = record(&mut switched);
    assert_eq!(
        (switched.kind, switched.tool_name.as_str()),
        (ActivityKind::Command, "execute")
    );
}

fn pi(args: Value, status: &str) -> Value {
    json!({"type":"pi_tool_call","args":args,"status":status})
}

#[test]
fn pi_tools_show_their_native_name_and_reviewed_arguments() {
    let mut shell = entry();
    observe(
        &mut shell,
        "bash",
        false,
        pi(json!({"command":"cargo test","timeout":60}), "in_progress"),
    );
    let started = record(&mut shell);
    assert_eq!(
        (
            started.kind,
            started.tool_name.as_str(),
            started.summary.as_str()
        ),
        (ActivityKind::Command, "bash", "cargo test")
    );
    assert_eq!(
        started.input,
        vec![shown("命令", "cargo test"), shown("超时", "60")]
    );
    assert!(!started.flags.unsupported_shape);
    observe(
        &mut shell,
        "bash",
        true,
        pi(json!({"command":"cargo test","timeout":60}), "failed"),
    );
    assert_eq!(record(&mut shell).status, ActivityStatus::Failed);

    let mut read = entry();
    observe(
        &mut read,
        "read",
        false,
        pi(
            json!({"path":"src/lib.rs","offset":10,"limit":20}),
            "in_progress",
        ),
    );
    let read = record(&mut read);
    assert_eq!(
        (read.kind, read.summary.as_str()),
        (ActivityKind::Read, "src/lib.rs")
    );
    assert_eq!(
        read.input,
        vec![
            shown("路径", "src/lib.rs"),
            shown("起始行", "10"),
            shown("行数", "20")
        ]
    );
    let mut listing = entry();
    observe(
        &mut listing,
        "ls",
        false,
        pi(json!({"path":"src","limit":50}), "in_progress"),
    );
    let listing = record(&mut listing);
    assert_eq!(
        (listing.kind, listing.summary.as_str()),
        (ActivityKind::Read, "src")
    );
    assert_eq!(
        listing.input,
        vec![shown("路径", "src"), shown("结果上限", "50")]
    );

    let mut grep = entry();
    observe(
        &mut grep,
        "grep",
        false,
        pi(
            json!({"pattern":"fn tick","path":"crates","glob":"*.rs","ignoreCase":true,
                "literal":false,"context":2,"limit":5,"extra":"x"}),
            "in_progress",
        ),
    );
    let grep = record(&mut grep);
    assert_eq!(
        (grep.kind, grep.summary.as_str()),
        (ActivityKind::Search, "fn tick")
    );
    assert_eq!(
        grep.input,
        vec![
            shown("模式", "fn tick"),
            shown("范围", "crates"),
            shown("文件匹配", "*.rs"),
            shown("忽略大小写", "true"),
            shown("按字面匹配", "false"),
            shown("上下文行数", "2"),
            shown("结果上限", "5"),
            hidden("extra")
        ]
    );
    let mut find = entry();
    observe(
        &mut find,
        "find",
        false,
        pi(json!({"pattern":"*.md"}), "in_progress"),
    );
    let find = record(&mut find);
    assert_eq!(
        (find.kind, find.summary.as_str()),
        (ActivityKind::Search, "*.md")
    );
}

#[test]
fn pi_file_tools_reuse_the_file_change_projection_and_hide_private_files() {
    let mut write = entry();
    observe(
        &mut write,
        "write",
        false,
        pi(
            json!({"path":"notes.md","content":"one\ntwo\n"}),
            "in_progress",
        ),
    );
    let written = record(&mut write);
    assert_eq!(
        (
            written.kind,
            written.tool_name.as_str(),
            written.summary.as_str()
        ),
        (ActivityKind::FileChange, "write", "notes.md")
    );
    assert_eq!(written.files[0].additions, Some(2));
    assert!(written.input.iter().all(|field| field.label != "content"));

    for args in [
        json!({"path":"src/app.rs","edits":[{"oldText":"a","newText":"b"},{"oldText":"c","newText":"d"}]}),
        json!({"path":"src/app.rs","oldText":"a","newText":"b"}),
    ] {
        let mut edit = entry();
        observe(&mut edit, "edit", false, pi(args, "in_progress"));
        let edited = record(&mut edit);
        assert_eq!(
            (edited.kind, edited.summary.as_str()),
            (ActivityKind::FileChange, "src/app.rs")
        );
        assert_eq!(edited.files[0].change, FileChangeKind::Modified);
        assert!(edited.files[0].additions.unwrap() >= 1);
        assert!(details(&mut edit)[0].text.contains("+b"));
    }
    let mut malformed = entry();
    observe(
        &mut malformed,
        "edit",
        false,
        pi(
            json!({"path":"src/app.rs","edits":[{"oldText":1}]}),
            "in_progress",
        ),
    );
    assert!(record(&mut malformed).flags.unsupported_shape);

    let mut private = entry();
    observe(
        &mut private,
        "edit",
        false,
        pi(
            json!({"path":"D:/work/.env","edits":[{"oldText":"A=1","newText":"A=never-show-this"}]}),
            "in_progress",
        ),
    );
    assert!(private.output("edit", "never-show-this output", false));
    let hidden_edit = record(&mut private);
    assert!(hidden_edit.flags.private_file && hidden_edit.files[0].hidden);
    assert_eq!(head(&mut private), HIDDEN);
    let mut private_read = entry();
    observe(
        &mut private_read,
        "read",
        false,
        pi(json!({"path":".env"}), "in_progress"),
    );
    assert!(private_read.output("read", "SECRET=never-show-this", false));
    assert_eq!(head(&mut private_read), HIDDEN);
    assert!(!stored(&mut private).contains("never-show-this"));
    assert!(!stored(&mut private_read).contains("never-show-this"));
}

#[test]
fn pi_lab_mcp_and_extension_tools_follow_the_mcp_rules() {
    let mut submit = entry();
    observe(
        &mut submit,
        "mcp__prismlab__lab_submit",
        true,
        pi(
            json!({"adopted_revision":1,"summary":"23 + 34 + 45 = 102","artifacts":[],"checks":[],"remaining_work":[]}),
            "completed",
        ),
    );
    let submitted = record(&mut submit);
    assert_eq!(
        (
            submitted.kind,
            submitted.tool_name.as_str(),
            submitted.summary.as_str()
        ),
        (
            ActivityKind::LabTool,
            "mcp__prismlab__lab_submit",
            "23 + 34 + 45 = 102"
        )
    );
    assert!(submitted.input.contains(&shown("采用修订", "1")));
    assert!(!submitted.flags.unsupported_shape);

    let mut mcp = entry();
    observe(
        &mut mcp,
        "mcp__github__search_issues",
        false,
        pi(json!({"query":"never-show-this"}), "in_progress"),
    );
    let third = record(&mut mcp);
    assert_eq!(third.kind, ActivityKind::Mcp);
    assert_eq!(third.summary, "github · search_issues");
    assert_eq!(third.input, vec![hidden("query")]);

    let mut extension = entry();
    observe(
        &mut extension,
        "deploy_preview",
        false,
        pi(json!({"target":"never-show-this"}), "in_progress"),
    );
    let ext = record(&mut extension);
    assert_eq!(
        (ext.kind, ext.tool_name.as_str()),
        (ActivityKind::Other, "deploy_preview")
    );
    assert_eq!(ext.input, vec![hidden("target")]);
    assert!(!stored(&mut extension).contains("never-show-this"));
    assert!(!stored(&mut mcp).contains("never-show-this"));

    // Arguments of another shape are flagged; none at all show nothing.
    let mut odd = entry();
    observe(&mut odd, "bash", false, pi(json!("ls"), "in_progress"));
    assert!(record(&mut odd).flags.unsupported_shape);
    let mut bare = entry();
    observe(&mut bare, "bash", false, pi(Value::Null, "in_progress"));
    let bare = record(&mut bare);
    assert!(!bare.flags.unsupported_shape && bare.input.is_empty());
}
