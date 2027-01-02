//! Native blocking tmux requests and subprocess supervision.

#![doc = include_str!("../../docs/blocking.md")]

use std::ffi::{OsStr, OsString};
use std::process::Output;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use libtmux_core::supervision::Budget;
use libtmux_core::{
    CommandKind, CreationNonce, OrdinaryPaneObservation, OrdinaryPaneProbe, OrdinaryVersionProbe,
    Reply,
};

#[cfg(feature = "control-mode")]
pub mod control;
pub use libtmux_core::driver::{
    CommandResult, Error, Error as ObjectError, ErrorKind, ListingDecodeError, ObjectKind,
    OptionErrorKind, ScopeError, ServerConfigurationErrorKind, ServerGoneKind,
};
pub use libtmux_core::{ChannelWait, Error as OperationError};

#[path = "server/builder.rs"]
mod builder;
mod client;
#[path = "server/discovery.rs"]
mod discovery;
mod error;
mod formats;
/// Typed hook arrays and sparse option values.
pub mod hooks;
#[path = "server/interactive.rs"]
mod interactive;
#[path = "server/keys.rs"]
mod keys;
mod layout;
mod limits;
mod pane;
#[cfg(feature = "plan")]
pub mod plan;
/// Typed predicates over tmux listings and snapshots.
#[cfg(feature = "query")]
pub mod query;
mod session;
#[path = "server/settings.rs"]
mod settings;
mod snapshot;
mod target;
mod version;
mod window;

/// Derive typed query fields for a downstream struct.
#[cfg(feature = "derive")]
#[doc(inline)]
pub use crate::Filterable;
pub use builder::ServerBuilder;
pub use client::Client;
pub use discovery::{SessionTree, WindowTree};
#[cfg(feature = "query")]
pub use discovery::{SessionTreeFields, WindowTreeFields};
pub use hooks::{IndexedHooks, ReplaceMode, SparseValues};
pub use interactive::MenuItem;
#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub use internal::environment::__fuzz_environment_listing;
#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub use keys::__fuzz_parse_key_bindings;
pub use keys::KeyBinding;
#[cfg(feature = "control-mode")]
pub use libtmux_core::ControlLimits;
#[cfg(feature = "control-mode")]
pub use libtmux_core::driver::ControlModeErrorKind;
pub use libtmux_core::driver::IdParseError;
pub use libtmux_core::options::{
    OptionKind, OptionSchema, OptionScope, OptionValue, OptionValueRefusal, ResolvedOption,
    hook_schemas, names as option_names, option_schema,
};
pub use libtmux_core::{
    Availability, ClientSnapshot, Command, CommandChain, CommandSummary, CreatedPane,
    CreatedSession, CreatedWindow, CreationReceipt, EngineCapabilities, NewSession, NewWindow,
    PaneKey, PaneProgram, PaneProgressState, PaneSnapshot, SessionKey, SessionOutcome,
    SessionSnapshot, SplitPane, WindowKey, WindowLinkSnapshot, WindowSnapshot,
};
pub use libtmux_core::{
    CapabilityDefinition, CapabilityHandling, CapabilityStatus, CapabilitySupport,
    DaemonCapabilities, WorkaroundDefinition, WorkaroundStatus,
};
pub use libtmux_core::{DebugUnredacted, DisplayLossy, TmuxText};
#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub use libtmux_core::{formats::__fuzz_format_rows, layout::__fuzz_layout};
#[cfg(feature = "control-mode")]
pub use limits::ControlClientLimits;
pub use limits::{DispatchLimits, OutputLimits};
pub use pane::{CaptureOptions, CapturedLine, Pane, PaneExit, PaneWait};
pub use server::{AccessMode, AccessRule, Chooser, Principal, PromptKind};
pub use session::{
    EnvironmentEntry, NewWindowOptions, Program, ProgramOutput, ProgramOutputLimits, ProgramReport,
    ProgramStop, Session, WindowPlacement,
};
#[cfg(feature = "query")]
pub use snapshot::{ClientFields, PaneFields, SessionFields, WindowFields};
pub use target::{
    PaneId, PaneTarget, ServerGeneration, ServerIdentity, SessionId, SessionName, SessionNameError,
    SessionTarget, TmuxArg, WindowId, WindowTarget, escape_format,
};
pub use version::{ReleaseSuffix, ReleaseVersion, TmuxVersion, VersionError, since};
pub use window::{
    JoinOptions, Layout, LayoutSpec, PaneDirection, PaneSize, ResizeDirection, Respawn, Rotation,
    SplitDirection, SplitOptions, Window, WindowLink,
};

