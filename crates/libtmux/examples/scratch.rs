//! Build a throwaway session, use it, and leave nothing behind.
//!
//! ```console
//! $ cargo run -p libtmux --example scratch --features tokio
//! ```

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use libtmux::tokio::{NewWindowOptions, PaneWait, Server, SplitDirection, SplitOptions};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Use a private socket so this program leaves your tmux sessions alone.
    let root = std::env::var_os("TMUX_TMPDIR")
        .filter(|path| !path.is_empty())
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(root)?;
    let server = Server::builder()
        .socket_path(directory.path().join("tmux.sock"))
        .config_file("/dev/null")
        .default_timeout(Duration::from_secs(5))
        .build()?;

    println!("server on {}", server.socket_path().display());

    let result = server
        .try_with_session("scratch", async |session| {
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
                .ok_or("window has no active pane")?;
            println!("  typing into {}", pane.id());
            pane.send_line("printf 'hello from tm''ux\\n'").await?;

            // A wait can reach its deadline without returning an error.
            match pane
                .wait_for_text("hello from tmux", Duration::from_secs(5))
                .await?
            {
                PaneWait::Arrived => println!("  the pane printed it"),
                other => return Err(format!("waiting for pane output: {other:?}").into()),
            }

            let lines = pane.capture().await?;
            for line in lines.iter().filter(|line| !line.as_bytes().is_empty()) {
                println!("  | {}", line.to_string_lossy());
            }

            Ok::<_, Box<dyn std::error::Error>>(lines.len())
        })
        .await;

    // Close the client even if the session or its cleanup failed.
    let closed = server.shutdown().await;
    if result.is_err() || closed.is_err() {
        let path = directory.keep();
        eprintln!("left the temporary directory at {}", path.display());
    } else {
        directory.close()?;
    }
    if let (Err(operation), Err(close)) = (&result, &closed) {
        return Err(format!("{operation}. Could not close the client: {close}").into());
    }
    closed?;
    let output = result?;
    println!("captured {output} lines, then the scope killed the session");
    Ok(())
}
