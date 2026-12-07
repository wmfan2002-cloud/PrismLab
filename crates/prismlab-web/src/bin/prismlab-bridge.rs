#[tokio::main]
async fn main() -> std::process::ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    // Native MCP clients start the relay with no arguments and piped stdin.
    // Any argument, or a terminal on stdin, selects the command-line client
    // that `lab_tools: shell_cli` Agents run as `PRISMLAB_CLI`.
    if !arguments.is_empty() || std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return std::process::ExitCode::from(prismlab_web::run_bridge_cli(arguments).await);
    }
    match prismlab_web::run_bridge().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
