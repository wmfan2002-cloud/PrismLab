use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut options = HashMap::new();
    while let Some(flag) = args.next() {
        if flag != "--parent-stdin" {
            options.insert(flag, args.next().unwrap());
        }
    }
    if options["--project"] == "fixture-start-cancel" {
        let root = std::path::PathBuf::from(&options["--private-state"]);
        fs::write(root.join("fixture-started"), "started").unwrap();
        let mut byte = [0];
        let _ = std::io::stdin().read(&mut byte);
        fs::write(root.join("fixture-eof"), "eof").unwrap();
        thread::sleep(Duration::from_millis(150));
        return;
    }
    if options["--project"] == "fixture-hang" {
        thread::sleep(Duration::from_secs(15));
        return;
    }
    let diagnostic =
        std::path::PathBuf::from(&options["--private-state"]).join("fixture-error.txt");
    std::panic::set_hook(Box::new(move |error| {
        let _ = fs::write(&diagnostic, error.to_string());
    }));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let ready = json!({"url":format!("http://127.0.0.1:{}/#token={}", listener.local_addr().unwrap().port(), "a".repeat(64)),
        "service_id":"fixture-service","project_id":options["--project"],"workspace":options["--workspace"]});
    fs::write(&options["--ready-file"], ready.to_string()).unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut byte = [0];
        let _ = std::io::stdin().read(&mut byte);
        let _ = send.send(());
    });
    let mut phase = "running";
    let mut command = None;
    let mut fixture_end = None;
    let mut request_count = 0;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if fixture_end.is_some_and(|end| Instant::now() >= end) {
            return;
        }
        if receive.try_recv().is_ok() {
            return;
        }
        if let Ok((mut stream, _)) = listener.accept() {
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            let mut header_end = 0;
            let mut length = 0;
            loop {
                let count = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..count]);
                if header_end == 0
                    && let Some(end) = request.windows(4).position(|v| v == b"\r\n\r\n")
                {
                    header_end = end + 4;
                    let headers = String::from_utf8_lossy(&request[..header_end]).to_lowercase();
                    length = headers
                        .lines()
                        .find_map(|v| v.strip_prefix("content-length: "))
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                }
                if count == 0 || header_end > 0 && request.len() >= header_end + length {
                    break;
                }
            }
            let first = String::from_utf8_lossy(&request)
                .lines()
                .next()
                .unwrap()
                .to_owned();
            let finish = first.contains("/finish ");
            if first.starts_with("POST /api/v1/service/shutdown ") {
                let body: Value = serde_json::from_slice(&request[header_end..]).unwrap();
                command = body["command_id"].as_str().map(ToOwned::to_owned);
                phase = "ready_to_exit";
                if options["--project"] == "fixture-attention" {
                    phase = "needs_attention";
                }
            }
            let body = json!({"service_id":"fixture-service","project_id":options["--project"],"workspace":options["--workspace"],
                "version":"1","phase":phase,"projects":[],"shutdown":command.as_ref().map(|v| json!({"command_id":v,"projects":[{"project_id":options["--project"],"conversation_id":"main","closure":"unconfirmed","paused":true,"error_code":"fixture_unconfirmed"}]}))}).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            if options["--project"] == "fixture-close-request" {
                request_count += 1;
                assert_eq!(request_count, 1, "X must not issue lifecycle HTTP requests");
                fixture_end = Some(Instant::now() + Duration::from_millis(500));
            }
            if options["--project"] == "fixture-user-exit" {
                fs::write(
                    std::path::PathBuf::from(&options["--private-state"])
                        .join("web-lifecycle.jsonl"),
                    "{\"service_id\":\"fixture-service\",\"event\":\"finish_accepted\"}\n",
                )
                .unwrap();
                thread::sleep(Duration::from_millis(150));
                std::process::exit(1);
            }
            if finish {
                return;
            }
            if options["--project"] == "fixture-crash" {
                thread::sleep(Duration::from_millis(150));
                std::process::exit(1);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    std::process::exit(2);
}
