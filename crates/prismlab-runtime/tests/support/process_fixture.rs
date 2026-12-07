//! Bounded synthetic subprocesses for the transport integration tests.
//! No agent, model, user configuration, network, or filesystem writes are used.

use std::{
    env,
    ffi::OsString,
    io::{self, BufRead, Read, Write},
    process::{self, Child, Command, Stdio},
    thread,
    time::Duration,
};

const SAFETY_TIMEOUT: Duration = Duration::from_secs(20);
const FLOOD_BYTES: usize = 256 * 1024;

fn main() {
    // A blocked stdin or full pipe must not leave a fixture running forever.
    thread::spawn(|| {
        thread::sleep(SAFETY_TIMEOUT);
        process::exit(124);
    });
    if let Err(error) = run() {
        eprintln!("synthetic fixture I/O failure: {}", error.kind());
        process::exit(2);
    }
}

fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    match args.next().as_deref().and_then(|value| value.to_str()) {
        Some("echo") => echo(),
        Some("fragments") => fragments(),
        Some("invalid-frames") => invalid_frames(),
        Some("exit") => {
            output("{\"event\":\"exiting\",\"code\":23}")?;
            io::stderr().write_all(b"synthetic nonzero exit\n")?;
            process::exit(23);
        }
        Some("wait") => wait_for_interrupt(),
        Some("flood-stderr") => flood_stderr(),
        Some("read-prefix-exit") => read_prefix_then_exit(),
        Some("spawn-descendant") => spawn_descendant("descendant-child", 1),
        Some("exit-leaving-descendant") => {
            // The test's managed group, not this exiting leader, owns cleanup.
            drop(spawn_child("idle", 1)?);
            Ok(())
        }
        Some("descendant-child") => spawn_descendant("idle", 2),
        Some("idle") => idle(),
        Some("inspect") => inspect(args.collect()),
        Some("codex-script") => codex_script(),
        Some("managed-parent") => managed_parent(args.next()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unknown synthetic fixture mode",
        )),
    }
}

fn output(value: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(format!("{value}\n").as_bytes())?;
    stdout.flush()
}

fn quoted(value: &str) -> String {
    let mut encoded = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => encoded.push_str("\\\""),
            '\\' => encoded.push_str("\\\\"),
            '\n' => encoded.push_str("\\n"),
            '\r' => encoded.push_str("\\r"),
            '\t' => encoded.push_str("\\t"),
            character if character < '\u{20}' => {
                encoded.push_str(&format!("\\u{:04x}", u32::from(character)));
            }
            character => encoded.push(character),
        }
    }
    encoded.push('"');
    encoded
}

fn echo() -> io::Result<()> {
    for line in io::stdin().lock().lines() {
        output(&format!(
            "{{\"event\":\"echo\",\"line\":{}}}",
            quoted(&line?)
        ))?;
    }
    Ok(())
}

fn fragments() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    let transcript = "{\"message\":\"修订完成\"}\r\n{\"sequence\":2}\n";
    for bytes in transcript.as_bytes().chunks(3) {
        stdout.write_all(bytes)?;
        stdout.flush()?;
        thread::sleep(Duration::from_millis(1));
    }
    for bytes in "synthetic stderr: 修订\r\n".as_bytes().chunks(2) {
        stderr.write_all(bytes)?;
        stderr.flush()?;
    }
    // EOF must report a truncated frame instead of delivering this object.
    stdout.write_all(b"{\"tail\":true}")?;
    stdout.flush()
}

fn wait_for_interrupt() -> io::Result<()> {
    output("{\"event\":\"ready\"}")?;
    for line in io::stdin().lock().lines() {
        if line? == "{\"method\":\"interrupt\"}" {
            output("{\"event\":\"interrupted\"}")?;
            return Ok(());
        }
        output("{\"event\":\"ignored\"}")?;
    }
    output("{\"event\":\"stdin-closed\"}")
}

fn invalid_frames() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(b"{}\nnot-json\n[]\n\xff\n")?;
    stdout.write_all(&[b'x'; 256])?;
    stdout.write_all(b"\n{\"after\":true}\n")?;
    stdout.flush()
}

fn read_prefix_then_exit() -> io::Result<()> {
    output("{\"event\":\"ready\"}")?;
    // Confirm the writer reached the pipe, then close before its large frame fits.
    io::stdin().read_exact(&mut [0; 1])?;
    output("{\"event\":\"prefix-read\"}")
}

fn flood_stderr() -> io::Result<()> {
    output("{\"event\":\"flood-start\"}")?;
    io::stderr().write_all(&vec![b'x'; FLOOD_BYTES])?;
    output("{\"event\":\"flood-end\"}")
}

fn spawn_descendant(mode: &str, depth: u8) -> io::Result<()> {
    let _ = spawn_child(mode, depth)?.wait()?;
    Ok(())
}

fn spawn_child(mode: &str, depth: u8) -> io::Result<Child> {
    let mut command = Command::new(env::current_exe()?);
    command
        .arg(mode)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW leaves inherited job membership unchanged.
        command.creation_flags(0x0800_0000);
    }
    let child = command.spawn()?;
    output(&format!(
        "{{\"event\":\"descendant\",\"depth\":{depth},\"pid\":{}}}",
        child.id()
    ))?;
    Ok(child)
}

