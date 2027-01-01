use std::ffi::OsStr;

use libtmux_core::supervision::{ProgramPane, ProgramSight};
use libtmux_core::{CreatedWindow, OrdinaryPaneObservation};

use super::Server;
use crate::tokio::internal::operation;
use crate::tokio::internal::time::Instant;
use crate::tokio::{Error, ObjectKind, PaneId};

/// How many times tmux is asked what a pane holds before the read fails.
///
/// tmux 3.7 and newer give up on a format 100 ms after they began it, which a
/// loaded machine can cause, and send the part they have.
const LOOKS: u8 = 3;

/// How many times tmux is asked to remove a pane that still holds its program.
const REMOVALS: u8 = 3;

impl Server {
    /// Look at an owned program's pane, and refuse one that holds something else.
    pub(in crate::tokio) async fn observe_program(
        &self,
        pane: &PaneId,
    ) -> Result<(OrdinaryPaneObservation, ProgramSight), Error> {
        self.observe_program_until(pane, self.core.operation_deadline())
            .await
    }

    pub(in crate::tokio) async fn observe_program_until(
        &self,
        pane: &PaneId,
        deadline: Option<Instant>,
    ) -> Result<(OrdinaryPaneObservation, ProgramSight), Error> {
        let mut looks = LOOKS;
        loop {
            let nonce = operation::nonce()?;
            let probe = ProgramPane::new(pane).probe(nonce);
            looks -= 1;
            return match self.probe_pane_until(probe, deadline).await {
                Err(Error::CoreOperation { source })
                    if looks > 0 && matches!(*source, libtmux_core::Error::InvalidKey) =>
                {
                    continue;
                }
                Err(error @ Error::CoreOperation { .. }) if error.is_object_gone() => {
                    Err(Error::from_object_gone(ObjectKind::Pane, pane.to_string()))
                }
                Err(error) => Err(error),
                Ok(observed) => match ProgramSight::of(&observed) {
                    Some(program) => Ok((observed, program)),
                    None => Err(Error::from_object_gone(
                        ObjectKind::Program,
                        pane.to_string(),
                    )),
                },
            };
        }
    }

    /// Remove a program's pane, and leave one that holds something else.
    ///
    /// tmux finds the pane by its ID, wherever it was moved, and removes the
    /// window and the session with it when nothing else is left in them.
    pub(in crate::tokio) async fn remove_program(
        &self,
        window: &CreatedWindow,
    ) -> Result<(), Error> {
        let pane = window.pane().id();
        let server = self.bound_to(window.generation())?;
        let mut attempts = REMOVALS;
        loop {
            let remove = ProgramPane::new(&pane).remove();
            let result = match server.core.execute_guarded(remove).await {
                // Another daemon answers, so the pane ended with the one that had it.
                Err(error) if error.is_object_gone() => return Ok(()),
                result => result?,
            };
            if result.success() {
                return Ok(());
            }
            // The refusal does not say why, and only a pane without the program may stay.
            match server.observe_program(&pane).await {
                Err(error) if error.is_object_gone() => return Ok(()),
                Err(error) => return Err(error),
                Ok(_) if attempts > 1 => attempts -= 1,
                Ok(_) => {
                    let pane = Some(OsStr::new(pane.as_ref()));
                    return Err(Error::from_refused_result("kill-pane", &result, pane));
                }
            }
        }
    }
}
