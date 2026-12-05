//! Run several jobs in panes and wait for all of them, without polling.
//!
//! ```console
//! $ cargo run --example orchestrate
//! ```
//!
//! The shape most orchestration wants: start work in more than one pane, find
//! out when each finishes, and collect what it produced. The waiting is the
//! part that is easy to get wrong, so it is the part this shows.
//!
//! Each job ends with `tmux wait-for -S <channel>`, and this waits on that
//! channel. Nothing polls and nothing sleeps: tmux releases the wait when the
//! job signals it. A job that finishes before the wait starts is fine, because
//! tmux keeps the signal -- which is what makes this safe to write in the
//! obvious order rather than having to start every watcher first.
//!
//! The alternative, capturing a pane in a loop until its output looks done,
//! costs a command per attempt and cannot tell "still running" from "finished
//! and printed nothing".

use std::time::Duration;

use libtmux_tokio::{ChannelWait, NewWindow, Server};

/// What to run, and the name it answers to.
const JOBS: [(&str, &str); 3] = [
    ("build", "printf 'built 3 targets\\n'"),
    ("test", "printf '12 passed\\n'"),
    ("lint", "printf 'no findings\\n'"),
];

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    let tmux = server
        .resolved_tmux_executable()
        .ok_or("tmux was not found on PATH")?;
    println!("server on {}", server.socket_path().display());

    // The scope kills the session whether the body succeeds or fails, so a
    // job that misbehaves does not leave a session behind.
    let finished = server
        .with_session(
            format!("libtmux-jobs-{}", std::process::id()),
            async |session| {
                let mut channels = Vec::new();

                for (name, work) in JOBS {
                    // A channel name must be unique across the server.
                    let channel =
                        format!("libtmux-done-{}-{name}", std::process::id());

                    // In the pane, `wait-for -S` finds its server in `$TMUX`.
                    // Use `;` so a failed job still signals completion. Give
                    // the pane the executable because its PATH may differ.
                    let script = format!(
                        r#"{work}; "$JOB_TMUX" wait-for -S "$JOB_CHANNEL""#
                    );
                    // A quick job can exit before its window can be queried.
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
                        // A deadline is an outcome. Report it and keep
                        // collecting the other jobs.
                        _ => println!("  {name} did not finish in time"),
                    }
                }

                // Name the error type that the scope can return.
                Ok::<_, libtmux_tokio::Error>(finished)
            },
        )
        .await?;

    println!("{finished} of {} jobs finished", JOBS.len());

    server.shutdown().await?;
    Ok(())
}
