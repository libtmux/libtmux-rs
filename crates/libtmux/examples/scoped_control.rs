//! Read two tmux IDs using one attached client.

use std::error::Error;

use libtmux::blocking::Server;
use libtmux::{Command, NewSession};

fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute socket path")?;
    let server = Server::builder().socket_path(socket).build()?;
    server.with_session(
        NewSession::new("build"),
        |anchor| -> Result<(), Box<dyn Error>> {
            let target = anchor.id().to_string();
            let build = anchor
                .active_window()?
                .ok_or("build session has no window")?
                .id()
                .to_string();
            server.with_routed_control(anchor.key(), |routed| -> Result<(), Box<dyn Error>> {
                for (field, expected) in [
                    ("#{session_id}", target.as_str()),
                    ("#{window_id}", build.as_str()),
                ] {
                    let result = routed.cmd(
                        Command::new("display-message")
                            .arg("-p")
                            .arg("-t")
                            .arg(&target)
                            .arg(field),
                    )?;
                    if let Some(error) = result.refusal_for("display-message") {
                        return Err(error.into());
                    }
                    assert_eq!(result.stdout_utf8()?.trim_end(), expected);
                }
                Ok(())
            })?;
            Ok(())
        },
    )?;
    server.shutdown()?;
    println!("read the build session over control");
    Ok(())
}
