//! Native blocking tmux requests and subprocess supervision.
//!
//! Requests share the validated operations, object IDs and reply decoders in
//! `libtmux-core`. Ordinary subprocess requests preserve the tmux 3.3a floor
//! without acquiring a control client or attaching to a session.

#![doc = include_str!("../README.md")]

use std::ffi::{OsStr, OsString};
use std::path::Path;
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
/// Derive typed query fields for a downstream struct.
#[cfg(feature = "derive")]
#[doc(inline)]
pub use libtmux_core::Filterable;
pub use libtmux_core::TmuxText;
#[cfg(feature = "control-mode")]
pub use libtmux_core::driver::ControlModeErrorKind;
pub use libtmux_core::driver::IdParseError;
pub use libtmux_core::options::{
    OptionKind, OptionSchema, OptionScope, OptionValue, OptionValueRefusal, ResolvedOption,
    names as option_names, option_schema,
};
pub use libtmux_core::{
    Availability, ClientSnapshot, Command, CommandChain, CommandSummary, CreatedPane,
    CreatedSession, CreatedWindow, CreationReceipt, EngineCapabilities, NewSession, NewWindow,
    PaneKey, PaneProgram, PaneProgressState, PaneSnapshot, SessionKey, SessionSnapshot, SplitPane,
    WindowKey, WindowLinkSnapshot, WindowSnapshot,
};
pub use libtmux_core::{
    CapabilityDefinition, CapabilityHandling, CapabilityStatus, CapabilitySupport,
    DaemonCapabilities, WorkaroundDefinition, WorkaroundStatus,
};
#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub use libtmux_core::{formats::__fuzz_format_rows, layout::__fuzz_layout};
#[cfg(feature = "control-mode")]
pub use limits::ControlClientLimits;
pub use limits::{DispatchLimits, OutputLimits};
pub use pane::{CaptureOptions, CapturedLine, Pane, PaneWait};
pub use server::{AccessMode, AccessRule, Chooser, Principal, PromptKind};
pub use session::{EnvironmentEntry, NewWindowOptions, Session, WindowPlacement};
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
#[cfg(feature = "test-support")]
#[path = "test/executable.rs"]
mod executable_fixture;
mod internal;
mod mutations;
mod server;
use internal::core::{Core, CoreConfiguration};
mod supervisor;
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
/// use libtmux_blocking::CancellationToken;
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
/// use libtmux_blocking::{RequestOptions, RequestTimeout};
/// use std::time::{Duration, Instant};
///
/// let end = Instant::now() + Duration::from_secs(2);
/// let options = RequestOptions {
///     timeout: RequestTimeout::At(end),
///     ..Default::default()
/// };
/// assert!(matches!(options.timeout,
///     RequestTimeout::At(deadline) if deadline == end));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestTimeout {
    /// Give each call this much time from entry through collection.
    After(Duration),
    /// Share one absolute deadline across calls, including queue admission.
    At(Instant),
}

/// Time, byte and cancellation limits for a blocking call.
///
/// Explicit `_with` calls use this policy in place of server defaults. Other
/// requests use the timeout and output limits configured by [`ServerBuilder`].
/// The policy default gives each call five seconds and each output pipe one MiB.
/// Clones share the cancellation token. Once a call starts, its probes, queued
/// work and reads share one deadline. Cleanup has a separate reporting allowance.
///
/// # Examples
///
/// ```
/// use libtmux_blocking::{RequestOptions, RequestTimeout};
/// use std::time::Duration;
///
/// let request = RequestOptions {
///     timeout: RequestTimeout::After(Duration::from_secs(2)),
///     bytes_per_stream: 64 * 1024,
///     ..Default::default()
/// };
/// let other = request.clone();
/// request.cancellation.cancel();
/// assert!(other.cancellation.is_cancelled());
/// ```
#[derive(Clone, Debug)]
pub struct RequestOptions {
    /// A timeout per call or a shared absolute deadline.
    pub timeout: RequestTimeout,
    /// The maximum number of bytes collected from each output pipe.
    pub bytes_per_stream: usize,
    /// The signal that interrupts collection and starts process cleanup.
    pub cancellation: CancellationToken,
}

impl Default for RequestOptions {
    fn default() -> Self {
        Self {
            timeout: RequestTimeout::After(Duration::from_secs(5)),
            bytes_per_stream: 1024 * 1024,
            cancellation: CancellationToken::default(),
        }
    }
}