mod creation;
#[cfg(any(test, feature = "test-support"))]
#[path = "test/executable.rs"]
mod executable_fixture;
mod internal;
mod mutations;
mod server;
use internal::core::Core;
mod supervisor;
mod temporary;
pub use temporary::TemporaryServer;
#[cfg(feature = "test-support")]
pub mod test;

/// A cancellation signal shared by the caller and its native subprocess.
///
/// Cancelling before spawn leaves the request unsubmitted. Cancelling after
/// spawn stops the owned process group and preserves any complete creation
/// receipt collected before the interruption.
///
/// # Examples
///
/// ```
/// use libtmux::blocking::CancellationToken;
///
/// let cancellation = CancellationToken::default();
/// let caller = cancellation.clone();
/// caller.cancel();
/// assert!(cancellation.is_cancelled());
/// ```
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    /// Request cancellation for every holder of this token.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Whether cancellation has been requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// When a blocking request must finish. A relative timeout starts on each call.
///
/// # Examples
///
/// ```
/// use libtmux::blocking::{RequestOptions, RequestTimeout};
/// use std::time::{Duration, Instant};
///
/// let end = Instant::now() + Duration::from_secs(2);
/// let options = RequestOptions::default().timeout(RequestTimeout::At(end));
/// # let _ = options;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestTimeout {
    /// Give each call this much time from entry through collection.
    After(Duration),
    /// Share one absolute deadline across calls, including queue admission.
    At(Instant),
}

/// Optional deadline and pipe overrides and a cancellation signal for one blocking call.
///
/// A default value inherits the receiving server's deadline and independent
/// stdout and stderr limits, including an unbounded server deadline.
/// Clones share the cancellation token. Once a call starts, its probes, queued
/// work and reads share one deadline. Cleanup has a separate reporting allowance.
///
/// # Examples
///
/// ```
/// use libtmux::Effect;
/// use libtmux::blocking::{CancellationToken, RequestOptions, Server};
///
/// let server = Server::at("/tmp/libtmux-rs-dev/cancelled/socket")?;
/// let cancellation = CancellationToken::default();
/// let request = RequestOptions::default().cancellation(cancellation.clone());
/// cancellation.cancel();
/// let result = server.new_session_with("cancelled", request);
/// assert!(matches!(result, Err(error) if error.operation_effect() == Some(Effect::NotSubmitted)));
/// # Ok::<(), libtmux::blocking::Error>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct RequestOptions {
    timeout: Option<RequestTimeout>,
    stdout_bytes: Option<usize>,
    stderr_bytes: Option<usize>,
    cancellation: CancellationToken,
}

impl RequestOptions {
    /// Override the inherited deadline for this request.
    #[must_use]
    pub const fn timeout(mut self, timeout: RequestTimeout) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Override the maximum bytes collected from stdout.
    #[must_use]
    pub const fn max_stdout_bytes(mut self, bytes: usize) -> Self {
        self.stdout_bytes = Some(bytes);
        self
    }

    /// Override the maximum bytes collected from stderr.
    #[must_use]
    pub const fn max_stderr_bytes(mut self, bytes: usize) -> Self {
        self.stderr_bytes = Some(bytes);
        self
    }

    /// Set the signal that interrupts this request and starts process cleanup.
    #[must_use]
    pub fn cancellation(mut self, cancellation: CancellationToken) -> Self {
        self.cancellation = cancellation;
        self
    }

    fn start(
        self,
        default_deadline: Option<Instant>,
        default_limits: OutputLimits,
    ) -> Result<ActiveRequest, OperationError> {
        let deadline = match self.timeout {
            Some(RequestTimeout::After(duration)) => Some(
                Instant::now()
                    .checked_add(duration)
                    .ok_or(OperationError::InvalidRequestTimeout)?,
            ),
            Some(RequestTimeout::At(deadline)) => Some(deadline),
            None => default_deadline,
        };
        let output_limits = default_limits
            .max_stdout_bytes(self.stdout_bytes.unwrap_or(default_limits.stdout_bytes()))
            .max_stderr_bytes(self.stderr_bytes.unwrap_or(default_limits.stderr_bytes()));
        let request = ActiveRequest {
            budget: Budget {
                deadline: deadline.unwrap_or_else(Instant::now),
                bytes_per_stream: output_limits.stdout_bytes(),
            },
            output_limits,
            unbounded: deadline.is_none(),
            cancellation: self.cancellation,
            owner_cancellation: CancellationToken::default(),
        };
        supervisor::check_before_spawn(&request)?;
        Ok(request)
    }
}

#[derive(Clone, Debug)]
struct ActiveRequest {
    budget: Budget,
    output_limits: OutputLimits,
    unbounded: bool,
    cancellation: CancellationToken,
    owner_cancellation: CancellationToken,
}

