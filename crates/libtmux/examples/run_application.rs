//! Run a program on a tmux terminal and read its exit status and final screen.
//!
//! Needs tmux 3.8 or newer and the facade's `tokio` feature.

use std::error::Error;
use std::time::Duration;

use libtmux::tokio::Server;
use libtmux::{NewSession, PaneProgram, ProgramExit, ProgramRequest};

async fn demonstrate(server: &Server) -> Result<(), Box<dyn Error>> {
    let version = server.capabilities().await?.tmux_version();
    if !version.has_behavior(&libtmux::since::OWNED_PROGRAM) {
        return Err("this example needs tmux 3.8 or newer".into());
    }
    server
        .new_session(NewSession::new("work").command("cat"))
        .await?;
    let program = PaneProgram::new("/bin/sh")?.args([
        "-c",
        r#"printf '%s\n' "$1"; exit 7"#,
        "example",
        "last λ",
    ]);
    let result = server
        .run_program(ProgramRequest::new(program), Duration::from_secs(5))
        .await?;
    let line = result
        .completion
        .screen
        .last()
        .ok_or("the screen is empty")?;
    if result.completion.exit != ProgramExit::Status(7) || line.as_bytes() != "last λ".as_bytes() {
        return Err("the child did not return the expected exit status and final line".into());
    }
    println!("run: exit 7, {}", line.to_string_lossy());
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let private = Server::private().await?;
    demonstrate(private.server()).await?;
    private.shutdown().await?;
    Ok(())
}
