use std::fs;

use super::*;

fn fixture() -> Assets {
    let binary = std::env::current_exe().unwrap();
    let directory = binary.parent().unwrap().parent().unwrap();
    Assets {
        backend: directory
            .join("examples")
            .join(format!("sidecar_fixture{}", std::env::consts::EXE_SUFFIX)),
        web: directory.into(),
    }
}

#[test]
fn queued_close_wins_before_spawn_even_when_loaded_precedes_it() {
    let mut options = Options::parse(["--smoke".into()], PathBuf::new()).unwrap();
    options.smoke = false;
    let (send, receive) = std::sync::mpsc::channel();
    send.send(Control::Loaded).unwrap();
    send.send(Control::ShutdownAndExit).unwrap();
    let assets = Assets {
        backend: options.private_state.join("must-not-spawn"),
        web: options.private_state.clone(),
    };
    assert!(
        start(
            &options,
            &assets,
            &receive,
            &AtomicBool::new(false),
            &|_| panic!("cancel must not navigate")
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn cancelling_startup_closes_only_owned_stdin_and_waits_for_actual_end() {
    let mut options = Options::parse(["--smoke".into()], PathBuf::new()).unwrap();
    options.smoke = false;
    options.project = "fixture-start-cancel".into();
    let _retain = options.smoke_root.take();
    let started = options.private_state.join("fixture-started");
    let eof = options.private_state.join("fixture-eof");
    let (send, receive) = std::sync::mpsc::channel();
    let handle = thread::spawn(move || {
        start(
            &options,
            &fixture(),
            &receive,
            &AtomicBool::new(false),
            &|_| {},
        )
        .map(|owned| owned.is_none())
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !started.exists() && Instant::now() < deadline {
        thread::sleep(POLL);
    }
    let did_start = started.exists();
    let eof_before_close = eof.exists();
    send.send(Control::ShutdownAndExit).unwrap();
    let closed = handle.join().unwrap().unwrap();
    assert!(did_start && !eof_before_close && closed);
    assert!(eof.exists());
}

#[test]
fn startup_cleanup_attention_is_not_success_even_after_eventual_zero_exit() {
    let mut options = Options::parse(["--smoke".into()], PathBuf::new()).unwrap();
    options.project = "fixture-start-cancel".into();
    let mut child = spawn(
        &options,
        &fixture(),
        &options.private_state.join("ready.json"),
    )
    .unwrap();
    let (events, observed) = std::sync::mpsc::channel();
    let before = Instant::now();
    assert!(!cancel_start(
        &mut child,
        before + Duration::from_millis(20),
        &AtomicBool::new(false),
        &|event| {
            events.send(event).unwrap();
        }
    ));
    assert!(before.elapsed() >= Duration::from_millis(150));
    assert!(matches!(child.try_wait(), Ok(Some(status)) if status.success()));
    assert!(options.private_state.join("fixture-eof").exists());
    assert!(matches!(
        observed.try_recv(),
        Ok(Event::Message("退出状态需要核对", _))
    ));
}

#[test]
fn hung_owned_child_is_terminated_within_the_total_deadline() {
    let mut options = Options::parse(["--smoke".into()], PathBuf::new()).unwrap();
    options.project = "fixture-hang".into();
    let ready = options.private_state.join("ready.json");
    let mut child = spawn(&options, &fixture(), &ready).unwrap();
    let before = Instant::now();
    let forced = stop_child(&mut child, before + Duration::from_secs(1));
    assert!(forced);
    assert!(before.elapsed() < Duration::from_secs(2));
    assert!(child.try_wait().unwrap().is_some());
}

#[test]
fn unconfirmed_shutdown_is_reported_even_when_child_exits_zero() {
    let mut options = Options::parse(["--smoke".into()], PathBuf::new()).unwrap();
    options.project = "fixture-attention".into();
    let (_send, receive) = std::sync::mpsc::channel();
    let mut child = start(
        &options,
        &fixture(),
        &receive,
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap()
    .unwrap();
    assert!(!shutdown(&mut child, &options));
    let report: serde_json::Value = serde_json::from_slice(
        &fs::read(options.private_state.join("desktop-last-exit.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(report["unconfirmed"][0]["project_id"], "fixture-attention");
    assert_eq!(
        report["unconfirmed"][0]["error_code"],
        "fixture_unconfirmed"
    );
    assert!(!report.to_string().contains("token"));
}
