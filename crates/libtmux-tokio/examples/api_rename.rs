//! Rename a window and look it up by its new name.

use std::error::Error;
use std::time::Duration;

use libtmux_tokio::{NewSession, Server};

async fn demonstrate(server: &Server) -> Result<(), Box<dyn Error>> {
    let receipt = server
        .new_session(
            NewSession::new("work")
                .window_name("staging")
                .command("cat"),
        )
        .await?;
    let session = server.inspect_session(&receipt).await?;
    let mut window = session
        .window(b"staging")
        .await?
        .ok_or("staging window is missing")?;
    let id = window.id().clone();

    window.rename("review").await?;

    let renamed = session
        .window(b"review")
        .await?
        .ok_or("review window is missing")?;
    if renamed.id() != &id || session.window(b"staging").await?.is_some() {
        return Err("the rename did not preserve the window's identity".into());
    }
    println!(
        "rename: staging became {}",
        renamed.name().to_string_lossy()
    );
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let private = Server::private().await?;
    tokio::time::timeout(Duration::from_secs(10), demonstrate(private.server())).await??;
    private.shutdown().await?;
    Ok(())
}
