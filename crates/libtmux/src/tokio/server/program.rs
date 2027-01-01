use std::ffi::OsStr;

use libtmux_core::supervision::{ProgramHold, ProgramPane, ProgramSight};
use libtmux_core::{CreationNonce, OrdinaryPaneObservation, ServerGeneration};

use super::Server;
use crate::tokio::internal::time::Instant;
use crate::tokio::internal::{listing, operation};
use crate::tokio::{Error, ObjectKind, PaneId};

impl Server {
    /// How many times tmux is asked for something before a cut-off answer counts.
    ///
    /// tmux 3.7 and newer give up on a format 100 ms after they began it, which a
    /// loaded machine can cause, and go on with the part they have. Each such
    /// answer has taken that long already, so the next look follows at once.
    pub(in crate::tokio) const LOOKS: u8 = 10;

    /// Whether tmux can have given up on a guard or an answer, and nothing was done.
    pub(in crate::tokio) fn is_cut_off(error: &Error) -> bool {
        use libtmux_core::Error::{FramedRead, InvalidKey};

        match error {
            // A probe that is cut off at its start answers nothing at all.
            Error::CoreOperation { source } => matches!(**source, InvalidKey | FramedRead),
            Error::DecodeListing { .. } => true,
            _ => false,
        }
    }

    /// Look at an owned program's pane, and refuse one that is not known to hold it.
    pub(in crate::tokio) async fn observe_program(
        &self,
        pane: ProgramPane<'_>,
    ) -> Result<(OrdinaryPaneObservation, ProgramSight), Error> {
        self.observe_program_until(pane, self.core.operation_deadline())
            .await
    }

    pub(in crate::tokio) async fn observe_program_until(
        &self,
        pane: ProgramPane<'_>,
        deadline: Option<Instant>,
    ) -> Result<(OrdinaryPaneObservation, ProgramSight), Error> {
        match self.look_at_program(pane, deadline).await? {
            (observed, ProgramHold::Program(program)) => Ok((observed, program)),
            _ => Err(Error::from_object_gone(
                ObjectKind::Program,
                pane.id().to_string(),
            )),
        }
    }

    /// Ask tmux what an owned program's pane holds, and repair the record that tells it.
    pub(in crate::tokio) async fn program_hold(
        &self,
        pane: ProgramPane<'_>,
    ) -> Result<ProgramHold, Error> {
        let deadline = self.core.operation_deadline();
        let mut looks = Self::LOOKS;
        loop {
            looks -= 1;
            match self.look_at_program(pane, deadline).await? {
                (_, ProgramHold::Unrecorded) if looks > 0 => {
                    // The next look says whether it helped.
                    match self.cmd(pane.restore_record()).await {
                        Err(error) if !Self::is_cut_off(&error) => return Err(error),
                        _ => {}
                    }
                }
                (_, hold) => return Ok(hold),
            }
        }
    }

    async fn look_at_program(
        &self,
        pane: ProgramPane<'_>,
        deadline: Option<Instant>,
    ) -> Result<(OrdinaryPaneObservation, ProgramHold), Error> {
        let mut looks = Self::LOOKS;
        loop {
            let nonce = operation::nonce()?;
            let probe = pane.probe(nonce);
            looks -= 1;
            return match self.probe_pane_until(probe, deadline).await {
                Err(error) if looks > 0 && Self::is_cut_off(&error) => continue,
                Err(error @ Error::CoreOperation { .. }) if error.is_object_gone() => Err(
                    Error::from_object_gone(ObjectKind::Pane, pane.id().to_string()),
                ),
                Err(error) => Err(error),
                Ok(observed) => match ProgramHold::of(&observed) {
                    Some(hold) => Ok((observed, hold)),
                    None => Err(libtmux_core::Error::InvalidKey.into()),
                },
            };
        }
    }

    /// Have the pane's output read and discarded, unless a pipe takes it already.
    pub(in crate::tokio) async fn drain_program(&self, pane: ProgramPane<'_>) -> Result<(), Error> {
        listing::mutate(&self.core, "pipe-pane", pane.drain()).await
    }

    /// Whether the mark the placeholder left is still the oldest row of the pane.
    pub(in crate::tokio) async fn program_is_marked(
        &self,
        pane: ProgramPane<'_>,
    ) -> Result<bool, Error> {
        let result = self.core.execute_guarded(pane.oldest_row()).await?;
        Ok(ProgramPane::is_marked(result.stdout()))
    }

    /// Remove a program's pane, and leave one that holds something else.
    ///
    /// A pane that may still hold the program is an error when it stays.
    ///
    /// tmux finds the pane by its ID, wherever it was moved, and removes the
    /// window and the session with it when nothing else is left in them.
    pub(in crate::tokio) async fn remove_program(
        &self,
        pane: ProgramPane<'_>,
        generation: ServerGeneration,
    ) -> Result<(), Error> {
        let server = self.bound_to(generation)?;
        let mut attempts = Self::LOOKS;
        loop {
            attempts -= 1;
            let result = match server.core.execute_guarded(pane.remove()).await {
                // Another daemon answers, so the pane ended with the one that had it.
                Err(error) if error.is_object_gone() => return Ok(()),
                Err(error) if attempts > 0 && Self::is_cut_off(&error) => continue,
                result => result?,
            };
            if result.success() {
                return Ok(());
            }
            // The refusal does not say why, and only a pane without the program may stay.
            match server.program_hold(pane).await {
                Err(error) if error.is_object_gone() => return Ok(()),
                Err(error) => return Err(error),
                Ok(ProgramHold::Other) => return Ok(()),
                Ok(ProgramHold::Program(_)) if attempts > 0 => {}
                Ok(_) => {
                    let pane = Some(OsStr::new(pane.id().as_ref()));
                    return Err(Error::from_refused_result("kill-pane", &result, pane));
                }
            }
        }
    }

    /// Remove the placeholder of a start that did not learn which pane it got.
    ///
    /// Gives the panes that had it, which is none for a start that tmux refused.
    pub(in crate::tokio) async fn remove_placeholder(
        &self,
        start: CreationNonce,
        generation: ServerGeneration,
    ) -> Result<Vec<PaneId>, Error> {
        let server = self.bound_to(generation)?;
        let mut looks = Self::LOOKS;
        let panes = loop {
            looks -= 1;
            let result = match server.core.execute_guarded(ProgramPane::list(start)).await {
                // Every pane ended with the daemon.
                Err(error) if error.is_object_gone() || error.is_server_gone() => {
                    return Ok(Vec::new());
                }
                Err(error) if looks > 0 && Self::is_cut_off(&error) => continue,
                result => result?,
            };
            match ProgramPane::listed(start, result.stdout()) {
                // A user's hook can make tmux report a failure for a whole listing.
                Some(panes) if result.success() || !result.stdout().is_empty() => break panes,
                None if looks > 0 => {}
                _ => {
                    let refused = Error::from_refused_result("list-panes", &result, None);
                    return if refused.is_server_gone() {
                        Ok(Vec::new())
                    } else {
                        Err(refused)
                    };
                }
            }
        };
        for pane in &panes {
            self.remove_program(ProgramPane::new(pane, start), generation)
                .await?;
        }
        Ok(panes)
    }
}
