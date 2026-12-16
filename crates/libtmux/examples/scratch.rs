//! Build a throwaway session, use it, and leave nothing behind.
//!
//! ```console
//! $ cargo run -p libtmux --example scratch --features tokio
//! ```

use std::time::Duration;

use libtmux::tokio::{NewWindowOptions, PaneWait, Server, SplitDirection, SplitOptions};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (wait, captured) = Server::with_temporary(async |server| {
        println!("server on {}", server.socket_path().display());

        server
            .with_session("scratch", async |session| {
                println!("  session {} created", session.id());

                let window = session
                    .new_window(NewWindowOptions::new("work").command("sh"))
                    .await?;
                println!("  window {} running sh", window.id());

                let pane = window
                    .split(SplitOptions::new(SplitDirection::Below).command("sh"))
                    .await?;
                println!("  split it: {} panes", window.panes().await?.len());

                println!("  typing into {}", pane.id());
                pane.send_line("printf 'hello from tm''ux\\n'").await?;

                // A wait can reach its deadline without returning an error.
                let wait = pane
                    .wait_for_text("hello from tmux", Duration::from_secs(5))
                    .await?;
                if wait != PaneWait::Arrived {
                    return Ok((wait, 0));
                }
                println!("  the pane printed it");

                let lines = pane.capture().await?;
                for line in lines.iter().filter(|line| !line.is_empty()) {
                    println!("  | {}", line.display_lossy());
                }

                Ok((wait, lines.len()))
            })
            .await
    })
    .await?;

    if wait != PaneWait::Arrived {
        return Err(format!("waiting for pane output: {wait:?}").into());
    }
    println!("captured {captured} lines, then the scope killed the session");
    Ok(())
}
