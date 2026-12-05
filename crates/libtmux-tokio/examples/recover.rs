//! Tell the failures apart when something disappears under you.
//!
//! ```console
//! $ cargo run --example recover
//! ```
//!
//! Panes and windows go away while a program is holding them: somebody types
//! `exit`, a build script kills a pane, a session is torn down. The question a
//! caller has to answer is not "did this fail" but "is this worth trying
//! again", and the answers look alike until you ask.
//!
//! This makes each failure happen rather than describing it, because the arms
//! that matter are the ones a healthy server never reaches.

use libtmux_tokio::{NewWindowOptions, Server};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let private = Server::private().await?;
    let server = private.server();
    println!("server on {}", server.socket_path().display());

    let pid = std::process::id();
    let outcome = server
        .with_session(format!("libtmux-home-{pid}"), async |home| {
            server
                .with_session(format!("libtmux-elsewhere-{pid}"), async |elsewhere| {
                    recover(server, home, elsewhere).await
                })
                .await?;
            Ok::<_, Box<dyn std::error::Error>>(())
        })
        .await;

    outcome?;
    private.shutdown().await?;
    Ok(())
}

async fn recover(
    server: &Server,
    home: &libtmux_tokio::Session,
    elsewhere: &libtmux_tokio::Session,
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

    // A link is not an object, and this is the distinction that costs people.
    // One window, linked into two sessions: dropping one link leaves the
    // window running in the other, so "the link is gone" must not read as
    // "the window is gone" or a caller discards a handle that still works.
    let shared = home.new_window(NewWindowOptions::new("shared")).await?;
    shared.link_to(elsewhere, None).await?;

    let links = server.windows().await?;
    let count = links.iter().filter(|w| w.id() == shared.id()).count();
    println!("  {} is linked {count} times", shared.id());

    let from_home = elsewhere
        .windows()
        .await?
        .into_iter()
        .find(|w| w.id() == shared.id())
        .ok_or("the shared window is linked here")?;
    // Kept deliberately: `unlink` consumes the handle, and the second attempt
    // is the one with something to say.
    let same_link = from_home.clone();
    from_home.link().unlink().await?;

    // Unlinking the same link twice: the second attempt fails, and what it
    // says decides whether the caller should stop. The window is still
    // running under the other session's link, so an error that read as "gone"
    // here would tell a caller to discard a handle that still works.
    match same_link.link().unlink().await {
        Ok(()) => println!("  unlinked the same link twice, which would be a bug"),
        Err(error) => {
            println!("  second unlink says: {error}");
            println!("    debug:          {error:?}");
            println!("    is_object_gone: {}", error.is_object_gone());
            println!("    is_transient:   {}", error.is_transient());
        }
    }

    let alive = server.window_by_id(shared.id()).await?.is_some();
    println!("  and the window is still alive: {alive}");

    Ok(())
}
