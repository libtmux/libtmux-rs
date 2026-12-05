//! Read a workspace, see what it would do, build it, and read it back.
//!
//! The command does all of this for a file; a program does it with the
//! library when the workspace is data it made itself. It selects the normal
//! configured endpoint and kills only the session it creates.
//!
//! ```console
//! $ cargo run --example build
//! ```

use libtmux_tokio::plan::Planner;
use libtmux_tokio::{Error, Server};
use tmux_workspace::{Workspace, WorkspaceBuilder, freeze};

const WORKSPACE: &str = "
session_name: api
windows:
  - window_name: editor
    layout: even-horizontal
    panes:
      - echo editing
      - echo tests
  - window_name: logs
    panes:
      - echo tailing
";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut workspace = Workspace::from_yaml(WORKSPACE)?;
    workspace.session_name = format!("workspace-example-{}", std::process::id());
    let server = Server::new()?;
    let builder = WorkspaceBuilder::new(&server);

    let plan = builder.plan(&workspace);
    println!("{} steps", plan.len());
    for invocation in plan.preview_with(Planner::Marked)? {
        println!(
            "  {:?} {:?}",
            invocation.step().indices(),
            invocation.reason()
        );
        for operation in invocation.operations() {
            match operation.summary() {
                Some(command) => println!("    {command}"),
                None => println!("    {}", operation.kind().name()),
            }
            for dependency in operation.dependencies() {
                println!(
                    "      uses {:?} {:?} from step {}",
                    dependency.part(),
                    dependency.scope(),
                    dependency.source_step()
                );
            }
        }
    }

    let session = builder.build_or_cleanup(&workspace).await?;
    let observed = async {
        for window in session.windows().await? {
            let panes = window.panes().await?.len();
            let noun = if panes == 1 { "pane" } else { "panes" };
            println!("built {}: {panes} {noun}", window.name().to_string_lossy());
        }
        println!("{}", freeze(&session).await?.to_yaml());
        Ok::<_, Error>(())
    }
    .await;
    let observed = Error::after_cleanup(observed, session.kill().await);
    Error::after_cleanup(observed, server.shutdown().await)?;
    Ok(())
}