impl ActiveRequest {
    fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled() || self.owner_cancellation.is_cancelled()
    }

    fn deadline(&self) -> Option<Instant> {
        (!self.unbounded).then_some(self.budget.deadline)
    }

    fn is_late(&self) -> bool {
        self.deadline()
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    fn remaining(&self, maximum: Duration) -> Duration {
        self.deadline().map_or(maximum, |deadline| {
            deadline
                .saturating_duration_since(Instant::now())
                .min(maximum)
        })
    }

    fn stream_budget(&self, stream: &str) -> Budget {
        Budget {
            bytes_per_stream: if stream == "stdout" {
                self.output_limits.stdout_bytes()
            } else {
                self.output_limits.stderr_bytes()
            },
            ..self.budget
        }
    }
}

/// A native blocking client bound to one captured Unix socket path.
///
/// Clones share subprocess admission and [`Self::close_ordinary`]. No async
/// runtime is constructed or required. Creation, observation and capture use
/// ordinary subprocesses; these methods never acquire a control client implicitly.
///
/// # What is on here
///
/// - **Connecting and stopping:** [`Self::new`], [`Self::at`], [`Self::builder`],
///   [`Self::from_env`], [`Self::from_env_value`], [`Self::temporary`],
///   [`Self::temporary_in`], [`Self::with_temporary`],
///   [`Self::try_with_temporary`], [`Self::is_alive`], [`Self::check_alive`],
///   [`Self::generation`], [`Self::require_generation`],
///   [`Self::close_ordinary`], [`Self::shutdown`]
#[cfg_attr(
    feature = "control-mode",
    doc = "- **Control routing (`control-mode`):** [`Self::over_control_mode`], [`Self::owns_control_client`], [`Self::with_routed_control`], [`Self::try_with_routed_control`]"
)]
#[cfg_attr(
    not(feature = "control-mode"),
    doc = "- **Control routing (`control-mode`):** `over_control_mode`, `owns_control_client`, `with_routed_control`, `try_with_routed_control`"
)]
/// - **Configuration and capabilities:** [`Self::identity`],
///   [`Self::socket_path`], [`Self::socket_name`], [`Self::config_file`],
///   [`Self::colors`], [`Self::tmux_executable`], [`Self::with_executable`],
///   [`Self::resolved_tmux_executable`], [`Self::default_timeout`],
///   [`Self::capabilities`], [`Self::daemon_version`],
///   [`Self::daemon_capabilities`]
/// - **Finding and listing:** [`Self::session`], [`Self::client`],
///   [`Self::inspect_session`], [`Self::inspect_window`],
///   [`Self::inspect_pane`], [`Self::session_by_key`],
///   [`Self::pane_by_key`], [`Self::session_by_id`], [`Self::window_by_id`],
///   [`Self::pane_by_id`], [`Self::capture`], [`Self::observe_pane`],
///   [`Self::snapshots`], [`Self::sessions`], [`Self::windows`],
///   [`Self::window_links`], [`Self::panes`], [`Self::unique_panes`],
///   [`Self::clients`], [`Self::hierarchy`], [`Self::has_session`],
///   [`Self::attached_sessions`] (per-request `*_with` variants accept
///   [`RequestOptions`])
/// - **Lifecycle and commands:** [`Self::new_session`],
///   [`Self::find_or_create_session`], [`Self::new_window`],
///   [`Self::split_window`], [`Self::split_pane`], [`Self::with_session`],
///   [`Self::try_with_session`], [`Self::kill_created_session`],
///   [`Self::kill_created_window`], [`Self::kill_created_pane`],
///   [`Self::unlink_window`], [`Self::kill`], [`Self::lock_all`],
///   [`Self::start`], [`Self::cmd`], [`Self::chain`]
#[cfg_attr(feature = "plan", doc = "- **Plans (`plan`):** [`Self::run_plan`]")]
#[cfg_attr(not(feature = "plan"), doc = "- **Plans (`plan`):** `run_plan`")]
/// - **Options, hooks, buffers, keys, environment, channels, and prompts:**
///   [`Self::option_names`], [`Self::options`], [`Self::typed_option`],
///   [`Self::typed_global_option`], [`Self::typed_global_window_option`],
///   [`Self::set_typed_option`], [`Self::set_typed_global_option`],
///   [`Self::set_typed_global_window_option`], [`Self::set_option`],
///   [`Self::set_global_option`], [`Self::set_global_window_option`],
///   [`Self::unset_option`], [`Self::array_option`],
///   [`Self::set_array_option`], [`Self::append_array_option`],
///   [`Self::unset_array_option`], [`Self::hook`], [`Self::hooks`],
///   [`Self::set_hook`], [`Self::set_hooks`], [`Self::unset_hook`],
///   [`Self::buffer`], [`Self::set_buffer`], [`Self::buffer_names`],
///   [`Self::delete_buffer`], [`Self::load_buffer`], [`Self::save_buffer`],
///   [`Self::bind_key`], [`Self::unbind_key`], [`Self::key_bindings`],
///   [`Self::typed_key_bindings`], [`Self::environment`],
///   [`Self::environment_all`], [`Self::set_environment`],
///   [`Self::hide_environment`], [`Self::unset_environment`],
///   [`Self::format`], [`Self::source_file`], [`Self::validate_layouts`],
///   [`Self::run_shell`], [`Self::spawn_shell`], [`Self::lock_channel`],
///   [`Self::unlock_channel`], [`Self::with_channel_lock`],
///   [`Self::try_with_channel_lock`], [`Self::signal_channel`],
///   [`Self::wait_for_channel`], [`Self::prompt_history`],
///   [`Self::clear_prompt_history`], [`Self::access_rules`],
///   [`Self::grant_access`], [`Self::revoke_access`],
///   [`Self::display_popup`], [`Self::display_menu`],
///   [`Self::command_prompt`], [`Self::choose`], [`Self::find_window`],
///   [`Self::display_panes`]
///
/// # Examples
///
/// ```
/// use libtmux::blocking::Server;
///
/// let server = Server::at("/tmp/libtmux-rs-dev/example/socket")?;
/// # let _ = server;
/// # Ok::<_, libtmux::Error>(())
/// ```
#[derive(Clone)]
pub struct Server {
    pub(in crate::blocking) core: Arc<Core>,
}

