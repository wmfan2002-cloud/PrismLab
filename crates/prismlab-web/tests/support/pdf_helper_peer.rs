//! Controlled pipe peer for timeout/cancel/protocol tests, never a PDF parser.
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{self, Read, Write},
    time::Duration,
};

fn main() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(20));
        std::process::exit(124);
    });
    println!("{{\"protocol\":1,\"ready\":true}}");
    io::stdout().flush().unwrap();
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let input: serde_json::Value = serde_json::from_str(&input).unwrap();
    let bytes = STANDARD
        .decode(input["pdf_base64"].as_str().unwrap())
        .unwrap();
    let mode = String::from_utf8(bytes).unwrap();
    if let Some(marker) = mode.strip_prefix("wait:") {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        let mut file = options.open(marker).unwrap();
        file.write_all(b"started").unwrap();
        file.sync_all().unwrap();
        loop {
            std::thread::park_timeout(Duration::from_secs(1));
        }
    }
    match mode.as_str() {
        "wait" => loop {
            std::thread::park_timeout(Duration::from_secs(1));
        },
        "duplicate" => {
            for _ in 0..2 {
                println!(
                    "{{\"protocol\":1,\"result\":{{\"Ok\":{{\"total_pages\":1,\"pages\":[{{\"page\":1,\"text\":\"ok\"}}]}}}}}}"
                );
            }
        }
        "oversize" => println!(
            "{}",
            serde_json::json!({"protocol":1,"result":{"Ok":{"total_pages":1,"pages":[{"page":1,"text":"x".repeat(1024*1024)}]}}})
        ),
        "malformed" => println!("not-json"),
        "empty-exit" => {}
        "bad-exit" => std::process::exit(7),
        _ => println!("{{\"protocol\":1,\"result\":{{\"Err\":\"invalid_pdf\"}}}}"),
    }
}
