//! Build a throwaway session, use it, and leave nothing behind.
//!
//! ```console
//! $ cargo run -p libtmux --example scratch --features tokio
//! ```

use std::time::Duration;

use libtmux::tokio::{NewWindowOptions, PaneWait, Server, SplitDirection, SplitOptions};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;

    // The scope kills the session whether the body succeeds or fails, so a
    // failure partway through does not leave a session behind.
    println!("server on {}", server.socket_path().display());

    let output = server
        .with_session(
            format!("libtmux-scratch-{}", std::process::id()),
            async |session| {
                println!("  session {} created", session.id());

                let window = session
                    .new_window(NewWindowOptions::new("work").command("sh"))
                    .await?;
                println!("  window {} running sh", window.id());

                window
                    .split(SplitOptions::new(SplitDirection::Below).command("sh"))
                    .await?;
                println!("  split it: {} panes", window.panes().await?.len());

                // A window always has an active pane, but saying so with a panic
                // would be a worse example than handling it.
                let Some(pane) = window.active_pane().await? else {
                    return Ok(0);
                };
                println!("  typing into {}", pane.id());
                pane.send_line("printf 'hello from tm''ux\\n'").await?;

                // tmux runs the shell asynchronously, so wait for the output
                // rather than sleeping and hoping. The outcome is checked because
                // a wait that reached its deadline still returns successfully.
                match pane
                    .wait_for_text("hello from tmux", Duration::from_secs(5))
                    .await?
                {
                    PaneWait::Arrived => println!("  the pane printed it"),
                    other => println!("  gave up: {other:?}"),
                }

                // region: capture
                let lines = pane.capture().await?;
                for line in lines.iter().filter(|line| !line.as_bytes().is_empty()) {
                    println!("  | {}", line.to_string_lossy());
                }
                // endregion

                Ok::<_, Box<dyn std::error::Error>>(lines.len())
            },
        )
        .await?;

    println!("captured {output} lines, then the scope killed the session");

    server.shutdown().await?;
    Ok(())
}
