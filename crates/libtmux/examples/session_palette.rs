//! Preview two status options and restore the previous session overrides.

use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use libtmux::Error;
use libtmux::blocking::{Server, Session};
use libtmux::options::ResolvedOption;

const PALETTE: [(&str, &str); 2] = [
    ("status-style", "bg=colour25,fg=colour255"),
    ("status-left", "#[bold] PALETTE "),
];

fn restore(
    session: &Session,
    name: &str,
    reading: Option<ResolvedOption>,
) -> Result<(), Error> {
    match reading {
        Some(ResolvedOption::Local(value)) => {
            session.set_typed_option(name, value)
        }
        Some(ResolvedOption::Inherited(_)) | None => session.unset_option(name),
    }
}

fn preview(session: &Session) -> Result<(), Box<dyn std::error::Error>> {
    let mut saved = Vec::new();
    for (name, _) in PALETTE {
        saved.push(session.effective_option(name)?);
    }

    let mut attempted = Vec::new();
    let applied = (|| {
        for ((name, value), previous) in PALETTE.into_iter().zip(saved) {
            // A failing set can already have changed the remote option.
            attempted.push((name, previous));
            session.set_typed_option(name, value)?;
        }
        Ok(())
    })();
    let input = if applied.is_ok() {
        eprintln!("Palette applied. Press Enter to restore.");
        io::stdin().read_line(&mut String::new())
    } else {
        Ok(0)
    };

    let mut restored = Ok(());
    for (name, reading) in attempted.into_iter().rev() {
        restored =
            Error::after_cleanup(restored, restore(session, name, reading));
    }

    Error::after_cleanup(applied, restored)?;
    input?;
    println!("Session palette restored");
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args_os().skip(1);
    let (Some(name), Some(socket), None) =
        (arguments.next(), arguments.next(), arguments.next())
    else {
        return Err(
            "pass a session name followed by its absolute socket path".into()
        );
    };
    if !Path::new(&socket).is_absolute() {
        return Err("the socket path must be absolute".into());
    }
    let server = Server::builder().socket_path(socket).build()?;
    let result = (|| {
        let session = server
            .session(name.as_bytes())?
            .ok_or("the named session does not exist on this socket")?;
        preview(&session)
    })();
    let closed = server.shutdown();
    result?;
    closed?;
    Ok(())
}