impl Server {
    /// Choose the tmux client executable for subsequent requests.
    #[must_use]
    pub fn with_executable(mut self, executable: impl Into<OsString>) -> Self {
        Arc::make_mut(&mut self.core).set_executable(executable.into());
        self
    }

    /// Stop ordinary subprocess admission and wait up to one second for cleanup.
    ///
    /// All clones permanently stop admitting ordinary subprocesses atomically.
    /// Admitted workers keep their existing deadlines and cancellation tokens;
    /// this method does not cancel them. Repeated calls each wait up to one
    /// second. Success confirms every admitted ordinary child has been reaped.
    /// The first cleanup failure is retained in a bounded summary and returned
    /// by every later call, even if its request already returned.
    ///
    /// Existing persistent control clients have independent lifetimes and still
    /// require their own shutdown. New control attachments cannot complete
    /// qualification after this call because qualification uses ordinary
    /// subprocesses. Dropping a server does not wait; workers retain ownership.
    ///
    /// # Errors
    ///
    /// Wraps [`OperationError::CleanupPending`] while an admitted worker still owns its
    /// reservation, or [`OperationError::Shutdown`] after reaping if cleanup failed or a
    /// worker panicked. Further ordinary requests wrap [`OperationError::Closed`].
    /// Inspect the underlying cause via [`Error::operation_error`].
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux::blocking::Server;
    /// use libtmux::OperationError;
    ///
    /// let server = Server::at("/tmp/libtmux-rs-dev/closed/socket")?;
    /// let clone = server.clone();
    /// server.close_ordinary()?;
    /// assert!(matches!(
    ///     clone.generation().unwrap_err().operation_error(),
    ///     Some(OperationError::Closed)
    /// ));
    /// clone.close_ordinary()?;
    /// # Ok::<_, Box<dyn std::error::Error>>(())
    /// ```
    pub fn close_ordinary(&self) -> Result<(), Error> {
        self.core.children.close_ordinary().map_err(Into::into)
    }

    /// Create a detached session and retain its generated object identities.
    ///
    /// # Errors
    ///
    /// A dispatched failure preserves its submission, creation and cleanup
    /// evidence in [`Error::operation_effect`] and [`Error::creation_evidence`]. Entropy and startup failures precede submission.
    pub fn new_session(&self, request: impl Into<NewSession>) -> Result<CreatedSession, Error> {
        self.new_session_request(request.into(), RequestOptions::default())
            .map_err(Into::into)
    }

    /// Reuse an exact session name or create a detached session when absent.
    ///
    /// tmux selects the branch on its command queue without attaching a client.
    /// An existing session keeps its windows, environment and processes. Only
    /// the creator gets a receipt. Use [`Self::session_by_key`] to fetch a
    /// live handle from either result. The session can disappear before
    /// that lookup.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::blocking::{Server, SessionOutcome};
    ///
    /// # fn example(server: &Server) -> Result<(), Box<dyn std::error::Error>> {
    /// let outcome = server.find_or_create_session("build")?;
    /// match outcome {
    ///     SessionOutcome::Created(receipt) => println!("Created {}", receipt.session()),
    ///     SessionOutcome::Reused(key) => println!("Reused {}", key.id()),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Refuses NUL bytes and names outside the [`SessionOutcome`] restrictions
    /// before dispatch. A lost reply can leave the effect unknown.
    /// Check [`Error::creation_receipt`] for evidence after a later failure.
    pub fn find_or_create_session(
        &self,
        request: impl Into<NewSession>,
    ) -> Result<SessionOutcome, Error> {
        self.find_or_create_session_with(request, RequestOptions::default())
    }

