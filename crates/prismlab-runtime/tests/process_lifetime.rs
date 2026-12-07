//! Service-lifetime binding with real processes and no native agent. A
//! synthetic service starts an idle grandchild through ManagedProcess and is
//! then terminated abruptly; only its binding may end the grandchild.

#[cfg(windows)]
mod bound_tree {
    use std::{
        env,
        io::{BufRead, BufReader},
        path::PathBuf,
        process::{Child, Command, Stdio},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    use serde_json::Value;

    /// Endpoint security on developer machines slows process start and exit.
    const START_DEADLINE: Duration = Duration::from_secs(15);
    const EXIT_DEADLINE: Duration = Duration::from_secs(15);
    const POLL: Duration = Duration::from_millis(200);
    const IMAGE: &str = "process_fixture.exe";

    fn fixture_path() -> PathBuf {
        let fixture = env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples")
            .join(IMAGE);
        assert!(
            fixture.is_file(),
            "cargo test must build the process_fixture example before running these tests"
        );
        fixture
    }

    fn system_tool(name: &str) -> PathBuf {
        PathBuf::from(env::var_os("SystemRoot").expect("Windows provides SystemRoot"))
            .join("System32")
            .join(name)
    }

    /// Read-only liveness probe. Matching the fixture image as well as the PID
    /// keeps an unrelated process that reused the PID from counting as alive.
    fn fixture_running(pid: u64) -> bool {
        let output = Command::new(system_tool("tasklist.exe"))
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "tasklist failed");
        let expected = format!("\"{IMAGE}\",\"{pid}\",").to_ascii_lowercase();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.trim().to_ascii_lowercase().starts_with(&expected))
    }

    /// Ends a surviving grandchild of the negative control. The image filter
    /// restricts the request to this test's fixture executable.
    fn end_fixture(pid: u64) {
        let _ = Command::new(system_tool("taskkill.exe"))
            .args(["/F", "/FI", &format!("PID eq {pid}"), "/FI"])
            .arg(format!("IMAGENAME eq {IMAGE}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    struct Helper {
        child: Child,
        frames: mpsc::Receiver<Value>,
    }

    impl Drop for Helper {
        fn drop(&mut self) {
            // Only the fixture this test started; a no-op after an abrupt kill.
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    impl Helper {
        fn start(mode: &str) -> Self {
            let mut child = Command::new(fixture_path())
                .args(["managed-parent", mode])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let stdout = child.stdout.take().unwrap();
            let (send, frames) = mpsc::channel();
            // The grandchild may inherit this pipe, so EOF is not awaited.
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { return };
                    let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                        return;
                    };
                    if send.send(frame).is_err() {
                        return;
                    }
                }
            });
            Self { child, frames }
        }

        fn next(&self, event: &str) -> Value {
            let frame = self
                .frames
                .recv_timeout(START_DEADLINE)
                .unwrap_or_else(|_| panic!("helper did not report {event}"));
            assert_eq!(frame["event"], event, "{frame}");
            frame
        }

        fn grandchild(&self) -> u64 {
            let frame = self.next("grandchild");
            let pid = frame["pid"].as_u64().unwrap();
            assert!(pid > 0);
            assert_eq!(frame["leader"].as_u64(), Some(pid));
            assert!(fixture_running(pid), "grandchild must run before the kill");
            pid
        }

        /// TerminateProcess: no destructor, Drop or graceful shutdown runs.
        fn kill_abruptly(&mut self) {
            self.child.kill().unwrap();
            let status = self.child.wait().unwrap();
            assert!(!status.success());
        }
    }

    fn gone_within(pid: u64, deadline: Duration) -> Option<Duration> {
        let start = Instant::now();
        loop {
            if !fixture_running(pid) {
                return Some(start.elapsed());
            }
            if start.elapsed() >= deadline {
                return None;
            }
            thread::sleep(POLL);
        }
    }

    #[test]
    fn abrupt_service_death_ends_grandchildren_only_when_bound() {
        let mut bound = Helper::start("bind");
        assert_eq!(bound.next("binding")["result"], "bound");
        let pid = bound.grandchild();
        bound.kill_abruptly();
        let elapsed = gone_within(pid, EXIT_DEADLINE).unwrap_or_else(|| {
            end_fixture(pid);
            panic!("bound grandchild {pid} outlived its killed service")
        });
        eprintln!("bound grandchild {pid} ended {elapsed:?} after its service was killed");

        // Negative control: the identical tree without the binding keeps its
        // grandchild for longer than the bound tree needed to end it.
        let mut unbound = Helper::start("no-bind");
        let survivor = unbound.grandchild();
        unbound.kill_abruptly();
        let window = (elapsed * 2).clamp(Duration::from_secs(3), Duration::from_secs(8));
        let ended = gone_within(survivor, window);
        let still_running = fixture_running(survivor);
        eprintln!("unbound grandchild {survivor} still running after {window:?}: {still_running}");
        end_fixture(survivor);
        assert!(
            ended.is_none() && still_running,
            "unbound grandchild ended after {ended:?}; the control does not measure the binding"
        );
        assert!(
            gone_within(survivor, EXIT_DEADLINE).is_some(),
            "negative-control cleanup failed for {survivor}"
        );
    }
}

#[cfg(not(windows))]
#[test]
fn binding_is_reported_unsupported_without_changing_the_process() {
    use prismlab_runtime::process::{
        DescendantBindingError, DescendantBindingStatus, bind_descendants_to_this_process,
        descendant_binding_status,
    };
    assert_eq!(
        descendant_binding_status(),
        DescendantBindingStatus::NotRequested
    );
    let error = bind_descendants_to_this_process().unwrap_err();
    assert_eq!(error, DescendantBindingError::Unsupported);
    assert_eq!(
        descendant_binding_status(),
        DescendantBindingStatus::Unavailable(error)
    );
}