impl RequestOptions {
    fn start(self) -> Result<ActiveRequest, OperationError> {
        let deadline = match self.timeout {
            RequestTimeout::After(duration) => Instant::now()
                .checked_add(duration)
                .ok_or(OperationError::InvalidRequestTimeout)?,
            RequestTimeout::At(deadline) => deadline,
        };
        Ok(ActiveRequest {
            budget: Budget {
                deadline,
                bytes_per_stream: self.bytes_per_stream,
            },
            output_limits: OutputLimits::default()
                .max_stdout_bytes(self.bytes_per_stream)
                .max_stderr_bytes(self.bytes_per_stream),
            unbounded: false,
            cancellation: self.cancellation,
            owner_cancellation: CancellationToken::default(),
        })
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
/// # Examples
///
/// ```
/// use libtmux_blocking::Server;
///
/// let server = Server::at("/tmp/libtmux-rs-dev/example/socket")?;
/// # let _ = server;
/// # Ok::<_, std::io::Error>(())
/// ```
#[derive(Clone)]
pub struct Server {
    pub(crate) core: Arc<Core>,
}

impl Server {
    /// Bind the client to an absolute socket without connecting to it.
    ///
    /// # Errors
    ///
    /// Returns an invalid-input error for a relative socket path.
    pub fn at(socket: impl AsRef<Path>) -> Result<Self, std::io::Error> {
        let socket = socket.as_ref();
        if !socket.is_absolute() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "expected an absolute tmux socket path",
            ));
        }
        Ok(Self {
            core: Arc::new(Core::new(CoreConfiguration::explicit(socket.to_owned())?)),
        })
    }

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
    /// Returns [`OperationError::CleanupPending`] while an admitted worker still owns its
    /// reservation, or [`OperationError::Shutdown`] after reaping if cleanup failed or a
    /// worker panicked. Further ordinary requests return [`OperationError::Closed`].
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_blocking::Server;
    /// use libtmux_core::Error;
    ///
    /// let server = Server::at("/tmp/libtmux-rs-dev/closed/socket")?;
    /// let clone = server.clone();
    /// server.close_ordinary()?;
    /// assert!(matches!(
    ///     clone.generation().unwrap_err().operation_error(),
    ///     Some(Error::Closed)
    /// ));
    /// clone.close_ordinary()?;
    /// # Ok::<_, Box<dyn std::error::Error>>(())
    /// ```
    pub fn close_ordinary(&self) -> Result<(), OperationError> {
        self.core.children.close_ordinary()
    }

    /// Create a detached session and retain its generated object identities.
    ///
    /// # Errors
    ///
    /// A dispatched failure preserves its submission, creation and cleanup
    /// evidence in [`Error::operation_effect`] and [`Error::creation_evidence`]. Entropy and startup failures precede submission.
    pub fn new_session(&self, request: impl Into<NewSession>) -> Result<CreatedSession, Error> {
        self.new_session_request(request.into(), None)
            .map_err(Into::into)
    }

    /// Create a detached session under an explicit deadline and cancellation.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as [`Self::new_session`], including
    /// cancellation before spawn and complete receipts collected before interruption.
    pub fn new_session_with(
        &self,
        request: NewSession,
        options: RequestOptions,
    ) -> Result<CreatedSession, OperationError> {
        self.new_session_request(request, Some(options))
    }

    fn new_session_request(
        &self,
        request: NewSession,
        options: Option<RequestOptions>,
    ) -> Result<CreatedSession, OperationError> {
        let options = self.request_options(options)?;
        let (version, allow_start) = self
            .core
            .qualified_version(&options, self.core.expected_generation().is_none())
            .map_err(before_submission)?;
        self.create_qualified(request, options, &version, allow_start)
    }

    fn create_qualified(
        &self,
        request: NewSession,
        options: ActiveRequest,
        version: &TmuxVersion,
        allow_start: bool,
    ) -> Result<CreatedSession, OperationError> {
        let nonce = fresh_nonce(&options)?;
        let mut arguments = request.ordinary_arguments(nonce);
        if !allow_start {
            arguments.insert(0, "-N".into());
        }
        let arguments = version.fence_ordinary_argv(self.core.fence_generation(arguments));
        let (output, late) = self.core.output(arguments, options, Some(nonce))?;
        Reply::new(
            output.status.code(),
            output.stdout,
            output.stderr.len(),
            late,
        )
        .ordinary_creation_with_diagnostic(
            request,
            self.socket_path(),
            nonce,
            &output.stderr,
        )
    }

    /// Read the current daemon's PID and whole-second start time.
    ///
    /// # Errors
    ///
    /// Fails if the endpoint is absent or tmux cannot report its generation.
    pub fn generation(&self) -> Result<ServerGeneration, Error> {
        self.generation_request(None).map_err(Into::into)
    }

    /// Read the daemon generation within the supplied deadline and byte budget.
    ///
    /// # Errors
    ///
    /// Reports the same failures as [`Self::generation`], and cancellation.
    pub fn generation_with(
        &self,
        options: RequestOptions,
    ) -> Result<ServerGeneration, OperationError> {
        self.generation_request(Some(options))
    }

    fn generation_request(
        &self,
        options: Option<RequestOptions>,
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
        self.snapshots_request(None).map_err(Into::into)
    }

    /// Read snapshots within one deadline and cancellation budget.
    ///
    /// # Errors
    ///
    /// Returns the same failures as [`Self::snapshots`].
    pub fn snapshots_with<S: libtmux_core::Snapshot>(
        &self,
        options: RequestOptions,
    ) -> Result<Vec<S>, OperationError> {
        self.snapshots_request(Some(options))
    }

    fn snapshots_request<S: libtmux_core::Snapshot>(
        &self,
        options: Option<RequestOptions>,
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
            .probe_pane(pane, self.request_options(None)?)
            .map(|observed| observed.key().clone())
            .map_err(Into::into)
    }

    /// Observe an exact pane under an explicit deadline and cancellation.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as [`Self::observe_pane`].
    pub fn observe_pane_with(
        &self,
        pane: PaneId,
        options: RequestOptions,
    ) -> Result<PaneKey, OperationError> {
        self.core
            .probe_pane(pane, options.start()?)
            .map(|observed| observed.key().clone())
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
    /// use libtmux_blocking::Server;
    ///
    /// fn main() -> Result<(), Box<dyn std::error::Error>> {
    ///     let mut args = std::env::args_os().skip(1);
    ///     let socket = args.next().ok_or("pass an absolute socket path")?;
    ///     let pane = args.next().ok_or("pass a pane ID such as %0")?;
    ///     let pane =
    ///         pane.to_str().ok_or("pane ID is not valid UTF-8")?.parse()?;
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

    /// Capture a generation-checked pane under explicit request limits.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as [`Self::capture`].
    pub fn capture_with(
        &self,
        pane: &PaneKey,
        options: RequestOptions,
    ) -> Result<Vec<u8>, OperationError> {
        self.capture_request(pane, Some(options))
    }

    fn capture_request(
        &self,
        pane: &PaneKey,
        options: Option<RequestOptions>,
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

    fn request_options(
        &self,
        options: Option<RequestOptions>,
    ) -> Result<ActiveRequest, OperationError> {
        match options {
            Some(options) => options.start(),
            None => self.core.request(self.core.operation_deadline()),
        }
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
#[path = "../tests/common/native.rs"]
mod native_contracts;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_socket_cannot_select_an_ambient_server() {
        let error = Server::at("relative/socket").expect_err("relative socket is refused");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn cloning_options_restarts_a_timeout_and_preserves_an_absolute_deadline() {
        let options = RequestOptions::default();
        let started = options.clone().start().unwrap();
        let after_first = Instant::now();
        let next = options.start().unwrap();
        assert!(next.budget.deadline >= after_first + Duration::from_secs(5));
        assert!(next.budget.deadline >= started.budget.deadline);

        let limited = RequestOptions {
            timeout: RequestTimeout::At(after_first),
            ..Default::default()
        };
        for request in [limited.clone(), limited] {
            let active = request.start().unwrap();
            assert_eq!(active.budget.deadline, after_first);
            assert!(matches!(
                supervisor::check_before_spawn(&active),
                Err(OperationError::BeforeSpawn)
            ));
        }
        let excessive = RequestOptions {
            timeout: RequestTimeout::After(Duration::MAX),
            ..Default::default()
        };
        assert!(matches!(
            excessive.start(),
            Err(OperationError::InvalidRequestTimeout)
        ));
    }

    #[test]
    fn cancelled_creation_does_not_start_the_client() {
        let server = Server::at("/tmp/libtmux-rs-test/unqualified/socket")
            .expect("absolute socket")
            .with_executable("/libtmux-blocking-missing-executable");
        let options = RequestOptions::default();
        options.cancellation.cancel();
        let error = server
            .new_session_with(NewSession::new("refused"), options)
            .expect_err("request was cancelled before spawn");
        assert!(matches!(error, OperationError::CancelledBeforeSpawn));
        assert_eq!(error.effect(), libtmux_core::Effect::NotSubmitted);
    }
}
