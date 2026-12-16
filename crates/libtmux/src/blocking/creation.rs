use libtmux_core::{
    CreatedPane, CreatedWindow, CreationKind, CreationNonce, CreationReceipt, Error, NewWindow,
    PaneKey, Reply, ServerIdentity, SessionKey, SplitPane, WindowKey,
};

use crate::blocking::{ActiveRequest, RequestOptions, Server, before_submission, fresh_nonce};

impl Server {
    /// Create a window on the session's observed daemon generation.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint before dispatch. Later failures retain a
    /// verified window receipt or an unknown mutation effect.
    pub fn new_window(
        &self,
        session: &SessionKey,
        request: impl Into<NewWindow>,
    ) -> Result<CreatedWindow, crate::blocking::Error> {
        self.new_window_request(session, &request.into(), RequestOptions::default())
            .map_err(Into::into)
    }

    /// Create a window with per-request options.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as `new_window`, and cancellation.
    pub fn new_window_with(
        &self,
        session: &SessionKey,
        request: impl Into<NewWindow>,
        options: RequestOptions,
    ) -> Result<CreatedWindow, crate::blocking::Error> {
        self.new_window_request(session, &request.into(), options)
            .map_err(Into::into)
    }

    fn new_window_request(
        &self,
        session: &SessionKey,
        request: &NewWindow,
        options: RequestOptions,
    ) -> Result<CreatedWindow, Error> {
        let evidence = self.create_bound(
            session.server_identity(),
            CreationKind::Window,
            options,
            |nonce| request.ordinary_arguments(session, nonce),
        )?;
        match evidence {
            CreationReceipt::Window(receipt) => Ok(receipt),
            _ => Err(Error::AfterCreate),
        }
    }

    /// Split the active pane of a generation-bound window.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint, an invalid target or an unsupported split.
    /// Failures after creation retain the verified pane receipt.
    pub fn split_window(
        &self,
        window: &WindowKey,
        request: impl Into<SplitPane>,
    ) -> Result<CreatedPane, crate::blocking::Error> {
        self.split_window_request(window, &request.into(), RequestOptions::default())
            .map_err(Into::into)
    }

    /// Split a window with per-request options.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as `split_window`, and cancellation.
    pub fn split_window_with(
        &self,
        window: &WindowKey,
        request: impl Into<SplitPane>,
        options: RequestOptions,
    ) -> Result<CreatedPane, crate::blocking::Error> {
        self.split_window_request(window, &request.into(), options)
            .map_err(Into::into)
    }

    fn split_window_request(
        &self,
        window: &WindowKey,
        request: &SplitPane,
        options: RequestOptions,
    ) -> Result<CreatedPane, Error> {
        let evidence = self.create_bound(
            window.server_identity(),
            CreationKind::Pane,
            options,
            |nonce| request.ordinary_window_arguments(window, nonce),
        )?;
        match evidence {
            CreationReceipt::Pane(receipt) => Ok(receipt),
            _ => Err(Error::AfterCreate),
        }
    }

    /// Split this exact pane on its observed daemon generation.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint or a target tmux cannot divide. Later failures
    /// retain a verified pane receipt or an unknown mutation effect.
    pub fn split_pane(
        &self,
        pane: &PaneKey,
        request: impl Into<SplitPane>,
    ) -> Result<CreatedPane, crate::blocking::Error> {
        self.split_pane_request(pane, &request.into(), RequestOptions::default())
            .map_err(Into::into)
    }

    /// Split a pane with per-request options.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as `split_pane`, and cancellation.
    pub fn split_pane_with(
        &self,
        pane: &PaneKey,
        request: impl Into<SplitPane>,
        options: RequestOptions,
    ) -> Result<CreatedPane, crate::blocking::Error> {
        self.split_pane_request(pane, &request.into(), options)
            .map_err(Into::into)
    }

    fn split_pane_request(
        &self,
        pane: &PaneKey,
        request: &SplitPane,
        options: RequestOptions,
    ) -> Result<CreatedPane, Error> {
        let evidence = self.create_bound(
            pane.server_identity(),
            CreationKind::Pane,
            options,
            |nonce| request.ordinary_arguments(pane, nonce),
        )?;
        match evidence {
            CreationReceipt::Pane(receipt) => Ok(receipt),
            _ => Err(Error::AfterCreate),
        }
    }

    fn create_bound(
        &self,
        endpoint: &ServerIdentity,
        kind: CreationKind,
        options: RequestOptions,
        arguments: impl FnOnce(CreationNonce) -> Vec<std::ffi::OsString>,
    ) -> Result<CreationReceipt, Error> {
        if endpoint.socket_path() != self.socket_path() {
            return Err(Error::WrongEndpoint);
        }
        let options = self.request_options(options)?;
        let (version, _) = self
            .core
            .qualified_version(&options, false)
            .map_err(before_submission)?;
        let nonce = fresh_nonce(&options)?;
        self.dispatch_creation(
            kind,
            version.fence_ordinary_argv(self.core.fence_generation(arguments(nonce))),
            options,
            nonce,
            false,
        )
        .map(|(_, receipt)| receipt)
    }

    #[cfg(feature = "plan")]
    pub(in crate::blocking) fn collect_creation(
        &self,
        kind: CreationKind,
        arguments: Vec<std::ffi::OsString>,
        summary: libtmux_core::CommandSummary,
        nonce: CreationNonce,
        merged: bool,
    ) -> Result<(crate::blocking::CommandResult, CreationReceipt), crate::blocking::ObjectError>
    {
        let options = self.core.request(self.core.operation_deadline())?;
        let (version, _) = self
            .core
            .qualified_version(&options, false)
            .map_err(before_submission)?;
        let arguments = self.core.fence_generation(arguments);
        let id = self.core.next_request_id();
        let (output, receipt) = self.dispatch_creation(
            kind,
            version.fence_ordinary_argv(arguments),
            options,
            nonce,
            merged,
        )?;
        Ok((
            crate::blocking::CommandResult::new(
                id,
                summary,
                libtmux_core::driver::ProcessStatus::from_exit_status(output.status),
                output.stdout,
                output.stderr,
            ),
            receipt,
        ))
    }

    fn dispatch_creation(
        &self,
        kind: CreationKind,
        arguments: Vec<std::ffi::OsString>,
        options: ActiveRequest,
        nonce: CreationNonce,
        merged: bool,
    ) -> Result<(std::process::Output, CreationReceipt), Error> {
        let (output, late) = self.core.children.dispatch_ordinary(
            self.core.command(arguments),
            options,
            Some((self.socket_path().to_owned(), nonce, kind)),
            false,
        )?;
        let receipt = Reply::new(
            output.status.code(),
            output.stdout.clone(),
            output.stderr.len(),
            late,
        )
        .ordinary_creation_as(kind, self.socket_path(), nonce, &output.stderr);
        let receipt = match receipt {
            // A completed merged invocation has one status for all commands.
            // The receipt proves creation, while its follow-ups remain unknown.
            Err(Error::CreationFollowup {
                receipt: Some(receipt),
                status: Some(_),
                late: false,
            }) if merged => *receipt,
            receipt => receipt?,
        };
        Ok((output, receipt))
    }
}
