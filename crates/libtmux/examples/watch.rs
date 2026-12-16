//! React to what a tmux server does, as it does it.
//!
//! ```console
//! $ cargo run -p libtmux --example watch --features tokio,control-mode
//! ```
//!
//! A control connection carries both commands and notifications from tmux.
//! On a daemon older than tmux 3.7 the example prints the version requirement.

#![expect(clippy::print_stdout, reason = "an example")]

use std::time::Duration;

use libtmux::tokio::control::{ControlMode, Event};
use libtmux::tokio::{Command, ErrorKind, Server, since};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;

    let name = format!("libtmux-watch-{}", std::process::id());
    server
        .try_with_session(name, async |session| watch(&server, session).await)
        .await?;
    server.shutdown().await?;
    Ok(())
}

async fn watch(
    server: &Server,
    session: &libtmux::tokio::Session,
) -> Result<(), Box<dyn std::error::Error>> {
    let control = match ControlMode::attach(server, session.id()).await {
        Ok(control) => control,
        Err(error)
            if error.kind() == ErrorKind::UnsupportedVersion
                && error.minimum_version() == Some(&since::CONTROL_ACQUISITION) =>
        {
            println!("{error}");
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    let (commands, mut events) = control.split();
    println!("one connection to {}", server.socket_path().display());

    let observe = async {
        let mut seen = 0;
        while let Some(event) = events.next_event().await {
            match event? {
                Event::WindowAdded { window } => println!("  <- window {window} appeared"),
                Event::WindowRenamed { window, name } => {
                    println!("  <- window {window} is now {}", name.to_string_lossy());
                }
                Event::Exit { .. } => break,
                _ => continue,
            }
            seen += 1;
            if seen == 2 {
                return Ok::<_, Box<dyn std::error::Error>>(seen);
            }
        }
        Err("control stream ended before both window events".into())
    };
    let change = async {
        let create = Command::new("new-window")
            .arg("-d")
            .arg("-t")
            .arg(format!("{}:", session.id()))
            .arg("-n")
            .arg("built");
        let rename = Command::new("rename-window")
            .arg("-t")
            .arg(format!("{}:=built", session.id()))
            .arg("renamed");
        for (name, command) in [("new-window", create), ("rename-window", rename)] {
            println!("  -> {name}");
            if !commands.send(command).await?.succeeded() {
                return Err::<(), Box<dyn std::error::Error>>(
                    format!("tmux refused {name}").into(),
                );
            }
        }
        Ok(())
    };
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(observe, change)
    })
    .await
    .map_err(Box::<dyn std::error::Error>::from)
    .and_then(|result| result);
    drop(commands);
    match (outcome, events.shutdown().await) {
        (Ok((seen, ())), Ok(())) => {
            println!(
                "{seen} events arrived while those commands were being sent, on the same socket"
            );
            Ok(())
        }
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error.into()),
        (Err(error), Err(cleanup)) => {
            Err(format!("{error}. Control shutdown also failed: {cleanup}").into())
        }
    }
}