    /// Find or create a detached session with a deadline or cancellation token.
    ///
    /// # Errors
    ///
    /// Returns the failures of [`Self::find_or_create_session`]. A cancellation
    /// before dispatch leaves the session list unchanged. After dispatch,
    /// check [`Error::creation_receipt`] before trying again.
    pub fn find_or_create_session_with(
        &self,
        request: impl Into<NewSession>,
        options: RequestOptions,
    ) -> Result<SessionOutcome, Error> {
        self.find_or_create_session_request(request.into(), options)
            .map_err(Into::into)
    }

    fn find_or_create_session_request(
        &self,
        request: NewSession,
        options: RequestOptions,
    ) -> Result<SessionOutcome, OperationError> {
        let options = self.request_options(options)?;
        let nonce = fresh_nonce(&options)?;
        let arguments = request.find_or_create_arguments(nonce)?;
        let (version, allow_start) = self.session_version(&options)?;
        let (reply, diagnostic) =
            self.session_reply(options, nonce, arguments, &version, allow_start)?;
        reply.find_or_create_session(request, self.socket_path(), nonce, &diagnostic)
    }

    /// Create a detached session with per-request options.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as [`Self::new_session`], including
    /// cancellation before spawn and complete receipts collected before interruption.
    pub fn new_session_with(
        &self,
        request: impl Into<NewSession>,
        options: RequestOptions,
    ) -> Result<CreatedSession, Error> {
        self.new_session_request(request.into(), options)
            .map_err(Into::into)
    }

    fn new_session_request(
        &self,
        request: NewSession,
        options: RequestOptions,
    ) -> Result<CreatedSession, OperationError> {
        let options = self.request_options(options)?;
        let (version, allow_start) = self.session_version(&options)?;
        self.create_qualified(request, options, &version, allow_start)
    }

    fn session_version(
        &self,
        options: &ActiveRequest,
    ) -> Result<(TmuxVersion, bool), OperationError> {
        self.core
            .qualified_version(options, self.core.expected_generation().is_none())
            .map_err(before_submission)
    }

    fn create_qualified(
        &self,
        request: NewSession,
        options: ActiveRequest,
        version: &TmuxVersion,
        allow_start: bool,
    ) -> Result<CreatedSession, OperationError> {
        let nonce = fresh_nonce(&options)?;
        let (reply, diagnostic) = self.session_reply(
            options,
            nonce,
            request.ordinary_arguments(nonce),
            version,
            allow_start,
        )?;
        reply.ordinary_creation_with_diagnostic(request, self.socket_path(), nonce, &diagnostic)
    }

    fn session_reply(
        &self,
        options: ActiveRequest,
        nonce: CreationNonce,
        mut arguments: Vec<OsString>,
        version: &TmuxVersion,
        allow_start: bool,
    ) -> Result<(Reply, Vec<u8>), OperationError> {
        if !allow_start {
            arguments.insert(0, "-N".into());
        }
        let arguments = version.fence_ordinary_argv(self.core.fence_generation(arguments));
        let (output, late) = self.core.output(arguments, options, Some(nonce))?;
        let reply = Reply::new(
            output.status.code(),
            output.stdout,
            output.stderr.len(),
            late,
        );
        Ok((reply, output.stderr))
    }

    /// Read the current daemon's PID and whole-second start time.
    ///
    /// # Errors
    ///
    /// Fails if the endpoint is absent or tmux cannot report its generation.
    pub fn generation(&self) -> Result<ServerGeneration, Error> {
        self.generation_request(RequestOptions::default())
            .map_err(Into::into)
    }

    /// Read the daemon generation with per-request options.
    ///
    /// # Errors
    ///
    /// Reports the same failures as [`Self::generation`], and cancellation.
    pub fn generation_with(&self, options: RequestOptions) -> Result<ServerGeneration, Error> {
        self.generation_request(options).map_err(Into::into)
    }

    fn generation_request(
        &self,
        options: RequestOptions,
    ) -> Result<ServerGeneration, OperationError> {
        let options = self.request_options(options)?;
        let probe = libtmux_core::OrdinaryGenerationProbe::new(fresh_nonce(&options)?);
        let (version, _) = self
            .core
            .qualified_version(&options, false)
            .map_err(|error| error.during_read(CommandKind::ServerGeneration))?;
        let (output, late) = self.core.read_output(
            CommandKind::ServerGeneration,
            version.fence_ordinary_argv(probe.arguments()),
            options,
        )?;
        probe.decode(output.status.code(), &output.stdout, &output.stderr, late)
    }