fn idle() -> io::Result<()> {
    output(&format!("{{\"event\":\"idle\",\"pid\":{}}}", process::id()))?;
    thread::sleep(SAFETY_TIMEOUT);
    Ok(())
}

/// Stands in for the Lab service: optionally binds its own lifetime, then
/// starts an idle grandchild through the production ManagedProcess path and
/// reports its PID. It never shuts the child down; the test kills this process
/// abruptly, so no destructor or graceful path can be what ends the grandchild.
fn managed_parent(mode: Option<OsString>) -> io::Result<()> {
    use prismlab_runtime::process::{
        DescendantBindingStatus, ManagedProcess, ProcessLimits, ProcessSpec, TransportEvent,
        bind_descendants_to_this_process, descendant_binding_status,
    };
    let bind = match mode.as_deref().and_then(|value| value.to_str()) {
        Some("bind") => true,
        Some("no-bind") => false,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "managed-parent requires bind or no-bind",
            ));
        }
    };
    if bind {
        let first = bind_descendants_to_this_process();
        // A repeated call must report the same outcome without a second Job.
        let repeated = bind_descendants_to_this_process();
        let result = match (first, descendant_binding_status()) {
            (Ok(()), DescendantBindingStatus::Bound) if repeated == first => "bound".to_owned(),
            (Err(error), DescendantBindingStatus::Unavailable(status))
                if status == error && repeated == first =>
            {
                format!("error:{}", error.code())
            }
            _ => "inconsistent".to_owned(),
        };
        output(&format!(
            "{{\"event\":\"binding\",\"result\":{}}}",
            quoted(&result)
        ))?;
    }
    let spec = ProcessSpec::new(env::current_exe()?, env::current_dir()?).arg("idle");
    let mut child = ManagedProcess::spawn(spec, ProcessLimits::default())
        .map_err(|error| io::Error::other(error.to_string()))?;
    let pid = loop {
        match child.recv_timeout(SAFETY_TIMEOUT) {
            Ok(TransportEvent::Stdout(frame)) if frame["event"] == "idle" => {
                break frame["pid"].as_u64().unwrap_or_default();
            }
            Ok(_) => {}
            Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "grandchild did not report readiness",
                ));
            }
        }
    };
    output(&format!(
        "{{\"event\":\"grandchild\",\"pid\":{pid},\"leader\":{}}}",
        child.id()
    ))?;
    thread::sleep(SAFETY_TIMEOUT);
    drop(child);
    Ok(())
}

fn inspect(args: Vec<OsString>) -> io::Result<()> {
    let args = args
        .iter()
        .map(|value| quoted(&value.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(",");
    let cwd = env::current_dir()?;
    // Read only the test-owned marker, never enumerate the process environment.
    let marker = env::var_os("PRISMLAB_SYNTHETIC_MARKER")
        .map(|value| quoted(&value.to_string_lossy()))
        .unwrap_or_else(|| "null".to_owned());
    output(&format!(
        "{{\"event\":\"inspect\",\"args\":[{args}],\"cwd\":{},\"marker\":{marker}}}",
        quoted(&cwd.to_string_lossy())
    ))
}

fn expect_line(input: &mut impl BufRead, fragments: &[&str]) -> io::Result<()> {
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 || !fragments.iter().all(|part| line.contains(part)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected synthetic protocol step",
        ));
    }
    Ok(())
}

fn codex_script() -> io::Result<()> {
    // This is a fixed transcript, not a general-purpose JSON-RPC implementation.
    let mut input = io::stdin().lock();
    expect_line(&mut input, &["\"id\":1", "\"method\":\"initialize\""])?;
    output("{\"id\":1,\"result\":{\"userAgent\":\"synthetic/0.0\"}}")?;
    expect_line(&mut input, &["\"method\":\"initialized\""])?;
    expect_line(&mut input, &["\"id\":2", "\"method\":\"thread/start\""])?;
    output(
        "{\"id\":2,\"result\":{\"thread\":{\"id\":\"thread-1\",\"status\":{\"type\":\"idle\"},\"turns\":[]}}}",
    )?;
    expect_line(&mut input, &["\"id\":3", "\"method\":\"turn/start\""])?;
    output(
        "{\"id\":3,\"result\":{\"turn\":{\"id\":\"turn-1\",\"status\":\"inProgress\",\"items\":[],\"error\":null}}}",
    )?;
    output(
        "{\"id\":\"approval-1\",\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"thread-1\",\"turnId\":\"turn-1\",\"itemId\":\"command-1\",\"command\":\"synthetic-only\",\"availableDecisions\":[\"decline\",\"cancel\"]}}",
    )?;
    expect_line(
        &mut input,
        &["\"id\":\"approval-1\"", "\"decision\":\"decline\""],
    )?;
    output(
        "{\"method\":\"serverRequest/resolved\",\"params\":{\"threadId\":\"thread-1\",\"requestId\":\"approval-1\"}}",
    )?;
    expect_line(&mut input, &["\"id\":4", "\"method\":\"turn/interrupt\""])?;
    output("{\"id\":4,\"result\":{}}")?;
    output(
        "{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"thread-1\",\"turn\":{\"id\":\"turn-1\",\"status\":\"interrupted\",\"items\":[],\"error\":null}}}",
    )?;
    // Keep the process alive after a native turn ends; exit is a separate fact.
    let mut tail = String::new();
    while input.read_line(&mut tail)? != 0 {
        tail.clear();
    }
    Ok(())
}
