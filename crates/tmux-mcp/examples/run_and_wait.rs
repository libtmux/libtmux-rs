//! The two things an agent asks a terminal most: run this and tell me whether
//! it worked, and tell me when that server says it is ready.
//!
//! Each call goes through the same tool an MCP client calls, with arguments
//! built from JSON as the protocol delivers them. The program uses the normal
//! configured endpoint and kills only its own scoped session.
//!
//! Requires tmux 3.7 or newer for control acquisition.
//!
//! ```console
//! $ cargo run --example run_and_wait
//! ```

use libtmux_tokio::{NewSession, Server};
use rmcp::handler::server::wrapper::Parameters;
use serde_json::json;
use tmux_mcp::{Reporter, Selection, TmuxTools};
use tokio_util::sync::CancellationToken;

fn args<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
) -> serde_json::Result<Parameters<T>> {
    serde_json::from_value(value).map(Parameters)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    server
        .with_session(
            NewSession::new(format!("mcp-run-and-wait-{}", std::process::id()))
                .command("exec /bin/sh"),
            async |session| {
                let tools = TmuxTools::builder(server.clone())
                    .selection(Selection::parse(
                        Some("inspect,manage,execute"),
                        None,
                        None,
                    )?)
                    .build();

                let pane = session
                    .panes()
                    .await?
                    .into_iter()
                    .next()
                    .ok_or("session has no pane")?
                    .id()
                    .to_string();

                // A real exit status, not a guess from the text on screen.
                let request = args(json!({
                    "pane": pane,
                    "command": "ls /no/such/path",
                    "seconds": 10,
                }))?;
                let run = tools
                    .run_command(
                        request,
                        CancellationToken::new(),
                        Reporter::none(),
                    )
                    .await?
                    .0;
                let output = run.output.trim();
                println!("ls exited {:?}: {output}", run.exit_status);

                // Start a job that reports readiness, then wait for its line.
                tools
                    .send_keys(args(json!({
                        "pane": pane,
                        "text": "(sleep 1; echo server is ready) &",
                        "enter": true
                    }))?)
                    .await?;
                let request = args(json!({
                    "pane": pane,
                    "patterns": ["server is ready"],
                    "seconds": 10,
                }))?;
                let wait = tools
                    .wait_for_text(
                        request,
                        CancellationToken::new(),
                        Reporter::none(),
                    )
                    .await?
                    .0;
                let pattern = wait.matched_pattern;
                println!("waited: {:?} on {pattern:?}", wait.outcome);

                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
