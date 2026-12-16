//! Run several jobs in panes and wait for all of them, without polling.
//!
//! ```console
//! $ cargo run -p libtmux --example orchestrate --features tokio
//! ```
//!
//! Each job signals its own channel with `tmux wait-for -S`. tmux keeps
//! the signal if the job finishes before the client starts waiting.

use std::time::Duration;

use libtmux::tokio::{ChannelWait, NewWindow, Server};

/// What to run, and the name it answers to.
const JOBS: [(&str, &str); 3] = [
    ("build", "printf 'built 3 targets\\n'"),
    ("test", "printf '12 passed\\n'"),
    ("lint", "printf 'no findings\\n'"),
];

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let finished = Server::try_with_temporary(
        async |server| -> Result<usize, Box<dyn std::error::Error>> {
            let tmux = server
                .resolved_tmux_executable()
                .ok_or("tmux was not found on PATH")?;
            println!("server on {}", server.socket_path().display());

            let finished = server
                .with_session("jobs", async |session| {
                    let mut channels = Vec::new();

                    for (name, work) in JOBS {
                        let channel = format!("done-{name}");
                        // Signal completion even if the job fails. Use the same
                        // tmux binary regardless of the PATH inside the pane.
                        let script = format!(r#"{work}; "$JOB_TMUX" wait-for -S "$JOB_CHANNEL""#);
                        // A quick job can exit before a second command inspects its window.
                        let created = server
                            .new_window(
                                session.key(),
                                NewWindow::new(name)
                                    .command(script)
                                    .environment("JOB_TMUX", tmux.as_os_str())
                                    .environment("JOB_CHANNEL", &channel),
                            )
                            .await?;

                        println!("  {name} started in window {}", created.window());
                        channels.push((name, channel));
                    }

                    // Every job is running by now. Waiting for them in order costs
                    // nothing extra: the last one to finish sets the total, and the
                    // ones that finished already have their signals waiting.
                    let mut finished = 0;
                    for (name, channel) in channels {
                        match server
                            .wait_for_channel(&channel, Duration::from_secs(10))
                            .await?
                        {
                            ChannelWait::Signalled => {
                                println!("  {name} finished");
                                finished += 1;
                            }
                            // Report a slow job and keep checking the others.
                            _ => println!("  {name} did not finish in time"),
                        }
                    }

                    Ok(finished)
                })
                .await?;
            Ok(finished)
        },
    )
    .await?;

    println!("{finished} of {} jobs finished", JOBS.len());
    Ok(())
}