    /// Read owned observations of every session, window, pane or client.
    ///
    /// A snapshot keeps the field values returned by this listing. Linked
    /// windows and their panes appear once, independent of session placement.
    ///
    /// # Errors
    ///
    /// Returns an error when the daemon, listing, or a complete row cannot be read.
    pub fn snapshots<S: libtmux_core::Snapshot>(&self) -> Result<Vec<S>, Error> {
        self.snapshots_request(RequestOptions::default())
            .map_err(Into::into)
    }

    /// Read snapshots with per-request options.
    ///
    /// # Errors
    ///
    /// Returns the same failures as [`Self::snapshots`].
    pub fn snapshots_with<S: libtmux_core::Snapshot>(
        &self,
        options: RequestOptions,
    ) -> Result<Vec<S>, Error> {
        self.snapshots_request(options).map_err(Into::into)
    }

    fn snapshots_request<S: libtmux_core::Snapshot>(
        &self,
        options: RequestOptions,
    ) -> Result<Vec<S>, OperationError> {
        let options = self.request_options(options)?;
        let (version, _) = self
            .core
            .qualified_version(&options, false)
            .map_err(|error| error.during_read(S::COMMAND))?;
        let request = libtmux_core::SnapshotList::<S>::new(&version, fresh_nonce(&options)?);
        let (output, late) = self
            .core
            .read_output(S::COMMAND, request.arguments(), options)?;
        request.decode(
            output.status.code(),
            &output.stdout,
            output.stderr.len(),
            late,
        )
    }

    /// Observe an exact pane ID and bind it to its daemon generation.
    ///
    /// # Errors
    ///
    /// Returns an observation failure when the exact pane, supported daemon
    /// version or complete metadata reply cannot be established.
    pub fn observe_pane(&self, pane: PaneId) -> Result<PaneKey, Error> {
        self.core
            .probe_pane(pane, self.request_options(RequestOptions::default())?)
            .map(|observed| observed.key().clone())
            .map_err(Into::into)
    }

    /// Observe an exact pane with per-request options.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as [`Self::observe_pane`].
    pub fn observe_pane_with(
        &self,
        pane: PaneId,
        options: RequestOptions,
    ) -> Result<PaneKey, Error> {
        self.core
            .probe_pane(pane, self.request_options(options).map_err(Error::from)?)
            .map(|observed| observed.key().clone())
            .map_err(Into::into)
    }

    /// Capture bytes only while the pane's socket and generation still match.
    ///
    /// # Errors
    ///
    /// Rejects a key from another socket or a stale daemon, and discards
    /// incomplete, failed or late observation bytes.
    ///
    /// # Examples
    ///
    /// Read an existing pane using its absolute socket path and ID. This
    /// program writes the captured bytes only after both reads succeed.
    ///
    /// ```no_run
    /// use std::io::{self, Write};
    /// use libtmux::blocking::Server;
    ///
    /// fn main() -> Result<(), Box<dyn std::error::Error>> {
    ///     let mut args = std::env::args_os().skip(1);
    ///     let socket = args.next().ok_or("pass an absolute socket path")?;
    ///     let pane = args.next().ok_or("pass a pane ID such as %0")?;
    ///     let pane = pane.to_str().ok_or("pane ID is not valid UTF-8")?.parse()?;
    ///     let server = Server::at(socket)?;
    ///     let key = server.observe_pane(pane)?;
    ///     let bytes = server.capture(&key)?;
    ///     server.close_ordinary()?;
    ///     io::stdout().lock().write_all(&bytes)?;
    ///     Ok(())
    /// }
    /// ```
    pub fn capture(&self, pane: &PaneKey) -> Result<Vec<u8>, Error> {
        self.capture_grid(pane, false)
    }

    /// Capture a generation-checked pane with per-request options.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as [`Self::capture`].
    pub fn capture_with(&self, pane: &PaneKey, options: RequestOptions) -> Result<Vec<u8>, Error> {
        self.capture_request(pane, options).map_err(Into::into)
    }

    fn capture_request(
        &self,
        pane: &PaneKey,
        options: RequestOptions,
    ) -> Result<Vec<u8>, OperationError> {
        if pane.server_identity().socket_path() != self.socket_path() {
            return Err(OperationError::WrongEndpoint);
        }
        let options = self.request_options(options)?;
        let observed = self.core.probe_pane(pane.id(), options.clone())?;
        let (output, late) = self.core.read_output(
            CommandKind::CapturePane,
            observed.capture_arguments(self.socket_path(), pane)?,
            options,
        )?;
        observed.decode_capture(output.status.code(), output.stdout, &output.stderr, late)
    }

