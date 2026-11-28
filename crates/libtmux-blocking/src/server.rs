use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::{CommandResult, Core, ObjectError, Server};
use libtmux_core::{
    Command, CommandChain, EngineCapabilities, ServerGeneration, ServerIdentity, TmuxVersion,
};

impl Server {
    pub(crate) fn from_core(core: Arc<Core>) -> Self {
        Self { core }
    }

    pub(crate) fn bound_to(&self, generation: ServerGeneration) -> Result<Self, ObjectError> {
        Ok(Self::from_core(Arc::new(self.core.bound_to(generation)?)))
    }

    /// Return the configured socket identity without contacting tmux.
    #[must_use]
    pub fn identity(&self) -> &ServerIdentity {
        self.core.configuration().identity()
    }

    /// Return the absolute path passed to the native tmux client.
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        self.core.socket_path()
    }

    /// Return the configured tmux executable.
    #[must_use]
    pub fn tmux_executable(&self) -> &OsStr {
        &self.core.config.executable
    }

    /// Resolve the executable against the working directory and PATH captured at construction.
    #[must_use]
    pub fn resolved_tmux_executable(&self) -> Option<PathBuf> {
        self.core.config.resolved_executable()
    }

    /// Return the timeout used for ordinary object calls.
    #[must_use]
    pub fn default_timeout(&self) -> Duration {
        self.core.config.timeout
    }

    /// Return the configured socket name, when one was supplied.
    #[must_use]
    pub fn socket_name(&self) -> Option<&OsStr> {
        self.core.config.socket_name.as_deref()
    }

    /// Return the tmux configuration file passed to new processes.
    #[must_use]
    pub fn config_file(&self) -> Option<&Path> {
        self.core.config.config_file.as_deref()
    }

    /// Return the configured client colour count.
    #[must_use]
    pub fn colors(&self) -> Option<u16> {
        self.core.config.colors
    }

    /// Read the version used by the daemon at this endpoint.
    ///
    /// # Errors
    ///
    /// Returns a classified observation error when the daemon cannot be reached.
    pub fn daemon_version(&self) -> Result<TmuxVersion, ObjectError> {
        self.core.format_version()
    }

    /// Inspect the configured executable's supported version.
    ///
    /// # Errors
    ///
    /// Returns an error if the executable cannot run or reports an unsupported version.
    pub fn capabilities(&self) -> Result<&EngineCapabilities, ObjectError> {
        self.core.capabilities()
    }

    /// Execute one tmux command and collect its status and byte streams.
    ///
    /// # Errors
    ///
    /// Returns a dispatch, validation or supervision error. A completed subprocess reports its exit status through the result.
    pub fn cmd(&self, command: Command) -> Result<CommandResult, ObjectError> {
        self.core.execute(command)
    }

    /// Execute a tmux command chain in one client and collect its combined output.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::cmd`].
    pub fn chain(&self, chain: CommandChain) -> Result<CommandResult, ObjectError> {
        self.core.execute_chain(chain)
    }
}
