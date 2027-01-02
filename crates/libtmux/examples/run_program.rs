//! Run a program in a window of its own and read how it ended.
//! `Session::run_program` needs tmux 3.6 or newer; `README.md` shows the refusal below it.

use std::error::Error;
use std::time::Duration;

use libtmux::{NewSession, PaneExit, PaneProgram, Server};

fn main() -> Result<(), Box<dyn Error>> {
    // `sh` gets both arguments as written. No other shell reads them.
    let check = PaneProgram::new("sh")?.args(["-c", "echo checking; sleep 1; exit 3"]);
    let (report, windows) = Server::with_temporary(|server| {
        server.with_session(NewSession::new("run-program"), |session| {
            let report = session.run_program(check, Duration::from_secs(30))?;
            Ok((report, session.windows()?.len()))
        })
    })?;

    let PaneExit::Exited(status) = report.exit() else {
        return Err(format!("the program did not exit: {:?}", report.exit()).into());
    };
    let printed = report
        .output()
        .lines()
        .last()
        .ok_or("the program printed nothing")?;
    println!(
        "program exited with status {status} after printing: {}",
        printed.display_lossy()
    );
    println!("windows left in the session: {windows}");
    Ok(())
}