    fn request_options(&self, options: RequestOptions) -> Result<ActiveRequest, OperationError> {
        options.start(
            self.core.operation_deadline(),
            self.core.configuration().output_limits(),
        )
    }
}

impl Core {
    fn qualified_version(
        &self,
        options: &ActiveRequest,
        allow_cold: bool,
    ) -> Result<(TmuxVersion, bool), OperationError> {
        let probe = OrdinaryVersionProbe::new(fresh_nonce(options)?);
        let (output, late) = self
            .children
            .dispatch_probe(self.command(probe.arguments()), options.clone())?;
        if let Some(version) =
            probe.decode(output.status.code(), &output.stdout, &output.stderr, late)?
        {
            return Ok((version, false));
        }
        if !allow_cold {
            return Err(OperationError::absent_socket(
                self.socket_path(),
                output.status.code(),
                &output.stdout,
                &output.stderr,
                late,
            )
            .unwrap_or(OperationError::VersionProbeFailed {
                status: output.status.code(),
                diagnostic_len: output.stdout.len().saturating_add(output.stderr.len()),
                late,
            }));
        }
        let (output, late) = self.output(["-V"], options.clone(), None)?;
        if late {
            return Err(OperationError::Deadline);
        }
        if !output.status.success() {
            return Err(VersionError::InvalidVersionOutput {
                output_len: output.stdout.len(),
            }
            .into());
        }
        let version =
            TmuxVersion::parse_executable_output(self.config.executable(), &output.stdout)?;
        version.ensure_supported()?;
        Ok((version, true))
    }

    fn probe_pane(
        &self,
        pane: PaneId,
        options: ActiveRequest,
    ) -> Result<OrdinaryPaneObservation, OperationError> {
        let probe = OrdinaryPaneProbe::new(pane, fresh_nonce(&options)?);
        let (output, late) =
            self.read_output(CommandKind::ListPanes, probe.arguments(), options)?;
        probe.decode(
            self.socket_path(),
            output.status.code(),
            &output.stdout,
            &output.stderr,
            late,
        )
    }

    fn read_output(
        &self,
        operation: CommandKind,
        args: Vec<OsString>,
        options: ActiveRequest,
    ) -> Result<(Output, bool), OperationError> {
        let (output, late) = self
            .output(self.fence_generation(args), options, None)
            .map_err(|error| error.during_read(operation))?;
        if let Some(error) = OperationError::absent_socket(
            self.socket_path(),
            output.status.code(),
            &output.stdout,
            &output.stderr,
            late,
        ) {
            return Err(error);
        }
        Ok((output, late))
    }

    fn output(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        options: ActiveRequest,
        creation_nonce: Option<CreationNonce>,
    ) -> Result<(Output, bool), OperationError> {
        let mut command = self.configuration().command();
        let globals = command.get_args().len();
        command.args(args);
        let keep_stdin_open = command
            .get_args()
            .skip(globals)
            .take_while(|word| *word == "-N" || *word == "-C")
            .any(|word| word == "-C");
        self.children.dispatch_ordinary(
            command,
            options,
            creation_nonce.map(|nonce| {
                (
                    self.socket_path().to_owned(),
                    nonce,
                    libtmux_core::CreationKind::Session,
                )
            }),
            keep_stdin_open,
        )
    }

    fn command(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> std::process::Command {
        let mut command = self.configuration().command();
        command.args(args);
        command
    }
}

fn before_submission(source: OperationError) -> OperationError {
    if source.effect() == libtmux_core::Effect::NotSubmitted {
        source
    } else {
        OperationError::AdmissionFailed {
            source: Box::new(source),
        }
    }
}

fn fresh_nonce(options: &ActiveRequest) -> Result<CreationNonce, OperationError> {
    supervisor::check_before_spawn(options)?;
    random_nonce()
}

fn random_nonce() -> Result<CreationNonce, OperationError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| OperationError::Spawn(std::io::Error::other(error.to_string())))?;
    Ok(CreationNonce::from_bytes(bytes))
}

