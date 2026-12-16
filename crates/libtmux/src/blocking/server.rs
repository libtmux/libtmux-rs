use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::blocking::{CommandResult, Core, ObjectError, ScopeError, Server, Session};
use libtmux_core::{
    Command, CommandChain, EngineCapabilities, NewSession, ServerGeneration, ServerIdentity,
    TmuxVersion,
};

mod capture;
mod channels;
mod inspect;
mod operations;
pub use operations::{AccessMode, AccessRule, Chooser, Principal, PromptKind};

impl Server {
    pub(in crate::blocking) fn endpoint_version(&self) -> Result<TmuxVersion, ObjectError> {
        let (version, _) = self
            .core
            .qualified_version(&self.core.request(self.core.operation_deadline())?, true)?;
        Ok(version)
    }

    /// Check each layout against the daemon version and its intended pane count.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid layout or a daemon unable to apply it.
    pub fn validate_layouts<'a>(
        &self,
        layouts: impl IntoIterator<Item = (&'a OsStr, usize)>,
    ) -> Result<(), ObjectError> {
        let pending = crate::blocking::layout::prepare(layouts)?;
        crate::blocking::layout::resolve(&pending, &crate::blocking::layout::version(self)?)?;
        Ok(())
    }

    pub(in crate::blocking) fn for_peer(
        &self,
        peer: Option<&Core>,
        operation: &'static str,
    ) -> Result<Self, ObjectError> {
        let Some(peer) = peer else {
            return Ok(self.clone());
        };
        if self.identity() != peer.configuration().identity() {
            return Err(ObjectError::server_mismatch(operation));
        }
        self.bound_to(
            peer.expected_generation()
                .ok_or(libtmux_core::Error::InvalidKey)?,
        )
    }

    /// Read the live session named in a creation receipt from either driver.
    ///
    /// # Errors
    ///
    /// Rejects another endpoint, a replaced daemon, or a discarded session.
    pub fn inspect_session(
        &self,
        receipt: &libtmux_core::CreatedSession,
    ) -> Result<Session, ObjectError> {
        if receipt.pane().server_identity() != self.identity() {
            return Err(ObjectError::server_mismatch("inspect-session"));
        }
        let id = receipt.session();
        self.bound_to(receipt.generation())?
            .session_by_id(&id)?
            .ok_or_else(|| {
                ObjectError::from_object_gone(crate::blocking::ObjectKind::Session, id.to_string())
            })
    }

    fn run_scoped_session<T, E>(
        &self,
        options: NewSession,
        operation: impl FnOnce(&Session) -> Result<T, E>,
    ) -> Result<T, ScopeError<T, E>> {
        crate::blocking::internal::scoped::run(
            "with-session",
            || self.create_scoped_session(options, |receipt| self.cleanup_session_receipt(receipt)),
            Session::kill,
            operation,
        )
    }

    pub(in crate::blocking) fn create_session_receipt(
        &self,
        request: NewSession,
    ) -> Result<libtmux_core::CreatedSession, ObjectError> {
        self.new_session(request)
    }

    pub(in crate::blocking) fn cleanup_session_receipt(
        &self,
        receipt: &libtmux_core::CreatedSession,
    ) -> Result<(), ObjectError> {
        self.kill_created_session(receipt)
    }

    /// Check that this endpoint still belongs to the expected daemon.
    ///
    /// # Errors
    ///
    /// Returns a generation mismatch or the error that prevented the observation.
    pub fn require_generation(&self, expected: ServerGeneration) -> Result<(), ObjectError> {
        let found = self.generation()?;
        if found == expected {
            Ok(())
        } else {
            Err(ObjectError::ServerGenerationChanged { expected, found })
        }
    }

    pub(in crate::blocking) fn from_core(core: Arc<Core>) -> Self {
        Self { core }
    }

    pub(in crate::blocking) fn bound_to(
        &self,
        generation: ServerGeneration,
    ) -> Result<Self, ObjectError> {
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
        self.core.config.executable()
    }

    /// Resolve the executable against the working directory and PATH captured at construction.
    #[must_use]
    pub fn resolved_tmux_executable(&self) -> Option<PathBuf> {
        self.core.config.resolved_executable()
    }

    /// Return the timeout used for ordinary object calls.
    #[must_use]
    pub fn default_timeout(&self) -> Duration {
        self.core.config.timeout()
    }

    /// Return the configured socket name, when one was supplied.
    #[must_use]
    pub fn socket_name(&self) -> Option<&OsStr> {
        self.core.config.socket_name()
    }

