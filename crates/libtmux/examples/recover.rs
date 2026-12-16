//! Tell the failures apart when something disappears under you.
//!
//! ```console
//! $ cargo run -p libtmux --example recover --features tokio
//! ```
//!
//! Close a window, refresh its handle and inspect the error. Then unlink
//! a shared window to see when the window itself still exists.

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use libtmux::tokio::{NewWindowOptions, Server};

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
        .try_with_session("home", async |home| {
            server
                .try_with_session("elsewhere", async |elsewhere| {
                    recover(&server, home, elsewhere).await
                })
                .await?;
            Ok::<_, Box<dyn std::error::Error>>(())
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
    result?;
    Ok(())
}

async fn recover(
    server: &Server,
    home: &libtmux::tokio::Session,
    elsewhere: &libtmux::tokio::Session,
) -> Result<(), Box<dyn std::error::Error>> {
    // A window killed out from under a handle. The handle still names it, and
    // the name is now the only thing left.
    let doomed = home.new_window(NewWindowOptions::new("doomed")).await?;
    let doomed_id = doomed.id().clone();
    // Kept deliberately: `kill` consumes the handle, and the point here is
    // what a handle that outlived its window answers.
    let stale = doomed.clone();
    doomed.kill().await?;

    match server.window_by_id(&doomed_id).await {
        Ok(Some(_)) => println!("  still there, which would be a bug"),
        Ok(None) => println!("  {doomed_id} is gone: look it up again or give up"),
        Err(error) if error.is_transient() => println!("  worth retrying: {error}"),
        Err(error) => return Err(error.into()),
    }

    // Refreshing a handle to it says the same thing in the form a caller
    // usually meets: an error whose kind is the decision.
    let refreshed = stale.refreshed().await;
    match refreshed {
        Ok(_) => println!("  refreshed a killed window, which would be a bug"),
        Err(error) => println!(
            "  refresh says gone={}, retryable={}",
            error.is_object_gone(),
            error.is_transient()
        ),
    }

    let shared = home.new_window(NewWindowOptions::new("shared")).await?;
    shared.link_to(elsewhere, Some(7)).await?;
    shared.link_to(elsewhere, Some(8)).await?;

    let links: Vec<_> = server
        .window_links()
        .await?
        .into_iter()
        .filter(|link| link.snapshot().window() == shared.key())
        .collect();
    println!("  {} is linked {} times", shared.id(), links.len());

    let withdrawn = links
        .into_iter()
        .find(|link| link.snapshot().session() == elsewhere.id() && link.snapshot().index() == 7)
        .ok_or("the destination has no link at index 7")?;
    let saved = withdrawn.clone();
    withdrawn.unlink().await?;
    println!("  withdrew {}", saved.snapshot().target());

    // The saved placement has gone while the window and its panes survive.
    match saved.unlink().await {
        Ok(()) => println!("  unlinked the same link twice, which would be a bug"),
        Err(error) => {
            println!("  second unlink says: {error}");
            println!("    debug:          {error:?}");
            println!("    is_object_gone: {}", error.is_object_gone());
            println!("    is_transient:   {}", error.is_transient());
        }
    }

    let remaining: Vec<_> = server
        .window_links()
        .await?
        .into_iter()
        .filter(|link| link.snapshot().window() == shared.key())
        .collect();
    println!(
        "  {} is linked {} times after unlink",
        shared.id(),
        remaining.len()
    );
    for link in remaining {
        println!(
            "    {} still links to {}",
            link.snapshot().target(),
            shared.id()
        );
    }

    let panes = shared.panes().await?;
    let pane_ids: Vec<_> = panes.iter().map(|pane| pane.id().to_string()).collect();
    println!("  panes in {}: {}", shared.id(), pane_ids.join(", "));

    Ok(())
}
