use std::sync::Arc;

use libtmux_core::driver::ProcessStatus;
use libtmux_core::{CommandChain, CommandSummary};

use super::ControlSender;
use crate::blocking::{ActiveRequest, CommandResult, Core, ObjectError as Error, Server};

impl Server {
    /// Route safe typed commands through a borrowed control connection.
    ///
    /// Raw captures, client waits and commands outside the shared protocol
    /// policy use this server's generation-bound ordinary pool. Shutdown seals
    /// that pool across related views, while the borrowed sender and event
    /// owner's connection remains independently usable.
    ///
    /// # Errors
    ///
    /// Rejects another endpoint, a replaced daemon, a closed source pool or a
    /// connection that has already ended.
    pub fn over_control_mode(&self, sender: &ControlSender) -> Result<Self, Error> {
        self.core.children.ensure_open()?;
        if self.identity() != sender.native_server().identity() {
            return Err(Error::server_mismatch("over-control-mode"));
        }
        if sender.is_closed() {
            return Err(Error::control_mode_closed());
        }
        self.require_generation(sender.generation())?;
        let mut core = self.core.bound_to(sender.generation())?;
        core.capabilities = Arc::new(std::sync::OnceLock::from(
            libtmux_core::EngineCapabilities::from_tmux_version(sender.version().clone()),
        ));
        core.control_clients = Arc::default();
        core.control = None;
        core.native_source = None;
        let native = Arc::new(core.clone());
        core.native_source = Some(native);
        core.control = Some(sender.clone());
        Ok(Self::from_core(Arc::new(core)))
    }
}

impl Core {
    pub(in crate::blocking) fn ordinary_view(&self) -> Self {
        let mut native = self.clone();
        native.control = None;
        native.native_source = None;
        native
    }

    pub(in crate::blocking) fn native_server(&self) -> Option<Server> {
        self.native_source
            .as_ref()
            .map(|native| Server::from_core(Arc::clone(native)))
    }

    pub(in crate::blocking) fn execute_control(
        &self,
        chain: &CommandChain,
        options: &ActiveRequest,
        id: libtmux_core::driver::RequestId,
        summary: CommandSummary,
    ) -> Result<Option<CommandResult>, Error> {
        let Some(sender) = &self.control else {
            return Ok(None);
        };
        self.children.ensure_open()?;
        if chain.commands().any(|command| {
            libtmux_core::control::require_shared_control(
                &command.logical_words().collect::<Vec<_>>(),
            )
            .is_err()
        }) || chain
            .control_mode_line_bounded(sender.line_limit())
            .is_none()
        {
            return Ok(None);
        }
        let options = self.children.owned_request(options.clone());
        let reply = sender.send_chain(chain, &options)?;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        for block in reply.blocks() {
            let (stream, bytes) = if block.succeeded() {
                ("stdout", &mut stdout)
            } else {
                ("stderr", &mut stderr)
            };
            let limit = if stream == "stdout" {
                options.output_limits.stdout_bytes()
            } else {
                options.output_limits.stderr_bytes()
            };
            if block.output().len() > limit.saturating_sub(bytes.len()) {
                return Err(libtmux_core::Error::OutputLimit { stream, limit }.into());
            }
            bytes.extend_from_slice(block.output());
        }
        Ok(Some(CommandResult::new(
            id,
            summary,
            ProcessStatus::from_block_outcome(reply.succeeded()),
            stdout,
            stderr,
        )))
    }
}
