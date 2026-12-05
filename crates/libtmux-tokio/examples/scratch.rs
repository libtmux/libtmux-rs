//! Build a throwaway session, use it, and leave nothing behind.

use std::time::Duration;

use libtmux_tokio::{NewWindowOptions, PaneWait, Server, SplitDirection, SplitOptions};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let private = Server::private().await?;
    let server = private.server();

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

                let pane = window
                    .active_pane()
                    .await?
                    .ok_or("the window has no pane")?;
                println!("  typing into {}", pane.id());
                pane.send_line("printf 'hello from %s\\n' tmux").await?;

                if pane
                    .wait_for_text("hello from tmux", Duration::from_secs(5))
                    .await?
                    != PaneWait::Arrived
                {
                    return Err("the pane did not print the greeting".into());
                }

                let lines = pane.capture().await?;
                for line in lines.iter().filter(|line| !line.as_bytes().is_empty()) {
                    println!("  | {}", line.to_string_lossy());
                }

                Ok::<_, Box<dyn std::error::Error>>(lines.len())
            },
        )
        .await;

    let count = output?;
    private.shutdown().await?;
    println!("captured {count} lines");
    Ok(())
}
