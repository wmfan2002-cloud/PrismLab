use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn receive(stream: &mut TcpStream) -> Value {
    // Windows accepted sockets inherit the listener's nonblocking mode. The
    // fixture uses blocking reads with a deadline after accepting each peer.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = vec![];
    let mut part = [0; 2048];
    loop {
        let read = stream.read(&mut part).unwrap();
        assert!(read > 0);
        bytes.extend_from_slice(&part[..read]);
        if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
            let headers = String::from_utf8(bytes[..end].to_vec()).unwrap();
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer test-bridge-secret-token")
            );
            let length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .map(|n| n.parse::<usize>().unwrap())
                })
                .unwrap();
            if bytes.len() >= end + 4 + length {
                return serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap();
            }
        }
    }
}
fn run_peer(requests: Vec<Value>, fail: bool) -> (std::process::Output, Vec<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let count = requests.len();
    let peer = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut seen = vec![];
        while seen.len() < count {
            let (mut stream, _) = match listener.accept() {
                Ok(value) => value,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            let request = receive(&mut stream);
            let id = request.get("id").cloned();
            let response = if fail {
                json!({"error":{"code":"forbidden","message":"denied"}})
            } else {
                json!({"jsonrpc":"2.0","id":id,"result":match request["method"].as_str().unwrap(){"initialize"=>json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}}}),"tools/list"=>json!({"tools":[{"name":"lab_submit"}]}),"tools/call"=>json!({"content":[{"type":"text","text":"stored"}],"isError":false}),_=>json!({})}})
            };
            let body = if id.is_none() {
                String::new()
            } else {
                response.to_string()
            };
            let status = if fail {
                "403 Forbidden"
            } else if id.is_none() {
                "204 No Content"
            } else {
                "200 OK"
            };
            stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).unwrap();
            seen.push(request);
        }
        seen
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_prismlab-bridge"))
        .env(
            "PRISMLAB_BRIDGE_URL",
            format!("http://{address}/api/bridge/v1"),
        )
        .env("PRISMLAB_BRIDGE_TOKEN", "test-bridge-secret-token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    for request in requests {
        writeln!(child.stdin.as_mut().unwrap(), "{request}").unwrap();
    }
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(15);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("owned bridge fixture timed out");
        }
        thread::sleep(Duration::from_millis(10));
    }
    (child.wait_with_output().unwrap(), peer.join().unwrap())
}

#[test]
fn stdio_mcp_roundtrip_preserves_ids_calls_and_clean_eof() {
    let requests = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":"tools","method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"lab_submit","arguments":{"summary":"synthetic only"}}}),
    ];
    let (output, seen) = run_peer(requests.clone(), false);
    assert!(output.status.success());
    assert_eq!(seen, requests);
    let text = String::from_utf8(output.stdout).unwrap();
    let responses = text
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[1]["id"], "tools");
    assert_eq!(responses[2]["id"], 3);
    assert!(!text.contains("test-bridge-secret-token"));
    assert!(output.stderr.is_empty());
}

#[test]
fn http_denial_returns_scoped_mcp_error_not_credential_or_success() {
    let (output, _) = run_peer(
        vec![json!({"jsonrpc":"2.0","id":99,"method":"tools/list"})],
        true,
    );
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let response: Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(response["id"], 99);
    assert_eq!(response["error"]["code"], -32000);
    assert!(response.get("result").is_none());
    assert!(!text.contains("test-bridge-secret-token"));
}

#[test]
fn invalid_bridge_endpoint_and_malformed_input_fail_without_secrets() {
    for (url, input) in [
        ("https://evil.example/api/bridge/v1", "{}"),
        ("http://127.0.0.1:1/api/bridge/v1", "{"),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_prismlab-bridge"))
            .env("PRISMLAB_BRIDGE_URL", url)
            .env("PRISMLAB_BRIDGE_TOKEN", "test-bridge-secret-token")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = writeln!(child.stdin.take().unwrap(), "{input}");
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(
            !String::from_utf8(output.stderr)
                .unwrap()
                .contains("test-bridge-secret-token")
        );
    }
}
