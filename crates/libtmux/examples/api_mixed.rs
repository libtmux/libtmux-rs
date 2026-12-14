//! Create a session synchronously and capture its first pane with Tokio.

use std::io::{self, Write};
use std::time::Duration;

use libtmux::tokio::{PaneWait, Server};
use libtmux::{
    CreatedSession, Error, NewSession, Server as BlockingServer, ServerConfig, SessionOutcome,
};
use tokio::runtime::Builder;

enum CaptureOutcome {
    PaneAbsent,
    NotReady(PaneWait),
    Captured(Vec<u8>),
}

async fn capture(server: &Server, receipt: &CreatedSession) -> Result<CaptureOutcome, Error> {
    let Some(pane) = server.pane_by_key(receipt.pane()).await? else {
        return Ok(CaptureOutcome::PaneAbsent);
    };
    let readiness = pane
        .wait_for_text("mixed runtime", Duration::from_secs(5))
        .await?;
    if readiness != PaneWait::Arrived {
        return Ok(CaptureOutcome::NotReady(readiness));
    }
    Ok(CaptureOutcome::Captured(
        server.capture(receipt.pane()).await?,
    ))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let guard = BlockingServer::temporary()?;
    let blocking = guard.server();
    let service = ServerConfig::at(blocking.socket_path()).tokio()?;
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let request = NewSession::new("work")
        .size(40, 1)
        .command("printf 'mixed runtime'; exec cat");
    let captured = match blocking.find_or_create_session(request) {
        Ok(SessionOutcome::Created(receipt)) => {
            let captured = runtime
                .block_on(capture(&service, &receipt))
                .map_err(|error| error.after_creation(receipt.clone()));
            let cleanup = blocking
                .kill_created_session(&receipt)
                .map_err(|error| error.after_creation(receipt.clone()));
            Error::after_cleanup(captured, cleanup)
        }
        Ok(SessionOutcome::Reused(session_key)) => runtime.block_on(async {
            let Some(session) = service.session_by_key(&session_key).await? else {
                return Ok(CaptureOutcome::PaneAbsent);
            };
            let Some(pane) = session.panes().await?.pop() else {
                return Ok(CaptureOutcome::PaneAbsent);
            };
            let readiness = pane
                .wait_for_text("mixed runtime", Duration::from_secs(5))
                .await?;
            if readiness != PaneWait::Arrived {
                return Ok(CaptureOutcome::NotReady(readiness));
            }
            Ok(CaptureOutcome::Captured(service.capture(pane.key()).await?))
        }),
        Err(error) => {
            let cleanup = error.creation_receipt().map_or(Ok(()), |receipt| {
                blocking
                    .kill_created_session(receipt)
                    .map_err(|cleanup| cleanup.after_creation(receipt.clone()))
            });
            Error::after_cleanup(Err(error), cleanup)
        }
    };
    let captured = Error::after_cleanup(captured, runtime.block_on(service.shutdown()));
    let result = match (captured, guard.shutdown()) {
        (Ok(outcome), Ok(())) => outcome,
        (Err(error), Ok(())) => return Err(error.into()),
        (Ok(_), Err(error)) => return Err(error.into()),
        (Err(error), Err(shutdown)) => {
            return Err(format!("{error}; temporary server shutdown failed: {shutdown}").into());
        }
    };
    match result {
        CaptureOutcome::Captured(bytes) => {
            io::stdout().lock().write_all(&bytes)?;
            Ok(())
        }
        CaptureOutcome::PaneAbsent => Err("the created pane is gone".into()),
        CaptureOutcome::NotReady(readiness) => {
            Err(format!("pane readiness returned {readiness:?}").into())
        }
    }
}
