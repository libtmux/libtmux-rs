use std::ffi::OsStr;

use libtmux_core::{
    CreatedPane, CreatedWindow, CreationKind, CreationNonce, CreationReceipt, NewWindow, PaneKey,
    SessionKey, SplitPane, WindowKey,
};

use super::Server;
use crate::tokio::internal::operation;
use crate::tokio::{CommandResult, CommandSummary, Error};

impl Server {
    /// Create a window on the session's observed daemon generation.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint or an invalid target. Later failures retain
    /// a verified window receipt or an unknown mutation effect.
    pub async fn new_window(
        &self,
        session: &SessionKey,
        request: impl Into<NewWindow>,
    ) -> Result<CreatedWindow, Error> {
        self.core
            .require_same_server(session.server_identity(), "new-window")?;
        let server = self.bound_to(session.generation())?;
        let request = request.into();
        let nonce = operation::nonce()?;
        let command =
            request.command_for_target(OsStr::new(session.id().as_ref()), &nonce.projection());
        let (_, receipt) = server
            .collect_creation(
                CreationKind::Window,
                request.ordinary_arguments(session, nonce),
                command.summary(),
                nonce,
                false,
            )
            .await?;
        match receipt {
            CreationReceipt::Window(receipt) => Ok(receipt),
            _ => Err(libtmux_core::Error::AfterCreate.into()),
        }
    }

    /// Split the active pane of a generation-bound window.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint or a window tmux cannot divide. Later
    /// failures retain a verified pane receipt or an unknown mutation effect.
    pub async fn split_window(
        &self,
        window: &WindowKey,
        request: impl Into<SplitPane>,
    ) -> Result<CreatedPane, Error> {
        self.core
            .require_same_server(window.server_identity(), "split-window")?;
        let server = self.bound_to(window.generation())?;
        let request = request.into();
        let nonce = operation::nonce()?;
        let command =
            request.command_for_target(OsStr::new(window.id().as_ref()), &nonce.projection());
        let (_, receipt) = server
            .collect_creation(
                CreationKind::Pane,
                request.ordinary_window_arguments(window, nonce),
                command.summary(),
                nonce,
                false,
            )
            .await?;
        match receipt {
            CreationReceipt::Pane(receipt) => Ok(receipt),
            _ => Err(libtmux_core::Error::AfterCreate.into()),
        }
    }

    /// Split this exact pane on its observed daemon generation.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint or a pane tmux cannot divide. Later failures
    /// retain a verified pane receipt or an unknown mutation effect.
    pub async fn split_pane(
        &self,
        pane: &PaneKey,
        request: impl Into<SplitPane>,
    ) -> Result<CreatedPane, Error> {
        self.core
            .require_same_server(pane.server_identity(), "split-window")?;
        let server = self.bound_to(pane.generation())?;
        let request = request.into();
        let nonce = operation::nonce()?;
        let command =
            request.command_for_target(OsStr::new(pane.id().as_ref()), &nonce.projection());
        let (_, receipt) = server
            .collect_creation(
                CreationKind::Pane,
                request.ordinary_arguments(pane, nonce),
                command.summary(),
                nonce,
                false,
            )
            .await?;
        match receipt {
            CreationReceipt::Pane(receipt) => Ok(receipt),
            _ => Err(libtmux_core::Error::AfterCreate.into()),
        }
    }

    pub(in crate::tokio) async fn collect_creation(
        &self,
        kind: CreationKind,
        arguments: Vec<std::ffi::OsString>,
        summary: CommandSummary,
        nonce: CreationNonce,
        merged: bool,
    ) -> Result<(CommandResult, CreationReceipt), Error> {
        let operation = operation::OperationContext::creation_as(
            kind,
            self.socket_path(),
            nonce,
            self.core.operation_deadline(),
        );
        let (result, late) = self
            .core
            .execute_operation(arguments, summary, operation)
            .await?;
        let receipt = libtmux_core::Reply::new(
            result.exit_code(),
            result.stdout().to_vec(),
            result.stderr().len(),
            late,
        )
        .ordinary_creation_as(kind, self.socket_path(), nonce, result.stderr());
        let receipt = match receipt {
            // A completed merged invocation has one status for all commands.
            // The receipt proves creation, while its follow-ups remain unknown.
            Err(libtmux_core::Error::CreationFollowup {
                receipt: Some(receipt),
                status: Some(_),
                late: false,
            }) if merged => *receipt,
            receipt => receipt?,
        };
        Ok((result, receipt))
    }

    /// Kill a created window only on the daemon that acknowledged it.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint, daemon replacement or a failed native kill.
    pub async fn kill_created_window(&self, receipt: &CreatedWindow) -> Result<(), Error> {
        self.core
            .require_same_server(receipt.pane().server_identity(), "kill-window")?;
        let server = self.bound_to(receipt.generation())?;
        let result = server
            .core
            .execute_guarded(
                crate::tokio::Command::new("kill-window")
                    .arg("-t")
                    .arg(receipt.window().as_ref()),
            )
            .await?;
        if result.success() {
            Ok(())
        } else {
            Err(Error::from_refused_result(
                "kill-window",
                &result,
                Some(OsStr::new(receipt.window().as_ref())),
            ))
        }
    }

    /// Kill a created pane only on the daemon that acknowledged it.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint, daemon replacement or a failed native kill.
    pub async fn kill_created_pane(&self, receipt: &CreatedPane) -> Result<(), Error> {
        self.core
            .require_same_server(receipt.pane().server_identity(), "kill-pane")?;
        let server = self.bound_to(receipt.generation())?;
        let result = server
            .core
            .execute_guarded(
                crate::tokio::Command::new("kill-pane")
                    .arg("-t")
                    .arg(receipt.pane().id().as_ref()),
            )
            .await?;
        if result.success() {
            Ok(())
        } else {
            Err(Error::from_refused_result(
                "kill-pane",
                &result,
                Some(OsStr::new(receipt.pane().id().as_ref())),
            ))
        }
    }
}
