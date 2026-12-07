use super::*;
use prismlab_collaboration::{ChatMessage, MessageAuthor, MessageDelivery, MessageKind};

const PROJECT: &str = "/api/v1/projects/test-project";

async fn create_conversation(server: &LocalServer, command: &str, name: &str) -> (String, String) {
    let (status, value) = request(
        server,
        "POST",
        &format!("{PROJECT}/conversations"),
        json!({"command_id": command, "name": name}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let id = value["conversation_id"].as_str().unwrap().to_owned();
    (id.clone(), format!("{PROJECT}/conversations/{id}"))
}

async fn open_conversation(server: &LocalServer, path: &str) {
    let (status, value) = request(
        server,
        "POST",
        &format!("{path}/open"),
        json!({"command_id": "open-conversation"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
}

fn empty_agents() -> crate::agents::AgentDirectory {
    crate::agents::AgentDirectory::load(None, |_| None)
}

#[tokio::test]
async fn team_preferences_are_inheritable_and_scoped_to_the_selected_conversation() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (_, first) = create_conversation(&server, "first-conversation", "第一组").await;
    let (_, second) = create_conversation(&server, "second-conversation", "第二组").await;
    open_conversation(&server, &first).await;
    open_conversation(&server, &second).await;

    let (status, inherited) = request(
        &server,
        "GET",
        &format!("{first}/team/preferences"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{inherited}");
    assert_eq!(inherited["scope"], "global");
    assert_eq!(inherited["effective"]["mode"], "selected");
    assert_eq!(inherited["override_preferences"], Value::Null);

    let (status, custom) = request(
        &server,
        "PUT",
        &format!("{first}/team/preferences"),
        json!({"scope":"custom","preferences":{"mode":"all_installed","members":{}}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{custom}");
    assert_eq!(custom["scope"], "custom");
    assert_eq!(custom["effective"]["mode"], "all_installed");

    let (status, retained) = request(
        &server,
        "PUT",
        &format!("{first}/team/preferences"),
        json!({"scope":"custom"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{retained}");
    assert_eq!(retained["effective"]["mode"], "all_installed");

    let second_view = request(
        &server,
        "GET",
        &format!("{second}/team/preferences"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(second_view["scope"], "global");
    assert_eq!(second_view["effective"]["mode"], "selected");

    let (status, returned_to_global) = request(
        &server,
        "PUT",
        &format!("{first}/team/preferences"),
        json!({"scope":"global"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{returned_to_global}");
    assert_eq!(returned_to_global["scope"], "global");
    assert_eq!(returned_to_global["effective"]["mode"], "selected");
    assert_eq!(returned_to_global["override_preferences"], Value::Null);
}

#[tokio::test]
async fn scratch_project_is_reused_and_can_create_an_open_conversation_without_git() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (status, created) = request(
        &server,
        "POST",
        "/api/v1/projects/scratch",
        json!({
            "command_id":"scratch-first",
            "create_conversation":true,
            "name":"随手研究"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["project"]["name"], "独立对话");
    assert_eq!(created["project"]["is_scratch"], true);
    assert_eq!(created["project"]["open"], true);
    assert_eq!(created["conversation"]["name"], "随手研究");
    assert_eq!(created["conversation"]["open"], true);
    let project_id = created["project"]["project_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (status, reused) = request(
        &server,
        "POST",
        "/api/v1/projects/scratch",
        json!({"command_id":"scratch-second"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reused}");
    assert_eq!(
        reused["project"]["project_id"].as_str(),
        Some(project_id.as_str())
    );
    assert_eq!(reused["project"]["is_scratch"], true);
    assert_eq!(reused["conversation"], Value::Null);

    let projects = request(&server, "GET", "/api/v1/projects", Value::Null)
        .await
        .1;
    assert_eq!(
        projects["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["project_id"].as_str() == Some(project_id.as_str()))
            .unwrap()["is_scratch"],
        true
    );
    assert_eq!(
        projects["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["project_id"] == "test-project")
            .unwrap()["is_scratch"],
        false
    );
    let snapshot = request(
        &server,
        "GET",
        &format!("/api/v1/projects/{project_id}"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(snapshot["is_scratch"], true);
    assert!(fixture.root.join("scratch-workspace").is_dir());
}

#[tokio::test]
async fn conversation_summary_uses_the_latest_observed_message_timestamp() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (id, path) = create_conversation(&server, "timestamp-conversation", "最近工作").await;
    open_conversation(&server, &path).await;
    let state = server.projects.conversation("test-project", &id).unwrap();
    state
        .owned
        .lock()
        .unwrap()
        .conversation
        .append(ChatMessage {
            id: "timestamp-message".into(),
            sequence: 0,
            author: MessageAuthor::User,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Text,
            text: "最新留言".into(),
            delivery: MessageDelivery::Processed,
            recipient: None,
            turn_id: None,
            source_outbox: None,
            target_run: None,
        })
        .unwrap();

    let (status, list) = request(
        &server,
        "GET",
        &format!("{PROJECT}/conversations"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let summary = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["conversation_id"].as_str() == Some(id.as_str()))
        .unwrap();
    assert!(summary["updated_at_ms"].as_u64().is_some());
}

#[tokio::test]
async fn deleting_a_non_default_conversation_removes_its_state_flags_and_listing() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (id, path) = create_conversation(&server, "delete-conversation", "待删除对话").await;
    open_conversation(&server, &path).await;
    let registration = server
        .projects
        .registry
        .lock()
        .unwrap()
        .project("test-project")
        .unwrap();
    let private_state = registration.private_state.join("conversations").join(&id);
    assert!(private_state.is_dir());

    let (status, flags) = request(
        &server,
        "PUT",
        &format!("{path}/flags"),
        json!({"pinned":true,"archived":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{flags}");

    let (status, deleted) = request(&server, "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["project_id"], "test-project");
    assert_eq!(deleted["conversation_id"], id);
    assert!(
        !deleted["remaining_conversation_ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|conversation| conversation == &id)
    );
    assert!(!private_state.exists());

    let (status, listed) = request(
        &server,
        "GET",
        &format!("{PROJECT}/conversations"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(
        !listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["conversation_id"] == id)
    );

    let persisted_flags: Value = serde_json::from_slice(
        &std::fs::read(registration.private_state.join("conversation-flags.json")).unwrap(),
    )
    .unwrap();
    assert!(
        !persisted_flags["pinned"]
            .as_array()
            .is_some_and(|ids| ids.contains(&json!(id)))
    );
    assert!(
        !persisted_flags["archived"]
            .as_array()
            .is_some_and(|ids| ids.contains(&json!(id)))
    );

    let (status, repeated) = request(&server, "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{repeated}");
}

#[tokio::test]
async fn deleting_default_requires_a_visible_replacement_and_project_open_uses_it() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (id, path) = create_conversation(&server, "replacement-conversation", "替代对话").await;
    open_conversation(&server, &path).await;
    let registration = server
        .projects
        .registry
        .lock()
        .unwrap()
        .project("test-project")
        .unwrap();
    for name in [
        "recent-failures.json",
        "keep.lock",
        "keep.lease",
        "keep.owner",
    ] {
        std::fs::write(registration.private_state.join(name), b"preserve").unwrap();
    }

    let (status, deleted) = request(
        &server,
        "DELETE",
        &format!("{PROJECT}/conversations/default"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["conversation_id"], "default");
    assert_eq!(deleted["remaining_conversation_ids"], json!([id.clone()]));
    for database in [
        "collaboration.sqlite",
        "application.sqlite",
        "activity.sqlite",
        "materials.sqlite",
        "sessions.sqlite",
    ] {
        assert!(!registration.private_state.join(database).exists());
    }
    for retained in [
        "conversation-flags.json",
        "recent-failures.json",
        "keep.lock",
        "keep.lease",
        "keep.owner",
    ] {
        assert!(registration.private_state.join(retained).exists());
    }
    assert!(registration.private_state.join("conversations").is_dir());

    let (status, listed) = request(
        &server,
        "GET",
        &format!("{PROJECT}/conversations"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["conversation_id"], id);

    let projects = request(
        &server,
        "GET",
        "/api/v1/projects?include_conversations=true",
        Value::Null,
    )
    .await
    .1;
    let project = projects["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["project_id"] == "test-project")
        .unwrap();
    assert_eq!(project["conversation_count"], 1);
    assert_eq!(project["conversations"].as_array().unwrap().len(), 1);

    let (status, opened) = request(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"open-after-default-delete"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    assert_eq!(opened["conversation_id"], id);
    assert!(
        registration
            .private_state
            .join("conversations")
            .join(id)
            .exists()
    );
}

#[tokio::test]
async fn deleting_the_only_regular_project_conversation_returns_conflict() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();

    let (status, response) = request(
        &server,
        "DELETE",
        &format!("{PROJECT}/conversations/default"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{response}");
    assert_eq!(response["error"]["code"], "cannot_delete_last_conversation");

    let listed = request(
        &server,
        "GET",
        &format!("{PROJECT}/conversations"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["conversation_id"], "default");
}

#[tokio::test]
async fn scratch_creation_hides_the_empty_default_and_deduplicates_placeholder_titles() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (status, first) = request(
        &server,
        "POST",
        "/api/v1/projects/scratch",
        json!({"command_id":"scratch-default-one","create_conversation":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["conversation"]["name"], "新对话");
    let project_id = first["project"]["project_id"].as_str().unwrap();
    let path = format!("/api/v1/projects/{project_id}/conversations");

    let (status, listed) = request(&server, "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_ne!(listed["items"][0]["conversation_id"], "default");
    assert_eq!(first["project"]["conversation_count"], 1);

    let (status, second) = request(
        &server,
        "POST",
        "/api/v1/projects/scratch",
        json!({"command_id":"scratch-default-two","create_conversation":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["conversation"]["name"], "新对话 2");
    assert_eq!(second["project"]["conversation_count"], 2);

    let (status, retry) = request(
        &server,
        "POST",
        "/api/v1/projects/scratch",
        json!({"command_id":"scratch-default-two","create_conversation":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{retry}");
    assert_eq!(
        retry["conversation"]["conversation_id"],
        second["conversation"]["conversation_id"]
    );
    assert_eq!(retry["conversation"]["name"], "新对话 2");

    let listed = request(&server, "GET", &path, Value::Null).await.1;
    assert_eq!(listed["items"].as_array().unwrap().len(), 2);
    assert!(
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["conversation_id"] != "default")
    );
}

#[tokio::test]
async fn default_conversation_can_be_renamed_and_listed_with_its_new_title() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();

    let (status, renamed) = request(
        &server,
        "POST",
        &format!("{PROJECT}/conversations/default/rename"),
        json!({"command_id":"rename-default","name":"研究主线"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["conversation_id"], "default");
    assert_eq!(renamed["name"], "研究主线");

    let (status, listed) = request(
        &server,
        "GET",
        &format!("{PROJECT}/conversations"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let default = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["conversation_id"] == "default")
        .unwrap();
    assert_eq!(default["name"], "研究主线");
}

#[tokio::test]
async fn deleting_default_preserves_peer_drafts_and_removes_default_drafts() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (peer_id, peer_path) = create_conversation(&server, "draft-peer", "同行对话").await;
    open_conversation(&server, &peer_path).await;

    for (path, write_id, value) in [
        (
            format!("{PROJECT}/conversations/default/ui-drafts"),
            "default-draft",
            "default text",
        ),
        (format!("{peer_path}/ui-drafts"), "peer-draft", "peer text"),
    ] {
        let (status, saved) = request(
            &server,
            "PUT",
            &path,
            json!({
                "kind":"composer",
                "key":"main",
                "expected_version":"0",
                "write_id":write_id,
                "value":value
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
    }

    let registration = server
        .projects
        .registry
        .lock()
        .unwrap()
        .project("test-project")
        .unwrap();
    let drafts_path = registration.private_state.join("ui-drafts.sqlite");
    assert!(drafts_path.is_file());

    let (status, deleted) = request(
        &server,
        "DELETE",
        &format!("{PROJECT}/conversations/default"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert!(drafts_path.is_file());

    let db = rusqlite::Connection::open(&drafts_path).unwrap();
    let mut query = db
        .prepare("SELECT conversation,value FROM drafts ORDER BY conversation")
        .unwrap();
    let rows = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, peer_id);
    assert_eq!(
        serde_json::from_str::<Value>(&rows[0].1).unwrap(),
        "peer text"
    );

    let (status, peer_drafts) = request(
        &server,
        "GET",
        &format!("{peer_path}/ui-drafts"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{peer_drafts}");
    assert_eq!(peer_drafts["items"].as_array().unwrap().len(), 1);
    assert_eq!(peer_drafts["items"][0]["value"], "peer text");
}

#[tokio::test]
async fn deleting_default_then_last_peer_returns_conflict() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (peer_id, peer_path) = create_conversation(&server, "last-peer", "最后的对话").await;

    let (status, deleted_default) = request(
        &server,
        "DELETE",
        &format!("{PROJECT}/conversations/default"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted_default}");

    let (status, response) = request(&server, "DELETE", &peer_path, Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{response}");
    assert_eq!(response["error"]["code"], "cannot_delete_last_conversation");

    let listed = request(
        &server,
        "GET",
        &format!("{PROJECT}/conversations"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["conversation_id"], peer_id);
}

#[tokio::test]
async fn deleted_default_cannot_be_renamed_flagged_or_opened() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (_, peer_path) = create_conversation(&server, "deleted-default-peer", "保留对话").await;
    open_conversation(&server, &peer_path).await;

    let (status, deleted) = request(
        &server,
        "DELETE",
        &format!("{PROJECT}/conversations/default"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");

    for (method, path, body) in [
        (
            "POST",
            format!("{PROJECT}/conversations/default/rename"),
            json!({"command_id":"rename-deleted-default","name":"复活"}),
        ),
        (
            "PUT",
            format!("{PROJECT}/conversations/default/flags"),
            json!({"pinned":true}),
        ),
        (
            "POST",
            format!("{PROJECT}/conversations/default/open"),
            json!({"command_id":"open-deleted-default"}),
        ),
    ] {
        let (status, response) = request(&server, method, &path, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}: {response}");
    }
    assert_eq!(
        request(&server, "GET", &peer_path, Value::Null).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn scratch_recreates_a_placeholder_after_default_deletion_when_create_is_false() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (status, initial) = request(
        &server,
        "POST",
        "/api/v1/projects/scratch",
        json!({"command_id":"scratch-before-delete","create_conversation":false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{initial}");
    let project_id = initial["project"]["project_id"].as_str().unwrap();
    let project_conversations = format!("/api/v1/projects/{project_id}/conversations");
    let (status, listed_before) =
        request(&server, "GET", &project_conversations, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{listed_before}");
    assert_eq!(listed_before["items"].as_array().unwrap().len(), 1);
    let peer_id = listed_before["items"][0]["conversation_id"]
        .as_str()
        .unwrap();
    let peer_path = format!("{project_conversations}/{peer_id}");
    let (status, deleted_peer) = request(&server, "DELETE", &peer_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{deleted_peer}");

    let (status, empty_projects) = request(
        &server,
        "GET",
        "/api/v1/projects?include_conversations=true",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{empty_projects}");
    let empty_project = empty_projects["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["project_id"] == project_id)
        .unwrap();
    assert_eq!(empty_project["conversation_count"], 0);
    assert_eq!(empty_project["conversations"].as_array().unwrap().len(), 0);

    let default_path = format!("/api/v1/projects/{project_id}/conversations/default");

    let (status, deleted) = request(&server, "DELETE", &default_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["remaining_conversation_ids"], json!([]));

    let (status, reopened) = request(
        &server,
        "POST",
        "/api/v1/projects/scratch",
        json!({"command_id":"scratch-after-delete","create_conversation":false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reopened}");
    assert_eq!(reopened["project"]["conversation_count"], 1);
    assert_eq!(reopened["project"]["open"], true);
    assert_eq!(reopened["conversation"]["name"], "新对话");
    let fresh_id = reopened["conversation"]["conversation_id"]
        .as_str()
        .unwrap();
    assert_ne!(fresh_id, "default");

    let (status, listed) = request(&server, "GET", &project_conversations, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["conversation_id"], fresh_id);
    assert_eq!(listed["items"][0]["name"], "新对话");
}

#[tokio::test]
async fn peer_delete_retries_after_private_cleanup_failure() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (peer_id, peer_path) = create_conversation(&server, "retry-peer", "可重试删除").await;
    open_conversation(&server, &peer_path).await;

    let (status, saved) = request(
        &server,
        "PUT",
        &format!("{peer_path}/ui-drafts"),
        json!({
            "kind":"composer",
            "key":"main",
            "expected_version":"0",
            "write_id":"retry-peer-draft",
            "value":"keep until cleanup succeeds"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let registration = server
        .projects
        .registry
        .lock()
        .unwrap()
        .project("test-project")
        .unwrap();
    let blocker = registration.private_state.join("ui-drafts.sqlite-wal");
    fs::create_dir(&blocker).unwrap();

    let (status, failed) = request(&server, "DELETE", &peer_path, Value::Null).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{failed}");

    let (status, listed) = request(
        &server,
        "GET",
        &format!("{PROJECT}/conversations"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["conversation_id"] == peer_id),
        "registration remains reachable for retry after cleanup failure"
    );

    fs::remove_dir(&blocker).unwrap();
    let (status, retried) = request(&server, "DELETE", &peer_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["remaining_conversation_ids"], json!(["default"]));

    let (status, third) = request(&server, "DELETE", &peer_path, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{third}");
    assert!(
        !registration
            .private_state
            .join("conversations")
            .join(&peer_id)
            .exists()
    );
}

#[tokio::test]
async fn default_delete_retries_pending_cleanup_after_failure() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), empty_agents())
        .await
        .unwrap();
    let (peer_id, peer_path) = create_conversation(&server, "default-retry-peer", "保留对话").await;
    open_conversation(&server, &peer_path).await;

    let (status, saved) = request(
        &server,
        "PUT",
        &format!("{PROJECT}/conversations/default/ui-drafts"),
        json!({
            "kind":"composer",
            "key":"main",
            "expected_version":"0",
            "write_id":"retry-default-draft",
            "value":"default draft"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let registration = server
        .projects
        .registry
        .lock()
        .unwrap()
        .project("test-project")
        .unwrap();
    let blocker = registration.private_state.join("ui-drafts.sqlite-wal");
    fs::create_dir(&blocker).unwrap();

    let default_path = format!("{PROJECT}/conversations/default");
    let (status, failed) = request(&server, "DELETE", &default_path, Value::Null).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{failed}");

    // Tombstone took effect immediately so the half-deleted default cannot reopen.
    let (status, reopened) = request(
        &server,
        "POST",
        &format!("{default_path}/open"),
        json!({"command_id":"reopen-half-deleted-default"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{reopened}");

    fs::remove_dir(&blocker).unwrap();
    let (status, retried) = request(&server, "DELETE", &default_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["remaining_conversation_ids"], json!([peer_id]));

    let (status, third) = request(&server, "DELETE", &default_path, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{third}");
}
