use prismlab_web::{LocalServer, parse_arguments};

mod startup_receipt;

fn main() -> std::process::ExitCode {
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(
            prismlab_web::pdf_evidence::PDF_HELPER_ARGUMENT,
        ))
    {
        if std::env::args_os().count() != 2 {
            return std::process::ExitCode::FAILURE;
        }
        return prismlab_web::pdf_evidence::run_pdf_helper();
    }
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(prismlab_web::LOCAL_BACKUP_ARGUMENT))
    {
        return prismlab_web::run_local_backup_cli();
    }
    // Before the async runtime or any child process exists: every process this
    // service starts must end with it, even after a crash or external kill.
    // A failure is reported but does not block startup; /api/v1/service shows it.
    if let Err(error) = prismlab_runtime::process::bind_descendants_to_this_process() {
        eprintln!(
            "PrismLab: warning [{}]: {error}; Agent processes started by this service may keep running if it ends unexpectedly",
            error.code()
        );
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => {
            eprintln!("PrismLab: could not start the service runtime");
            return std::process::ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("PrismLab: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), prismlab_web::StartupError> {
    let config = parse_arguments(std::env::args_os().skip(1))?;
    let private_launch = config.ready_file.is_some();
    let parent_stdin = config.parent_stdin;
    let server = match LocalServer::bind(config.clone()).await {
        Ok(server) => server,
        Err(error) => {
            // A background WMI launch has no stderr pipe. This exact launch's
            // bounded receipt preserves the same safe cause for its launcher.
            // If writing fails, stderr still reports the original error.
            let _ = startup_receipt::write(&config, error);
            return Err(error);
        }
    };
    if private_launch {
        println!(
            "PrismLab listening on {}. Launch link saved to the private ready-file.",
            server.address()
        );
    } else {
        println!("Open PrismLab: {}", server.launch_url());
    }
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let service = server.run_until(async {
        let _ = stopped.await;
    });
    tokio::pin!(service);
    let parent_closed = async {
        if parent_stdin {
            let (closed, receive) = tokio::sync::oneshot::channel();
            // Do not use Tokio's non-cancelable stdin/spawn_blocking worker:
            // runtime shutdown must not wait on an otherwise open input pipe.
            std::thread::spawn(move || {
                use std::io::Read;
                let mut input = std::io::stdin().lock();
                let mut byte = [0u8; 1];
                loop {
                    match input.read(&mut byte) {
                        Ok(0) => break,
                        Ok(_) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                let _ = closed.send(());
            });
            let _ = receive.await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        result = &mut service => result,
        signal = tokio::signal::ctrl_c() => {
            signal.map_err(|_| prismlab_web::StartupError::ShutdownSignal)?;
            let _ = stop.send(());
            service.await
        },
        () = parent_closed => {
            let _ = stop.send(());
            service.await
        },
    }
}