#[cfg(test)]
#[path = "../../tests/blocking_common/native.rs"]
mod native_contracts;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_socket_cannot_select_an_ambient_server() {
        let server = Server::at("relative/socket").unwrap();
        let expected = std::env::current_dir().unwrap().join("relative/socket");
        assert_eq!(server.socket_path(), expected.as_path());
    }

    #[test]
    fn the_shortcut_shares_the_builder_defaults() {
        let socket = "/tmp/libtmux-rs-test/shortcut-defaults.sock";
        let shortcut = Server::at(socket).unwrap();
        let built = Server::builder().socket_path(socket).build().unwrap();
        assert_eq!(shortcut.default_timeout(), Duration::from_secs(30));
        assert_eq!(shortcut.default_timeout(), built.default_timeout());
        assert_eq!(format!("{:?}", shortcut.core), format!("{:?}", built.core));
    }

    #[test]
    fn cloning_options_restarts_a_timeout_and_preserves_an_absolute_deadline() {
        let server = Server::at("/tmp/libtmux-rs-test/request-timeout/socket").unwrap();
        let duration = Duration::from_secs(5);
        let options = RequestOptions::default().timeout(RequestTimeout::After(duration));
        let started = server.request_options(options.clone()).unwrap();
        let after_first = Instant::now();
        let next = server.request_options(options).unwrap();
        assert!(next.budget.deadline >= after_first + duration);
        assert!(next.budget.deadline >= started.budget.deadline);

        let end = after_first + duration;
        let limited = RequestOptions::default().timeout(RequestTimeout::At(end));
        for request in [limited.clone(), limited] {
            let active = server.request_options(request).unwrap();
            assert_eq!(active.deadline(), Some(end));
        }
        let expired = RequestOptions::default().timeout(RequestTimeout::At(after_first));
        assert!(matches!(
            server.request_options(expired),
            Err(OperationError::BeforeSpawn)
        ));
        let excessive = RequestOptions::default().timeout(RequestTimeout::After(Duration::MAX));
        assert!(matches!(
            server.request_options(excessive),
            Err(OperationError::InvalidRequestTimeout)
        ));
    }

    #[test]
    fn cancelled_creation_does_not_start_the_client() {
        let server = Server::at("/tmp/libtmux-rs-test/unqualified/socket")
            .expect("absolute socket")
            .with_executable("/libtmux-blocking-missing-executable");
        let cancellation = CancellationToken::default();
        cancellation.cancel();
        let options = RequestOptions::default().cancellation(cancellation);
        let error = server
            .new_session_with("refused", options)
            .expect_err("request was cancelled before spawn");
        assert!(matches!(
            error.operation_error(),
            Some(OperationError::CancelledBeforeSpawn)
        ));
        assert_eq!(
            error.operation_effect(),
            Some(libtmux_core::Effect::NotSubmitted)
        );
    }

    #[test]
    fn blocking_with_methods_accept_string_slices_and_propagate_unified_error() {
        fn accepts_unified<A, T>(_call: fn(&Server, A, &RequestOptions) -> Result<T, Error>) {}

        let server =
            Server::at("/tmp/libtmux-rs-test/unqualified/socket").expect("absolute socket");
        let cancellation = CancellationToken::default();
        cancellation.cancel();
        let options = RequestOptions::default().cancellation(cancellation);

        let call_new = || -> Result<CreatedSession, Error> {
            server.new_session_with("new-slice", options.clone())
        };
        let call_find = || -> Result<SessionOutcome, Error> {
            server.find_or_create_session_with("find-slice", options.clone())
        };

        assert!(matches!(
            call_new().unwrap_err().operation_error(),
            Some(OperationError::CancelledBeforeSpawn)
        ));
        assert!(matches!(
            call_find().unwrap_err().operation_error(),
            Some(OperationError::CancelledBeforeSpawn)
        ));

        accepts_unified::<(), _>(|s, (), _| s.close_ordinary());
        accepts_unified(|s, (), o| s.generation_with(o.clone()));
        accepts_unified(|s, (), o| s.snapshots_with::<SessionSnapshot>(o.clone()));
        accepts_unified(|s, id: PaneId, o| s.observe_pane_with(id, o.clone()));
        accepts_unified(|s, p: &PaneKey, o| s.capture_with(p, o.clone()));
        accepts_unified(|s, k: &SessionKey, o| s.new_window_with(k, "w", o.clone()));
        accepts_unified(|s, k: &WindowKey, o| {
            s.split_window_with(k, SplitDirection::Below, o.clone())
        });
        accepts_unified(|s, k: &PaneKey, o| s.split_pane_with(k, SplitDirection::Below, o.clone()));
        accepts_unified::<&WindowLinkSnapshot, _>(|s, link, _| s.unlink_window(link));

        let pane_id: PaneId = "%0".parse().expect("valid pane id");
        assert!(server.close_ordinary().is_ok());
        assert!(matches!(
            server
                .generation_with(RequestOptions::default())
                .unwrap_err()
                .operation_error(),
            Some(OperationError::Closed)
        ));
        assert!(matches!(
            server
                .snapshots_with::<SessionSnapshot>(RequestOptions::default())
                .unwrap_err()
                .operation_error(),
            Some(OperationError::Closed)
        ));
        assert!(matches!(
            server
                .observe_pane_with(pane_id, RequestOptions::default())
                .unwrap_err()
                .operation_error(),
            Some(OperationError::Closed)
        ));
    }
}
