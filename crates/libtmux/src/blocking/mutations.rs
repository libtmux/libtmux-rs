use std::ffi::OsStr;

use libtmux_core::{
    CommandChain, CommandKind, CreatedPane, CreatedWindow, Error, ServerIdentity,
    WindowLinkSnapshot,
};

use crate::blocking::{Server, before_submission};

impl Server {
    /// Kill a created window only on the daemon that acknowledged it.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint or a daemon replacement before the kill command.
    pub fn kill_created_window(
        &self,
        receipt: &CreatedWindow,
    ) -> Result<(), crate::blocking::Error> {
        self.mutate_guarded(
            receipt.pane().server_identity(),
            receipt.generation(),
            "kill-window",
            crate::blocking::Command::new("kill-window")
                .arg("-t")
                .arg(receipt.window().as_ref()),
            receipt.window().as_ref(),
        )
    }

    /// Kill a created pane only on the daemon that acknowledged it.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint or a daemon replacement before the kill command.
    pub fn kill_created_pane(&self, receipt: &CreatedPane) -> Result<(), crate::blocking::Error> {
        self.mutate_guarded(
            receipt.pane().server_identity(),
            receipt.generation(),
            "kill-pane",
            crate::blocking::Command::new("kill-pane")
                .arg("-t")
                .arg(receipt.pane().id().as_ref()),
            receipt.pane().id().as_ref(),
        )
    }

    fn mutate_guarded(
        &self,
        endpoint: &ServerIdentity,
        generation: libtmux_core::ServerGeneration,
        command_name: &'static str,
        command: crate::blocking::Command,
        target: &str,
    ) -> Result<(), crate::blocking::Error> {
        if endpoint.socket_path() != self.socket_path() {
            return Err(Error::WrongEndpoint.into());
        }
        let server = self.bound_to(generation)?;
        let result = server.core.execute_guarded(command)?;
        if result.success() {
            return Ok(());
        }
        Err(crate::blocking::Error::from_refused_result(
            command_name,
            &result,
            Some(OsStr::new(target)),
        ))
    }

    /// Unlink the window at its observed session index.
    ///
    /// # Errors
    ///
    /// Refuses an endpoint mismatch, daemon replacement, reassigned index
    /// or removal of a window's last link. A failed hook can follow an
    /// applied mutation, so a failed submission must not be replayed blindly.
    pub fn unlink_window(&self, link: &WindowLinkSnapshot) -> Result<(), crate::blocking::Error> {
        self.mutate(
            link.window().server_identity(),
            link.unlink_command(),
            CommandKind::UnlinkWindow,
        )
        .map_err(Into::into)
    }

    fn mutate(
        &self,
        endpoint: &ServerIdentity,
        queue: CommandChain,
        operation: CommandKind,
    ) -> Result<(), Error> {
        if endpoint.socket_path() != self.socket_path() {
            return Err(Error::WrongEndpoint);
        }
        let options = self.core.request(self.core.operation_deadline())?;
        let (version, _) = self
            .core
            .qualified_version(&options, false)
            .map_err(before_submission)?;
        let (args, _) = queue.into_argv(&["-N".into()]);
        let (output, late) = self.core.output(
            version.fence_ordinary_argv(self.core.fence_generation(args)),
            options,
            None,
        )?;
        if output.status.success() && !late {
            return Ok(());
        }
        Err(Error::Command {
            operation,
            status: output.status.code(),
            diagnostic_len: output.stderr.len(),
            late,
        })
    }
}
