//! Synthetic resource-limit probes. No user files or external processes.
use prismlab_runtime::process::{PdfHelperLimits, limit_pdf_helper_current_process};
use std::{
    env,
    hint::black_box,
    io::{self, Write},
    process::ExitCode,
};

fn main() -> ExitCode {
    let mode = env::args().nth(1).unwrap_or_default();
    if mode == "environment" {
        println!(
            "{}",
            serde_json::json!({"path_present":env::var_os("PATH").is_some(),"probe":env::var("PRISMLAB_PDF_PROBE").ok()})
        );
        return ExitCode::SUCCESS;
    }
    let limits = PdfHelperLimits {
        memory_bytes: 64 * 1024 * 1024,
        cpu_seconds: 1,
    };
    if limit_pdf_helper_current_process(limits).is_err() {
        println!("{{\"limits\":false}}");
        return ExitCode::FAILURE;
    }
    match mode.as_str() {
        "memory" => {
            let mut bytes = Vec::<u8>::new();
            println!(
                "{}",
                serde_json::json!({"allocation_refused":bytes.try_reserve_exact(128*1024*1024).is_err()})
            );
        }
        "cpu" => {
            println!("{{\"limits\":true}}");
            let _ = io::stdout().flush();
            let mut value = 0_u64;
            loop {
                value = black_box(value.wrapping_add(1));
            }
        }
        "idempotent" => {
            let same = limit_pdf_helper_current_process(limits).is_ok();
            let different = limit_pdf_helper_current_process(PdfHelperLimits {
                cpu_seconds: 2,
                ..limits
            })
            .is_err();
            println!(
                "{}",
                serde_json::json!({"same":same,"different_rejected":different})
            );
        }
        _ => return ExitCode::FAILURE,
    }
    ExitCode::SUCCESS
}
