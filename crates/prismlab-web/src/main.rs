use prismlab_web::{LocalServer, cli, parse_arguments};

mod startup_receipt;

enum LaunchMode {
    Friendly(cli::FriendlyLaunch),
    StrictSidecar(Vec<std::ffi::OsString>),
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os();
    let arg0 = args.next();
    let rest: Vec<std::ffi::OsString> = args.collect();

    if rest.first().map(std::ffi::OsString::as_os_str)
        == Some(std::ffi::OsStr::new(
            prismlab_web::pdf_evidence::PDF_HELPER_ARGUMENT,
        ))
    {
        if rest.len() != 1 {
            return std::process::ExitCode::FAILURE;
        }
        return prismlab_web::pdf_evidence::run_pdf_helper();
    }
    if rest.first().map(std::ffi::OsString::as_os_str)
        == Some(std::ffi::OsStr::new(prismlab_web::LOCAL_BACKUP_ARGUMENT))
    {
        return prismlab_web::run_local_backup_cli();
    }

    match rest.first().and_then(|value| value.to_str()) {
        Some("--help" | "-h") => {
            cli::print_usage();
            return std::process::ExitCode::SUCCESS;
        }
        Some("--version" | "-V") => {
            cli::print_version();
            return std::process::ExitCode::SUCCESS;
        }
        Some("backup") => {
            return cli::run_backup_cli(rest.into_iter().skip(1));
        }
        _ => {}
    }

    let is_serve = rest.first().and_then(|value| value.to_str()) == Some("serve");
    let is_alias = arg0.as_deref().is_some_and(cli::is_prismlab_alias);
    let mode = if is_serve || is_alias {
        let command = match cli::parse_friendly_arguments(rest) {
            Ok(command) => command,
            Err(error) => {
                eprintln!("PrismLab: {error}");
                return std::process::ExitCode::FAILURE;
            }
        };
        let options = match command {
            cli::FriendlyCommand::Help => {
                cli::print_usage();
                return std::process::ExitCode::SUCCESS;
            }
            cli::FriendlyCommand::Version => {
                cli::print_version();
                return std::process::ExitCode::SUCCESS;
            }
            cli::FriendlyCommand::Serve(options) => options,
        };
        match cli::resolve_friendly_launch(&options) {
            Ok(launch) => LaunchMode::Friendly(launch),
            Err(error) => {
                eprintln!("PrismLab: {error}");
                return std::process::ExitCode::FAILURE;
            }
        }
    } else {
        LaunchMode::StrictSidecar(rest)
    };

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
    let result = match mode {
        LaunchMode::Friendly(launch) => {
            runtime.block_on(run_with_config(launch.config, true, launch.open))
        }
        LaunchMode::StrictSidecar(args) => runtime.block_on(async move {
            let config = parse_arguments(args)?;
            run_with_config(config, false, false).await
        }),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("PrismLab: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run_with_config(
    config: prismlab_web::Config,
    friendly: bool,
    open_browser: bool,
) -> Result<(), prismlab_web::StartupError> {
    #[cfg(unix)]
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| prismlab_web::StartupError::ShutdownSignal)?;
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
    if friendly {
        cli::print_startup_banner(&config, &server);
    } else if private_launch {
        println!(
            "PrismLab listening on {}. Launch link saved to the private ready-file.",
            server.address()
        );
    } else {
        println!("Open PrismLab: {}", server.launch_url());
    }
    if friendly && open_browser {
        let url = server.launch_url();
        if let Err(error) = tokio::task::spawn_blocking(move || cli::open_browser_for_launch(&url))
            .await
            .unwrap_or_else(|_| Err(std::io::Error::other("browser launcher task failed")))
        {
            eprintln!(
                "PrismLab: warning: could not open browser ({error}); open the launch URL manually"
            );
        }
    }
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let service = server.run_until(async {
        let _ = stopped.await;
    });
    tokio::pin!(service);
    let terminate = async {
        #[cfg(unix)]
        {
            let _ = sigterm.recv().await;
        }
        #[cfg(not(unix))]
        {
            std::future::pending::<()>().await;
        }
    };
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
        () = terminate => {
            let _ = stop.send(());
            service.await
        },
        () = parent_closed => {
            let _ = stop.send(());
            service.await
        },
    }
}
