//! Arrange two panes side by side with a named tmux layout.

use std::error::Error;
use std::time::Duration;

use libtmux_tokio::{Layout, NewSession, Server, SplitDirection, SplitPane};

async fn demonstrate(server: &Server) -> Result<(), Box<dyn Error>> {
    let receipt = server
        .new_session(NewSession::new("work").size(100, 30).command("cat"))
        .await?;
    let session = server.inspect_session(&receipt).await?;
    let mut window = session
        .active_window()
        .await?
        .ok_or("the session has no window")?;
    window
        .split(SplitPane::new(SplitDirection::Below).command("cat"))
        .await?;

    window.select_layout(Layout::EvenHorizontal).await?;

    let mut panes = window.panes().await?;
    panes.sort_by_key(libtmux_tokio::Pane::left);
    let [left, right] = panes.as_slice() else {
        return Err("expected two panes".into());
    };
    if left.left() != 0
        || right.left() <= 0
        || left.height() != window.height()
        || right.height() != window.height()
        || left.width().abs_diff(right.width()) > 1
    {
        return Err("the panes are not side by side at equal widths".into());
    }
    println!("layout: two side-by-side panes");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let private = Server::private().await?;
    tokio::time::timeout(Duration::from_secs(10), demonstrate(private.server())).await??;
    private.shutdown().await?;
    Ok(())
}
