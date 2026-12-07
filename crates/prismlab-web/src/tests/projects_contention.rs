use super::*;

const PROJECT: &str = "/api/v1/projects/test-project";

async fn open_teams(server: &LocalServer) {
    for name in ["First team", "Second team"] {
        let (status, team) = request(
            server,
            "POST",
            &format!("{PROJECT}/conversations"),
            json!({"command_id":name.replace(' ', "-"),"name":name}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{team}");
        let (status, opened) = request(
            server,
            "POST",
            &format!(
                "{PROJECT}/conversations/{}/open",
                team["conversation_id"].as_str().unwrap()
            ),
            json!({"command_id":"open"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
    }
}

#[tokio::test]
async fn project_list_waits_for_a_concurrent_service_snapshot_without_reporting_busy_or_idle() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    open_teams(&server).await;
    server.projects.drain_restore_tasks().await;
    let states = server.projects.opened().unwrap();
    assert_eq!(states.len(), 3);
    // /open returns before its coordinator warmup releases its work slot.
    // Finish that independent work before measuring the service preview's
    // exact one-slot-per-conversation admission below.
    tokio::time::timeout(Duration::from_secs(3), async {
        while states
            .iter()
            .any(|state| state.warming_coordinator.load(Ordering::Acquire))
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("conversation warmups did not finish");
    assert!(
        states
            .iter()
            .all(|state| state.work_slots.available_permits() == WORK_SLOTS)
    );
    for state in &states {
        let mut owner = state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner.control("fixture-pause", version, "pause").unwrap();
    }

    // Hold one actor to observe the /service snapshot using one work slot
    // per conversation while leaving other operations admitted.
    let held = states.last().unwrap().owned.clone();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let (locked, acquired) = tokio::sync::oneshot::channel();
    let holder = tokio::task::spawn_blocking(move || {
        let _owner = held.lock().unwrap();
        let _ = locked.send(());
        let _ = wait.recv();
    });
    acquired.await.unwrap();
    let service = tokio::spawn(
        server.router.clone().oneshot(
            Request::builder()
                .uri("/api/v1/service")
                .header("host", server.address.to_string())
                .header("authorization", format!("Bearer {}", server.token))
                .body(Body::empty())
                .unwrap(),
        ),
    );
    let admitted = tokio::time::timeout(Duration::from_secs(3), async {
        while states
            .iter()
            .any(|state| state.work_slots.available_permits() != WORK_SLOTS - 1)
        {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    if let Err(error) = admitted {
        let permits = states
            .iter()
            .map(|state| state.work_slots.available_permits())
            .collect::<Vec<_>>();
        let finished = service.is_finished();
        let _ = release.send(());
        holder.await.unwrap();
        service.abort();
        panic!(
            "service preview admission timed out: {error:?}; available permits: {permits:?}; finished: {finished}"
        );
    }
    let shared_gate_available = server.service.gate.try_read().is_ok();
    let available_owner = states.first().unwrap();
    let independent_read =
        tokio::time::timeout(Duration::from_secs(1), available_owner.inspect(|_| Ok(()))).await;
    let listing = request(&server, "GET", "/api/v1/projects", Value::Null);
    tokio::pin!(listing);
    let during_snapshot = tokio::time::timeout(Duration::from_millis(50), &mut listing).await;
    release.send(()).unwrap();
    holder.await.unwrap();
    assert!(
        shared_gate_available,
        "a preview must allow concurrent admission"
    );
    independent_read.unwrap().unwrap();
    assert!(
        during_snapshot.is_err(),
        "a pending actor read must wait rather than fail or invent a status: {during_snapshot:?}"
    );
    let response = tokio::time::timeout(Duration::from_secs(3), service)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let (status, page) = tokio::time::timeout(Duration::from_secs(3), listing)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"][0]["conversation_count"], 3);
    assert_eq!(page["items"][0]["open"], true);
    assert_eq!(page["items"][0]["status"], "paused");
    assert!(
        states
            .iter()
            .all(|state| state.work_slots.available_permits() == WORK_SLOTS)
    );
}

#[tokio::test]
async fn project_list_preserves_a_genuine_unreadable_actor_error() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    open_teams(&server).await;
    let states = server.projects.opened().unwrap();
    let owned = states.last().unwrap().owned.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = owned.lock().unwrap();
            panic!("synthetic poisoned actor");
        })
        .join()
        .is_err()
    );
    let (status, page) = request(&server, "GET", "/api/v1/projects", Value::Null).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{page}");
    assert_eq!(page["error"]["code"], "storage_error");
    assert!(page.get("items").is_none());
}
