//! Collect a fast exit and interact with a program in a private tmux terminal.

use std::error::Error;
use std::time::Duration;

use libtmux::tokio::Server;
use libtmux::{PaneProgram, ProgramExit, ProgramRequest};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass a private tmux socket")?;
    let server = Server::builder().socket_path(socket).build()?;
    let version = server.daemon_version().await?;
    if !version.has_behavior(&libtmux::since::OWNED_PROGRAM) {
        println!(
            "owned program requires tmux {}",
            libtmux::since::OWNED_PROGRAM
        );
        server.shutdown().await?;
        return Ok(());
    }

    let timeout = Duration::from_secs(5);
    let command = PaneProgram::new("/bin/sh")?.args([
        "-c",
        r#"printf '%s\n' "$1"; exit 7"#,
        "example",
        "last λ",
    ]);
    let run = server
        .run_program(ProgramRequest::new(command), timeout)
        .await?;
    assert_eq!(run.completion.exit, ProgramExit::Status(7));
    println!(
        "owned program exited 7: {}",
        run.completion.screen[0].to_string_lossy()
    );

    let command = PaneProgram::new("/bin/sh")?.args([
        "-c",
        r#"IFS= read -r line; printf '<%s>\n' "$line""#,
        "example",
    ]);
    let mut program = server.spawn_program(ProgramRequest::new(command)).await?;
    program.resize(100, 32).await?;
    program.send_line("hello tmux").await?;
    let outcome = program.wait(timeout).await;
    let cleaned = program.cleanup().await;
    let outcome = outcome?;
    cleaned?;
    assert_eq!(outcome.exit, ProgramExit::Status(0));
    let final_line = outcome
        .screen
        .last()
        .ok_or("the terminal showed no output")?;
    assert_eq!(final_line.as_bytes(), b"<hello tmux>");
    println!("owned program replied: {}", final_line.to_string_lossy());

    server.shutdown().await?;
    Ok(())
}