    /// Return the tmux configuration file passed to new processes.
    #[must_use]
    pub fn config_file(&self) -> Option<&Path> {
        self.core.config.config_file()
    }

    /// Return the configured client colour count.
    #[must_use]
    pub fn colors(&self) -> Option<u16> {
        self.core.config.colors()
    }

    /// Query the running daemon's version without starting one.
    ///
    /// Each call uses the same `list-commands` query as [`Self::daemon_capabilities`].
    /// A routed handle queries its attached daemon. Use [`Self::capabilities`]
    /// to inspect the configured executable before starting a server.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ErrorKind::ServerGone`] for an absent daemon. Other
    /// errors include a failed query, a closed connection or an unsupported
    /// version.
    pub fn daemon_version(&self) -> Result<TmuxVersion, ObjectError> {
        self.core
            .discover_daemon_version()?
            .ok_or_else(|| libtmux_core::Error::ServerGone.into())
    }

    /// Discover feature decisions for the existing daemon without starting one.
    ///
    /// An absent endpoint returns `None`. A control-routed handle checks its
    /// attached daemon even if the socket path changes. Discovery uses the
    /// native `list-commands` command, whose spelling the daemon must leave
    /// unaliased. The report leaves mutation admission untouched.
    ///
    /// # Errors
    ///
    /// Returns an error if the query fails or times out, the transport has
    /// closed, or the daemon reports an unsupported or unrecognised version.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux::blocking::CapabilitySupport;
    ///
    /// # use libtmux::blocking::{NewSession, Server};
    /// # let name = format!("doc-discover-blocking-{}", std::process::id());
    /// # let server = Server::builder().config_file("/dev/null")
    /// #     .socket_name(name.as_str()).build()?;
    /// # let session = NewSession::new("discovery").command("cat");
    /// # let result = server.try_with_session(session, |_| {
    /// let report = server.daemon_capabilities()?.ok_or("absent daemon")?;
    /// let feature = report.feature("buffer-delete-named")
    ///     .ok_or("missing feature")?;
    /// let since = feature.definition().since();
    /// assert_eq!(
    ///     feature.support() == CapabilitySupport::Available,
    ///     report.tmux_version().has_behavior(&since),
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # });
    /// # server.shutdown()?;
    /// # result?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn daemon_capabilities(
        &self,
    ) -> Result<Option<libtmux_core::DaemonCapabilities>, ObjectError> {
        self.core
            .discover_daemon_version()
            .map(|version| version.map(libtmux_core::DaemonCapabilities::from_tmux_version))
    }

    /// Inspect the configured executable's supported version.
    ///
    /// # Errors
    ///
    /// Returns an error if the executable cannot run or reports an unsupported version.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux::blocking::{Server, TmuxVersion};
    ///
    /// let server = Server::builder().build()?;
    /// let executable = server.capabilities()?.tmux_version();
    /// assert!(executable.meets(&TmuxVersion::MIN_SUPPORTED));
    /// # Ok::<(), libtmux::blocking::Error>(())
    /// ```
    pub fn capabilities(&self) -> Result<&EngineCapabilities, ObjectError> {
        self.core.capabilities()
    }

    /// Report whether a daemon answers at this endpoint.
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.check_alive().is_ok()
    }

    /// Contact the daemon and check its generation when the handle is bound.
    ///
    /// # Errors
    ///
    /// Returns an error when the daemon or executable is unavailable or the generation changed.
    pub fn check_alive(&self) -> Result<(), ObjectError> {
        if let Some(generation) = self.core.expected_generation() {
            self.require_generation(generation)
        } else {
            self.generation().map(|_| ())
        }
    }

    /// Seal command admission and stop this handle's owned clients across clones.
    ///
    /// Parked waits are cancelled before their supervisors are joined. Owned
    /// control clients stop even when their event receivers remain alive. A
    /// routed view borrows its original control connection, whose owner keeps
    /// its separate lifetime. Each cleanup stage has a bounded allowance;
    /// pending children remain owned and repeated calls check their progress.
    ///
    /// # Errors
    ///
    /// Reports unfinished cleanup after the allowance for each stage, or a retained cleanup error.
    pub fn shutdown(&self) -> Result<(), ObjectError> {
        self.core.shutdown()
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

impl PartialEq for Server {
    fn eq(&self, other: &Self) -> bool {
        self.identity() == other.identity()
    }
}
impl Eq for Server {}
impl std::hash::Hash for Server {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.identity().hash(state);
    }
}
impl std::fmt::Debug for Server {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Server")
            .field("identity", self.identity())
            .finish_non_exhaustive()
    }
}
