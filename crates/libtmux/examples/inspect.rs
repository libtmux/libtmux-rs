//! Report what a tmux server is running.
//!
//! ```console
//! $ cargo build -p libtmux --example inspect --features tokio
//! ```
//!
//! This workspace runs Cargo examples in a sandbox. Run the binary directly
//! from the workspace root to read the default server or the one named by
//! `$TMUX` in a pane.
//!
//! ```console
//! $ target/debug/examples/inspect
//! ```

use std::fmt;

use libtmux::tokio::{Error, ErrorKind, Server, TmuxText};

#[path = "common/arena.rs"]
mod arena;

struct OptionalText<'a>(Option<&'a TmuxText>);

impl fmt::Display for OptionalText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(value) => value.display_lossy().fmt(formatter),
            None => formatter.write_str("-"),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Some(loan) = arena::Loan::from_env("rust-inspect")? {
        return loan.run(inspect).await;
    }

    let server = Server::from_env().or_else(|_| Server::new())?;
    let inspected = match inspect(&server).await {
        Err(error) if error.kind() == ErrorKind::ServerGone => {
            println!("no tmux server at {}", server.socket_path().display());
            Ok(())
        }
        result => result,
    };
    Error::after_cleanup(inspected, server.shutdown().await)?;
    Ok(())
}

async fn inspect(server: &Server) -> Result<(), Error> {
    // One generation probe and three listings, regardless of object count.
    for branch in server.hierarchy().await? {
        let session = &branch.session;
        println!(
            "{session} {} ({} windows{})",
            session.name().display_lossy(),
            session.window_count(),
            if session.is_attached() {
                ", attached"
            } else {
                ""
            },
        );

        for built in &branch.windows {
            let window = &built.window;
            println!(
                "  {window} {}{}",
                window.name().display_lossy(),
                if window.is_active() { " *" } else { "" },
            );

            for pane in &built.panes {
                println!(
                    "    {pane} {} in {}",
                    OptionalText(pane.current_command()),
                    OptionalText(pane.current_path()),
                );
            }
        }
    }

    Ok(())
}
