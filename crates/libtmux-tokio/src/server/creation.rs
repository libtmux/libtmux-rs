use std::ffi::OsStr;
use std::sync::Arc;

use libtmux_core::{
    CreatedPane, CreatedWindow, CreationKind, CreationNonce, CreationReceipt, NewWindow, PaneKey,
    SessionKey, SplitPane, WindowKey,
};

use super::Server;
use crate::internal::{listing, operation};
use crate::{CommandResult, CommandSummary, Error, ObjectKind, Pane, Window};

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
            )
            .await?;
        match receipt {
            CreationReceipt::Pane(receipt) => Ok(receipt),
            _ => Err(libtmux_core::Error::AfterCreate.into()),
        }
    }

    pub(crate) async fn collect_creation(
        &self,
        kind: CreationKind,
        arguments: Vec<std::ffi::OsString>,
        summary: CommandSummary,
        nonce: CreationNonce,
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
        .ordinary_creation_as(kind, self.socket_path(), nonce, result.stderr())?;
        Ok((result, receipt))
    }

    /// Read a handle for the window acknowledged by either native client.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint, a replacement daemon, or a failed refresh.
    /// The error retains the supplied creation receipt.
    pub async fn inspect_window(&self, receipt: &CreatedWindow) -> Result<Window, Error> {
        self.inspect_created_window(receipt)
            .await
            .map_err(|error| error.after_creation(receipt.clone()))
    }

    async fn inspect_created_window(&self, receipt: &CreatedWindow) -> Result<Window, Error> {
        self.core
            .require_same_server(receipt.pane().server_identity(), "inspect-window")?;
        let server = self.bound_to(receipt.generation())?;
        let projection = listing::window_by_id(&server.core, &receipt.window(), None)
            .await?
            .ok_or_else(|| {
                Error::from_object_gone(ObjectKind::Window, receipt.window().to_string())
            })?;
        Window::new(Arc::clone(&server.core), projection)
            .map(|window| window.with_creation(receipt.clone()))
    }

    /// Read a handle for the pane acknowledged by either native client.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint, a replacement daemon, or a failed refresh.
    /// The error retains the supplied creation receipt.
    pub async fn inspect_pane(&self, receipt: &CreatedPane) -> Result<Pane, Error> {
        self.inspect_created_pane(receipt)
            .await
            .map_err(|error| error.after_creation(receipt.clone()))
    }

    async fn inspect_created_pane(&self, receipt: &CreatedPane) -> Result<Pane, Error> {
        self.core
            .require_same_server(receipt.pane().server_identity(), "inspect-pane")?;
        let server = self.bound_to(receipt.generation())?;
        let target = receipt.pane().id().to_string();
        let projection = listing::panes(&server.core, listing::Scope::Target(&target), None)
            .await?
            .into_iter()
            .find(|projection| projection.pane().pane_id() == &receipt.pane().id())
            .ok_or_else(|| Error::from_object_gone(ObjectKind::Pane, target))?;
        Pane::new(Arc::clone(&server.core), projection)
            .map(|pane| pane.with_creation(receipt.clone()))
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
            .execute_chain(receipt.kill_window_command())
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
            .execute_chain(receipt.kill_pane_command())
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
