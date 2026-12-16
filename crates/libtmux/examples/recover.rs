//! Tell the failures apart when something disappears under you.
//!
//! ```console
//! $ cargo run -p libtmux --example recover --features tokio
//! ```
//!
//! Close a window, refresh its handle and inspect the error. Then unlink
//! a shared window to see when the window itself still exists.

use libtmux::tokio::{NewWindowOptions, Server};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    Server::try_with_temporary(async |server| -> Result<(), Box<dyn std::error::Error>> {
        println!("server on {}", server.socket_path().display());
        server
            .try_with_session(
                "home",
                async |home| -> Result<(), Box<dyn std::error::Error>> {
                    server
                        .try_with_session("elsewhere", async |elsewhere| {
                            recover(server, home, elsewhere).await
                        })
                        .await?;
                    Ok(())
                },
            )
            .await?;
        Ok(())
    })
    .await?;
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
