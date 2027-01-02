use std::ffi::OsStr;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "control-mode")]
use crate::tokio::SessionId;
use crate::tokio::internal::core::Core;
#[cfg(feature = "control-mode")]
use crate::tokio::internal::process::PersistentChild;
use crate::tokio::internal::scoped;
use crate::tokio::session::Session;
use crate::tokio::{
    Command, CommandChain, CommandResult, EngineCapabilities, Error, NewSession, ServerGeneration,
    ServerIdentity, SessionOutcome, TmuxVersion,
};

mod builder;
mod capture;
mod channels;
mod creation;
mod discovery;
mod inspect;
mod interactive;
mod operations;
mod program;
pub use interactive::MenuItem;
mod keys;
#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub use keys::__fuzz_parse_key_bindings;
pub use keys::KeyBinding;
mod settings;
pub use builder::ServerBuilder;
pub use discovery::{SessionTree, WindowTree};
#[cfg(feature = "query")]
pub use discovery::{SessionTreeFields, WindowTreeFields};

#[cfg(test)]
use operations::parse_access_rule;
pub use operations::{AccessMode, AccessRule, Chooser, Principal, PromptKind};

/// A cloneable handle to one captured tmux server endpoint.
///
/// Equality and hashing use only the captured [`ServerIdentity`]. Clones share
/// capability detection, request IDs, and executor shutdown state.
/// Dropping a handle is nonblocking and does not stop the tmux daemon. Runtime
/// owners should await [`Server::shutdown`] before tearing down Tokio when
/// deterministic client-child cleanup is required.
///
/// # What is on here
///
/// A tmux server does a great many things, so this type has a great many
/// methods. They fall into a few groups:
///
/// **Connecting.** Reach the server tmux picks, one that `LIBTMUX_SOCKET_PATH`
/// or `LIBTMUX_SOCKET` names, a direct socket path, one you build, the server
/// this process is already inside (from `TMUX` or from a value you pass), or a
/// private temporary server managed for a guard or callback; ask whether anything
/// is listening. A socket path does not identify a daemon, so
/// `generation` captures the one answering, and `require_generation` fails once
/// a different one has taken the endpoint. With the `control-mode` feature,
/// which is off by default, run a handle's commands over an open control
/// connection. Shutting down stops accepting clients and waits for the active
/// ones; it never stops the daemon.
///
/// [`new`], [`at`], [`builder`], [`from_env`], [`from_env_value`],
/// [`temporary`], [`temporary_in`], [`with_temporary`], [`try_with_temporary`],
/// [`is_alive`], [`check_alive`], [`generation`], [`require_generation`],
/// [`over_control_mode`],
#[cfg_attr(
    feature = "control-mode",
    doc = "[`Server::with_routed_control`], [`Server::try_with_routed_control`],"
)]
#[cfg_attr(
    not(feature = "control-mode"),
    doc = "`with_routed_control`, `try_with_routed_control`,"
)]
/// [`owns_control_client`], [`shutdown`]
///
/// **Reading how a handle was built.** Read back the endpoint identity, the
/// socket by path and by name, the config file, the color mode, the tmux
/// executable, and the timeout each command gets.
///
/// [`identity`], [`socket_path`], [`socket_name`], [`config_file`], [`colors`],
/// [`tmux_executable`], [`default_timeout`]
///
/// **Asking which tmux this is.** Detect what the configured tmux executable
/// supports, which also describes one below the supported daemon minimum, and
/// retry after a failed detection. Read the version of the daemon this handle
/// reaches, which has passed the supported-minimum check and runs no user hook.
/// Report where the configured tmux resolves.
///
/// [`capabilities`], [`daemon_version`], [`resolved_tmux_executable`]
///
/// **Finding and reading.** Look up a session or client by name, or a session,
/// window or pane by key or tmux ID, and capture a pane by key. Lookups report
/// `Ok(None)` when tmux does not have the target.
///
/// [`session`], [`client`], [`session_by_key`], [`pane_by_key`],
/// [`session_by_id`], [`window_by_id`], [`pane_by_id`], [`capture`]
///
/// **Listing everything.** List every session, window, pane or client; each
/// keeps the reason it failed, so an outage does not read as an empty server.
/// Or gather the tree with one generation probe and three listings, regardless
/// of how many objects it contains.
///
/// [`sessions`], [`windows`], [`panes`], [`unique_panes`], [`clients`], [`hierarchy`]
///
/// **Querying things and getting around.** Ask whether a session exists and
/// which ones a client is attached to. Narrow a listing with `.iter()` and a
/// predicate built from the typed fields [`Filterable`] provides, then take
/// exactly one or one-or-none, or search one branch; the `query` feature
/// supplies this and is on by default. The [`SessionTree`] and [`WindowTree`]
/// that `hierarchy` returns hold their children as fields, so walking them
/// costs no further tmux command. Moving up re-reads tmux and reports
/// `Ok(None)` when the parent has gone.
///
/// - Ask: [`has_session`], [`attached_sessions`]
/// - Narrow: [`QueryIteratorExt::matching`], [`QueryIteratorExt::exactly_one`],
///   [`QueryIteratorExt::one_or_none`], [`Session::search_windows`],
///   [`Window::search_panes`]
/// - Down: [`Session::windows`], [`Window::panes`],
///   [`Session::active_window`], [`Window::active_pane`]
/// - Up: [`Pane::window`], [`Pane::session`], [`Window::session`]
///
/// **Changing things.** Create a session or find and reuse an existing one,
/// kill the server, lock every client, or start a server without creating a
/// session. A body can also run in a
/// session that is killed afterwards: [`with_session`] flattens creation, body
/// and cleanup errors into [`Error`], while [`try_with_session`] preserves
/// separate causes and custom error types in a `ScopeError`, and a cleanup
/// failure carries [`Error::AfterEffect`]. If the future is dropped, the
/// session is still killed while the Tokio runtime is alive. Shutdown waits for
/// the scope's cleanup.
///
/// [`new_session`], [`Server::new_session_handle`], [`Server::inspect_session`],
/// [`find_or_create_session`], [`kill`], [`lock_all`], [`start`],
/// [`with_session`], [`try_with_session`]
///
/// **Options and hooks.** Read the options set on the server itself, as names
/// or decoded by their declared kind, or read one by name; the session and
/// window defaults that sessions inherit have a global read and write of their
/// own. A typed write checks the value against tmux's option table before
/// anything is sent, and an unchecked write sends text and leaves tmux to
/// refuse it. An option that holds a numbered set, such as `command-alias`, has
/// its own reads and writes. Hooks can be set, written whole, removed, and read
/// back, either every hook that holds something or one by name.
/// [`OptionValue`] says how the reads and writes fit together.
///
/// - Read: [`option_names`], [`options`], [`typed_option`],
///   [`typed_global_option`], [`typed_global_window_option`]
/// - Typed write: [`set_typed_option`], [`set_typed_global_option`],
///   [`set_typed_global_window_option`]
/// - Unchecked write: [`set_option`], [`set_global_option`],
///   [`set_global_window_option`]
/// - Remove: [`unset_option`]
/// - Arrays: [`array_option`], [`set_array_option`], [`append_array_option`],
///   [`unset_array_option`]
/// - Hooks: [`set_hook`], [`set_hooks`], [`unset_hook`], [`hooks`], [`hook`]
///
/// **Everything else tmux keeps.** Paste buffers, including moving one through
/// a file; key bindings, also as typed fields on tmux 3.7 and later; the
/// global environment; format expansion, configuration, and layout
/// validation, which checks each layout and its pane count before any command
/// applies it; shell commands; wait-for channels, including a lock held for
/// the length of a body, which is released when the body returns, fails or
/// panics, or when the scope is dropped; the history of each kind of prompt,
/// which clearing forgets for every kind at once; and the access list, whose
/// owner is always present and writable, so a caller cannot lock itself out.
///
/// - Buffers: [`buffer`], [`set_buffer`], [`buffer_names`], [`delete_buffer`],
///   [`load_buffer`], [`save_buffer`]
/// - Keys: [`bind_key`], [`unbind_key`], [`key_bindings`],
///   [`typed_key_bindings`]
/// - Environment: [`environment`], [`environment_all`], [`set_environment`],
///   [`hide_environment`], [`unset_environment`]
/// - Formats and config: [`format`], [`source_file`], [`validate_layouts`]
/// - Shell: [`run_shell`], [`spawn_shell`]
/// - Channels: [`lock_channel`], [`unlock_channel`], [`signal_channel`],
///   [`wait_for_channel`], [`with_channel_lock`], [`try_with_channel_lock`]
/// - Prompts: [`prompt_history`], [`clear_prompt_history`]
/// - Access: [`access_rules`], [`grant_access`], [`revoke_access`]
///
/// **Things that need a terminal.** Draw a popup, menu, prompt, chooser,
/// window finder or pane numbers on an attached client. Popups, menus and
/// prompts fail without one; tmux accepts the chooser with no client, and pane
/// numbers from tmux 3.8, because each opens as a mode in a pane.
///
/// [`display_popup`], [`display_menu`], [`command_prompt`], [`choose`],
/// [`find_window`], [`display_panes`]
///
/// Anything tmux can do that is not here is reachable through [`cmd`], which
/// runs an arbitrary command and hands back its result, or [`chain`], which
/// dispatches several as one invocation that stops at the first failure and
/// cannot say which one failed.
///
/// [`new`]: Server::new
/// [`at`]: Server::at
/// [`builder`]: Server::builder
/// [`from_env`]: Server::from_env
/// [`temporary`]: Server::temporary
/// [`temporary_in`]: Server::temporary_in
/// [`with_temporary`]: Server::with_temporary
/// [`try_with_temporary`]: Server::try_with_temporary
/// [`is_alive`]: Server::is_alive
/// [`check_alive`]: Server::check_alive
/// [`generation`]: Server::generation
/// [`require_generation`]: Server::require_generation
/// [`resolved_tmux_executable`]: Server::resolved_tmux_executable
/// [`over_control_mode`]: Server::over_control_mode
/// [`owns_control_client`]: Server::owns_control_client
/// [`from_env_value`]: Server::from_env_value
/// [`shutdown`]: Server::shutdown
/// [`identity`]: Server::identity
/// [`socket_path`]: Server::socket_path
/// [`socket_name`]: Server::socket_name
/// [`config_file`]: Server::config_file
/// [`colors`]: Server::colors
/// [`tmux_executable`]: Server::tmux_executable
/// [`default_timeout`]: Server::default_timeout
/// [`capabilities`]: Server::capabilities
/// [`daemon_version`]: Server::daemon_version
/// [`session`]: Server::session
/// [`client`]: Server::client
/// [`session_by_key`]: Server::session_by_key
/// [`pane_by_key`]: Server::pane_by_key
/// [`session_by_id`]: Server::session_by_id
/// [`window_by_id`]: Server::window_by_id
/// [`pane_by_id`]: Server::pane_by_id
/// [`capture`]: Server::capture
/// [`sessions`]: Server::sessions
/// [`windows`]: Server::windows
/// [`panes`]: Server::panes
/// [`unique_panes`]: Server::unique_panes
/// [`clients`]: Server::clients
/// [`hierarchy`]: Server::hierarchy
/// [`has_session`]: Server::has_session
/// [`attached_sessions`]: Server::attached_sessions
/// [`QueryIteratorExt::matching`]: crate::tokio::query::QueryIteratorExt::matching
/// [`QueryIteratorExt::exactly_one`]: crate::tokio::query::QueryIteratorExt::exactly_one
/// [`QueryIteratorExt::one_or_none`]: crate::tokio::query::QueryIteratorExt::one_or_none
/// [`Filterable`]: crate::tokio::query::Filterable
/// [`Session::search_windows`]: crate::tokio::Session::search_windows
/// [`Window::search_panes`]: crate::tokio::Window::search_panes
/// [`SessionTree`]: crate::tokio::SessionTree
/// [`WindowTree`]: crate::tokio::WindowTree
/// [`Session::windows`]: crate::tokio::Session::windows
/// [`Window::panes`]: crate::tokio::Window::panes
/// [`Pane::window`]: crate::tokio::Pane::window
/// [`Pane::session`]: crate::tokio::Pane::session
/// [`Window::session`]: crate::tokio::Window::session
/// [`Session::active_window`]: crate::tokio::Session::active_window
/// [`Window::active_pane`]: crate::tokio::Window::active_pane
/// [`new_session`]: Server::new_session
/// [`find_or_create_session`]: Server::find_or_create_session
/// [`kill`]: Server::kill
/// [`lock_all`]: Server::lock_all
/// [`with_session`]: Server::with_session
/// [`try_with_session`]: Server::try_with_session
/// [`start`]: Server::start
/// [`Error`]: crate::tokio::Error
/// [`Error::AfterEffect`]: crate::tokio::Error::AfterEffect
/// [`ScopeError`]: crate::tokio::ScopeError
/// [`option_names`]: Server::option_names
/// [`options`]: Server::options
/// [`unset_option`]: Server::unset_option
/// [`set_global_option`]: Server::set_global_option
/// [`set_global_window_option`]: Server::set_global_window_option
/// [`typed_option`]: Server::typed_option
/// [`set_typed_option`]: Server::set_typed_option
/// [`typed_global_option`]: Server::typed_global_option
/// [`set_typed_global_option`]: Server::set_typed_global_option
/// [`typed_global_window_option`]: Server::typed_global_window_option
/// [`set_typed_global_window_option`]: Server::set_typed_global_window_option
/// [`set_option`]: Server::set_option
/// [`OptionValue`]: crate::tokio::OptionValue
/// [`set_hook`]: Server::set_hook
/// [`unset_hook`]: Server::unset_hook
/// [`set_hooks`]: Server::set_hooks
/// [`hooks`]: Server::hooks
/// [`hook`]: Server::hook
/// [`array_option`]: Server::array_option
/// [`set_array_option`]: Server::set_array_option
/// [`append_array_option`]: Server::append_array_option
/// [`unset_array_option`]: Server::unset_array_option
/// [`buffer`]: Server::buffer
/// [`set_buffer`]: Server::set_buffer
/// [`buffer_names`]: Server::buffer_names
/// [`delete_buffer`]: Server::delete_buffer
/// [`load_buffer`]: Server::load_buffer
/// [`save_buffer`]: Server::save_buffer
/// [`bind_key`]: Server::bind_key
/// [`unbind_key`]: Server::unbind_key
/// [`key_bindings`]: Server::key_bindings
/// [`typed_key_bindings`]: Server::typed_key_bindings
/// [`environment`]: Server::environment
/// [`environment_all`]: Server::environment_all
/// [`set_environment`]: Server::set_environment
/// [`hide_environment`]: Server::hide_environment
/// [`unset_environment`]: Server::unset_environment
/// [`format`]: Server::format
/// [`source_file`]: Server::source_file
/// [`validate_layouts`]: Server::validate_layouts
/// [`run_shell`]: Server::run_shell
/// [`spawn_shell`]: Server::spawn_shell
/// [`lock_channel`]: Server::lock_channel
/// [`unlock_channel`]: Server::unlock_channel
/// [`signal_channel`]: Server::signal_channel
/// [`wait_for_channel`]: Server::wait_for_channel
/// [`with_channel_lock`]: Server::with_channel_lock
/// [`try_with_channel_lock`]: Server::try_with_channel_lock
/// [`prompt_history`]: Server::prompt_history
/// [`clear_prompt_history`]: Server::clear_prompt_history
/// [`access_rules`]: Server::access_rules
/// [`grant_access`]: Server::grant_access
/// [`revoke_access`]: Server::revoke_access
/// [`display_popup`]: Server::display_popup
/// [`display_menu`]: Server::display_menu
/// [`command_prompt`]: Server::command_prompt
/// [`choose`]: Server::choose
/// [`find_window`]: Server::find_window
/// [`display_panes`]: Server::display_panes
/// [`cmd`]: Server::cmd
/// [`chain`]: Server::chain
///
/// # Examples
///
/// ```
/// use libtmux::tokio::{NewSession, Server};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// let name = format!("rustdoc-server-{}", std::process::id());
/// let server = Server::builder().socket_name(name.as_str()).build()?;
/// server.with_session(
///     NewSession::new(name)
///         .size(120, 40)
///         .command("exec /bin/sh"),
///     async |session| {
///         let sessions = server.sessions().await?;
///         assert!(sessions.iter().any(|found| found.id() == session.id()));
///         Ok(())
///     },
/// ).await?;
/// server.shutdown().await?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Server {
    core: Arc<Core>,
}

pub use libtmux_core::ChannelWait;

impl Server {
    pub(super) fn close_admission(&self) {
        self.core.close_admission();
    }

    /// Build a handle onto a connection an object already holds.
    ///
    /// Not feature-gated: a `Client` resolving what it is attached to needs a
    /// server to look ids up through, and that has nothing to do with control
    /// mode.
    pub(in crate::tokio) const fn from_core(core: Arc<Core>) -> Self {
        Self { core }
    }

    pub(in crate::tokio) async fn endpoint_version(&self) -> Result<TmuxVersion, Error> {
        self.core.endpoint_version().await
    }

    pub(in crate::tokio) async fn daemon_pid(&self) -> Result<CommandResult, Error> {
        self.core.daemon_pid().await
    }

    #[cfg(all(feature = "control-mode", feature = "plan"))]
    pub(in crate::tokio) fn native_source(&self) -> &Self {
        self.core.native_server().unwrap_or(self)
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) async fn spawn_control(
        &self,
        session: &SessionId,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<PersistentChild, Error> {
        self.core.spawn_control(session, deadline).await
    }

    /// Return the captured structural endpoint identity.
    ///
    /// # Examples
    ///
    /// ```
    /// let server = libtmux::tokio::Server::builder()
    ///     .socket_path("/tmp/libtmux-rs-test/identity-example.sock")
    ///     .build()?;
    /// assert_eq!(server.identity(), server.identity());
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// ```
    #[must_use]
    pub fn identity(&self) -> &ServerIdentity {
        self.core.configuration().identity()
    }

    /// Return the captured absolute socket path used for identity and dispatch.
    ///
    /// # Examples
    ///
    /// ```
    /// let server = libtmux::tokio::Server::builder()
    ///     .socket_path("/tmp/libtmux-rs-test/socket-example.sock")
    ///     .build()?;
    /// assert!(server.socket_path().is_absolute());
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// ```
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        self.identity().socket_path()
    }

    /// Return the socket name tmux is given as `-L`, if any.
    ///
    /// It is `None` when a socket path was given, and when nothing chose a
    /// socket, so that tmux picks the server itself.
    ///
    /// # Examples
    ///
    /// ```
    /// let server = libtmux::tokio::Server::builder().socket_name("example").build()?;
    /// assert_eq!(server.socket_name(), Some(std::ffi::OsStr::new("example")));
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// ```
    #[must_use]
    pub fn socket_name(&self) -> Option<&OsStr> {
        self.core.configuration().socket_name()
    }

    /// Return the captured config path, if configured.
    ///
    /// # Examples
    ///
    /// ```
    /// let server = libtmux::tokio::Server::builder()
    ///     .config_file("/tmp/libtmux-example.conf")
    ///     .build()?;
    /// assert_eq!(server.config_file(), Some(std::path::Path::new("/tmp/libtmux-example.conf")));
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// ```
    #[must_use]
    pub fn config_file(&self) -> Option<&Path> {
        self.core.configuration().config_file()
    }

    /// Return the configured tmux color mode.
    ///
    /// # Examples
    ///
    /// ```
    /// let server = libtmux::tokio::Server::builder().colors(256).build()?;
    /// assert_eq!(server.colors(), Some(256));
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// ```
    #[must_use]
    pub fn colors(&self) -> Option<u16> {
        self.core.configuration().colors()
    }

    /// Return the captured tmux executable value.
    ///
    /// # Examples
    ///
    /// ```
    /// let server = libtmux::tokio::Server::builder().tmux_executable("tmux").build()?;
    /// assert_eq!(server.tmux_executable(), std::ffi::OsStr::new("tmux"));
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// ```
    #[must_use]
    pub fn tmux_executable(&self) -> &OsStr {
        self.core.configuration().executable()
    }

    /// Resolve the configured tmux executable from the captured launch context.
    ///
    /// Bare names use the `PATH` captured by [`ServerBuilder::build`]. Relative
    /// paths use its captured working directory. The returned path preserves a
    /// configured wrapper or symlink rather than canonicalizing it.
    ///
    /// Returns `None` when the configured executable is not on the captured
    /// `PATH`, so a caller can tell "tmux is missing" from "tmux failed".
    ///
    /// # Examples
    ///
    /// ```
    /// // Any absolute path is resolved only if it is a runnable file, so this
    /// // example names one POSIX guarantees rather than tmux's own location,
    /// // which varies by platform.
    /// let server = libtmux::tokio::Server::builder()
    ///     .tmux_executable("/bin/sh")
    ///     .build()?;
    /// assert_eq!(
    ///     server.resolved_tmux_executable(),
    ///     Some(std::path::PathBuf::from("/bin/sh")),
    /// );
    ///
    /// let missing = libtmux::tokio::Server::builder()
    ///     .tmux_executable("tmux-that-is-not-installed")
    ///     .build()?;
    /// assert_eq!(missing.resolved_tmux_executable(), None);
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// ```
    #[must_use]
    pub fn resolved_tmux_executable(&self) -> Option<PathBuf> {
        self.core.configuration().resolved_executable()
    }

    /// Return the captured per-command timeout.
    ///
    /// # Examples
    ///
    /// ```
    /// let timeout = std::time::Duration::from_secs(7);
    /// let server = libtmux::tokio::Server::builder().default_timeout(timeout).build()?;
    /// assert_eq!(server.default_timeout(), timeout);
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// ```
    #[must_use]
    pub fn default_timeout(&self) -> Duration {
        self.core.configuration().timeout()
    }

    /// Detect and share capabilities for the configured tmux executable.
    ///
    /// Failed initialization is not cached and may be retried. This diagnostic
    /// also describes executables below the supported daemon minimum.
    ///
    /// # Errors
    ///
    /// Returns an error when the executable cannot be run, its version probe
    /// fails, or its output is invalid.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// let server = libtmux::tokio::Server::builder()
    ///     .socket_path("/tmp/libtmux-rs-test/capabilities-example-absent.sock")
    ///     .build()?;
    /// assert!(!server.capabilities().await?.tmux_version().raw().is_empty());
    /// server.shutdown().await?;
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn capabilities(&self) -> Result<&EngineCapabilities, Error> {
        self.core.capabilities().await
    }

    /// Query the running daemon's version without starting one.
    ///
    /// Each call uses the same `list-commands` query as [`Self::daemon_capabilities`].
    /// A routed handle queries its attached daemon. Use [`Self::capabilities`]
    /// to inspect the configured executable before starting a server.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ErrorKind::ServerGone`] for an absent daemon,
    /// [`Error::UnsupportedTmuxVersion`] or
    /// [`Error::UnrecognizedTmuxVersion`] for a daemon libtmux refuses,
    /// [`Error::InvalidVersionOutput`] or [`Error::VersionProbeFailed`] when
    /// no version can be read, and a transport error when tmux cannot be run.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future stops waiting for the reply. The executor reaps
    /// the native client. The query leaves command admission unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-server-daemon-version-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |_session| {
    /// let version = server.daemon_version().await?;
    /// assert!(version.meets(&libtmux::tokio::TmuxVersion::MIN_SUPPORTED));
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn daemon_version(&self) -> Result<TmuxVersion, Error> {
        self.core
            .discover_daemon_version()
            .await?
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
    /// # Cancel safety
    ///
    /// Dropping the future stops waiting for this read. It holds no
    /// mutation admission and the native executor reaps its client.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux::tokio::CapabilitySupport;
    ///
    /// # use libtmux::tokio::{NewSession, Server};
    /// # let runtime = tokio::runtime::Builder::new_current_thread()
    /// #     .enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-discover-tokio-{}", std::process::id());
    /// # let server = Server::builder().config_file("/dev/null")
    /// #     .socket_name(name.as_str()).build()?;
    /// # let session = NewSession::new("discovery").command("cat");
    /// # let result = server.try_with_session(session, async |_| {
    /// let report = server.daemon_capabilities().await?
    ///     .ok_or("absent daemon")?;
    /// let feature = report.feature("buffer-delete-named")
    ///     .ok_or("missing feature")?;
    /// let since = feature.definition().since();
    /// assert_eq!(
    ///     feature.support() == CapabilitySupport::Available,
    ///     report.tmux_version().has_behavior(&since),
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # }).await;
    /// # server.shutdown().await?;
    /// # result?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub async fn daemon_capabilities(
        &self,
    ) -> Result<Option<crate::tokio::DaemonCapabilities>, Error> {
        self.core
            .discover_daemon_version()
            .await
            .map(|version| version.map(crate::tokio::DaemonCapabilities::from_tmux_version))
    }

    /// Execute one raw logical tmux command.
    ///
    /// A non-zero process exit status is returned in [`CommandResult`]. The
    /// connected daemon must meet [`TmuxVersion::MIN_SUPPORTED`]; a cold
    /// endpoint checks the executable that would start it. A queue guard
    /// refuses a replacement with a different version before effects.
    /// Standalone `-V` and `-h` retain native executable diagnostics below the
    /// floor, including on a handle with an open control connection.
    ///
    /// # Errors
    ///
    /// Returns an error when the process cannot be started, captured, awaited,
    /// or is cancelled by timeout or shutdown. Invalid or unsupported daemon
    /// versions and failed version probes are errors before dispatch.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// let server = libtmux::tokio::Server::builder()
    ///     .socket_path("/tmp/libtmux-rs-test/command-example-absent.sock")
    ///     .build()?;
    /// let result = server.cmd(libtmux::tokio::Command::new("list-sessions")).await?;
    /// assert!(result.exit_code().is_some());
    /// server.shutdown().await?;
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn cmd(&self, command: Command) -> Result<CommandResult, Error> {
        self.core.execute(command).await
    }

    /// Validate every planned layout before scripts or tmux mutations.
    ///
    /// Each item pairs layout bytes with the required pane count. Classic
    /// layouts are checked for checksums, nonempty trees, unsigned fields and
    /// depth up to 256 nested groups. tmux owns geometry correction and pruning.
    /// JSON layouts require tmux 3.8 or newer; tmux validates their
    /// contents. The version check queries the daemon even when no layouts need a version
    /// check; a cold endpoint uses the selected executable. Unique name
    /// abbreviations are accepted.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidLayout`] for invalid syntax, ambiguous names or
    /// insufficient pane cells, [`Error::UnsupportedCapability`] for layouts
    /// unavailable on the daemon, [`Error::UnsupportedTmuxVersion`] below the
    /// core floor, or the version probe's transport/decode error.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # async fn validate(server: &libtmux::tokio::Server) -> Result<(), libtmux::tokio::Error> {
    /// use std::ffi::OsStr;
    /// server.validate_layouts([(OsStr::new("even-h"), 2)]).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn validate_layouts<'a>(
        &self,
        layouts: impl IntoIterator<Item = (&'a OsStr, usize)>,
    ) -> Result<(), Error> {
        let pending = crate::tokio::layout::prepare(layouts)?;
        crate::tokio::layout::resolve(&pending, &crate::tokio::layout::version(self).await?)?;
        Ok(())
    }

    /// Dispatch several commands as one `tmux a \; b` invocation.
    ///
    /// One process, one exit status, one merged stdout. tmux runs the chain up
    /// to the first failure and drops the remainder, so this trades the ability
    /// to tell *which* command failed for a single round trip. The merged
    /// result is identical whichever member failed: use it when the commands
    /// succeed or fail as a unit, and [`Server::cmd`] when you need to know
    /// where a failure happened.
    ///
    /// # Errors
    ///
    /// Returns an error when the process cannot be started, captured, awaited,
    /// or is cancelled by timeout or shutdown. A command tmux refuses is
    /// reported through the returned [`CommandResult`], not as an error.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::{Command, CommandChain};
    ///
    /// let server = libtmux::tokio::Server::builder()
    ///     .socket_path("/tmp/libtmux-rs-test/chain-example-absent.sock")
    ///     .build()?;
    /// let chain = CommandChain::new(Command::new("list-sessions"))
    ///     .then(Command::new("list-panes"));
    /// let result = server.chain(chain).await?;
    /// assert!(result.exit_code().is_some());
    /// server.shutdown().await?;
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn chain(&self, chain: CommandChain) -> Result<CommandResult, Error> {
        self.core.execute_chain(chain).await
    }

    /// Stop ordinary admission and drain client processes and scopes.
    ///
    /// Shutdown is idempotent and affects every clone of this server.
    /// It never stops the tmux daemon itself. Await it before dropping the
    /// Tokio runtime when deterministic reaping matters. With control mode
    /// enabled, it also closes persistent control connections owned by this
    /// server. Calling shutdown on a control-routed server drains the ordinary
    /// subprocess pool it shares with its source and sibling routes. The
    /// original sender and event receiver retain their borrowed connection.
    ///
    /// The scopes are those that own a session, a window, a pane or a program,
    /// such as [`Self::with_session`]. Let their callbacks finish or drop their
    /// futures before awaiting shutdown. A live callback can hold shutdown
    /// pending. Cleanup shares the ordinary subprocess limit and checks its
    /// daemon generation before it kills anything.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ShutdownPending`] if draining exceeds the one-second
    /// allowance. Admission stays closed. Keep the runtime alive and call
    /// this method again to await the same supervisors. Once they finish,
    /// each shutdown call reports the first ordinary subprocess cleanup failure
    /// and the first [`Error::ScopedCleanupFailed`] from an abandoned scope, if
    /// either occurred.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// let server = libtmux::tokio::Server::new()?;
    /// server.shutdown().await?;
    /// server.shutdown().await?;
    /// # Ok::<(), libtmux::tokio::Error>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn shutdown(&self) -> Result<(), Error> {
        crate::tokio::internal::operation::finish_shutdown(self.core.shutdown()).await
    }

    /// Create a detached session and return the identities tmux acknowledged.
    ///
    /// For a live handle, use [`Self::new_session_handle`]. To run a callback
    /// and then remove the session, use [`Self::with_session`].
    ///
    /// The receipt contains the session, first window, first pane and daemon
    /// generation from one action. It can survive a later hook, deadline or
    /// client failure through [`Error::creation_receipt`].
    ///
    /// # Errors
    ///
    /// Returns version, admission and transport failures, or the shared
    /// operation's classified creation failure. An absent or ambiguous receipt
    /// leaves the effect unknown and must not cause an automatic retry.
    ///
    /// # Cancel safety
    ///
    /// Dropping a submitted request asks its existing supervisor to terminate
    /// and reap the client. tmux may already have created the session. The
    /// owner retains any verified receipt while cleanup finishes.
    pub async fn new_session(
        &self,
        options: impl Into<NewSession>,
    ) -> Result<libtmux_core::CreatedSession, Error> {
        let deadline = self.core.operation_deadline();
        self.new_session_until(options.into(), deadline).await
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
    /// use libtmux::tokio::{Server, SessionOutcome};
    ///
    /// # async fn example(server: &Server) -> Result<(), Box<dyn std::error::Error>> {
    /// let outcome = server.find_or_create_session("build").await?;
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
    ///
    /// # Cancel safety
    ///
    /// Dropping the future asks the supervisor to stop and reap the client.
    /// tmux may already have created the session.
    pub async fn find_or_create_session(
        &self,
        request: impl Into<NewSession>,
    ) -> Result<SessionOutcome, Error> {
        let deadline = self.core.operation_deadline();
        let nonce = crate::tokio::internal::operation::nonce()?;
        let request = request.into();
        let arguments = request.find_or_create_arguments(nonce)?;
        let (reply, diagnostic) = self.session_reply(deadline, nonce, arguments).await?;
        reply
            .find_or_create_session(request, self.socket_path(), nonce, &diagnostic)
            .map_err(Into::into)
    }

    pub(in crate::tokio) async fn new_session_until(
        &self,
        options: NewSession,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<libtmux_core::CreatedSession, Error> {
        let nonce = crate::tokio::internal::operation::nonce()?;
        let (reply, diagnostic) = self
            .session_reply(deadline, nonce, options.ordinary_arguments(nonce))
            .await?;
        reply
            .ordinary_creation_with_diagnostic(options, self.socket_path(), nonce, &diagnostic)
            .map_err(Into::into)
    }

    async fn session_reply(
        &self,
        deadline: Option<tokio::time::Instant>,
        nonce: libtmux_core::CreationNonce,
        arguments: Vec<std::ffi::OsString>,
    ) -> Result<(libtmux_core::Reply, Vec<u8>), Error> {
        let operation = crate::tokio::internal::operation::OperationContext::creation(
            self.socket_path(),
            nonce,
            deadline,
        );
        let (result, late) = self
            .core
            .execute_operation(arguments, Command::new("new-session").summary(), operation)
            .await?;
        let status = result.exit_code();
        let (stdout, stderr) = result.into_streams();
        Ok((
            libtmux_core::Reply::new(status, stdout, stderr.len(), late),
            stderr,
        ))
    }

    /// Read owned observations of every session, window, pane or client.
    ///
    /// Both native clients return the same snapshot types. A snapshot keeps
    /// the field values from its listing after the daemon changes.
    ///
    /// # Errors
    ///
    /// Returns an error when the deadline expires or tmux cannot supply complete rows.
    pub async fn snapshots<S: libtmux_core::Snapshot>(&self) -> Result<Vec<S>, Error> {
        let deadline = self.core.operation_deadline();
        let version = match deadline {
            Some(end) => tokio::time::timeout_at(end, self.core.format_version())
                .await
                .map_err(|_| libtmux_core::Error::LateObservation {
                    operation: S::COMMAND,
                })??,
            None => self.core.format_version().await?,
        };
        let request = libtmux_core::SnapshotList::<S>::new(
            &version,
            crate::tokio::internal::operation::nonce()?,
        );
        let (result, late) = self
            .core
            .execute_operation(
                request.arguments(),
                Command::new(S::COMMAND.to_string()).summary(),
                crate::tokio::internal::operation::OperationContext::observation(deadline),
            )
            .await?;
        if let Some(error) = CommandResult::server_gone_for_observation(
            self.socket_path(),
            match S::COMMAND {
                libtmux_core::CommandKind::ListSessions => "list-sessions",
                libtmux_core::CommandKind::ListWindows => "list-windows",
                libtmux_core::CommandKind::ListPanes => "list-panes",
                libtmux_core::CommandKind::ListClients => "list-clients",
                _ => "snapshot listing",
            },
            &result,
            late,
        ) {
            return Err(error);
        }
        request
            .decode(
                result.exit_code(),
                result.stdout(),
                result.stderr().len(),
                late,
            )
            .map_err(Into::into)
    }

    /// Observe an exact pane's endpoint and daemon generation without attaching.
    ///
    /// # Errors
    ///
    /// Rejects missing or inconsistent pane metadata, unsupported versions,
    /// admission failures, interrupted clients and late observations.
    pub async fn observe_pane(
        &self,
        pane: crate::tokio::PaneId,
    ) -> Result<libtmux_core::PaneKey, Error> {
        let observed = self
            .observe_pane_until(pane, self.core.operation_deadline())
            .await?;
        Ok(observed.key().clone())
    }

    /// Capture viewport bytes only from the pane and generation named by a key.
    ///
    /// Metadata and capture share one deadline. The capture queue checks the
    /// daemon generation, pane, version and viewport extent before reading.
    /// Hook output after the viewport is excluded from the returned bytes.
    ///
    /// # Errors
    ///
    /// Rejects another endpoint, a replaced or absent pane, interrupted or late
    /// reads, failed hooks and incomplete viewport output. Failed reads never
    /// expose a partial screen through their error.
    pub async fn capture(&self, key: &libtmux_core::PaneKey) -> Result<Vec<u8>, Error> {
        self.capture_grid(key, false).await
    }

    async fn run_scoped_session<T, E>(
        &self,
        options: NewSession,
        operation: impl AsyncFnOnce(&Session) -> Result<T, E>,
    ) -> Result<T, crate::tokio::ScopeError<T, E>> {
        let lease = self
            .core
            .register_scope("with-session")
            .map_err(crate::tokio::ScopeError::Creation)?;
        let scope_executor = lease.as_ref().map(scoped::ScopeLease::tracker);
        let server = self.clone();
        scoped::run_tracked(
            "with-session",
            lease,
            async move {
                server
                    .create_scoped_session(options, async |receipt| {
                        scoped::on_scope_executor(
                            scope_executor,
                            server.cleanup_session_receipt(receipt),
                        )
                        .await
                    })
                    .await
            },
            Session::kill,
            operation,
        )
        .await
    }

    pub(in crate::tokio) async fn cleanup_session_receipt(
        &self,
        receipt: &libtmux_core::CreatedSession,
    ) -> Result<(), Error> {
        self.kill_created_session(receipt).await
    }

    /// Inspect the session identified by a creation receipt from either driver.
    ///
    /// The returned handle uses the receipt's daemon generation for later
    /// commands, including cleanup. Reading the receipt's three IDs costs no I/O.
    ///
    /// The handle retains the supplied receipt for [`Session::creation_receipt`].
    ///
    /// # Errors
    ///
    /// Fails on a different endpoint, a replaced daemon or a session that
    /// disappeared before its snapshot could be read.
    pub async fn inspect_session(
        &self,
        receipt: &libtmux_core::CreatedSession,
    ) -> Result<Session, Error> {
        self.core
            .require_same_server(receipt.pane().server_identity(), "inspect-session")?;
        let id = receipt.session();
        self.bound_to(receipt.generation())?
            .session_by_id(&id)
            .await?
            .map(|session| session.with_creation(receipt.clone()))
            .ok_or_else(|| {
                Error::from_object_gone(crate::tokio::ObjectKind::Session, id.to_string())
            })
    }

    fn for_peer(&self, peer: Option<&Core>, operation: &'static str) -> Result<Self, Error> {
        let Some(peer) = peer else {
            return Ok(self.clone());
        };
        self.core
            .require_same_server(peer.configuration().identity(), operation)?;
        let generation = peer
            .expected_generation()
            .ok_or(libtmux_core::Error::InvalidKey)?;
        self.bound_to(generation)
    }

    pub(in crate::tokio) fn bound_to(&self, generation: ServerGeneration) -> Result<Self, Error> {
        Ok(Self::from_core(Arc::new(self.core.bound_to(generation)?)))
    }

    /// Which tmux daemon is answering on this endpoint.
    ///
    /// tmux can reuse object IDs after a restart on the same socket. Handles
    /// obtained through discovery carry the generation. Their queue guard
    /// checks it again before a command uses the ID. The PID and start time
    /// cannot distinguish daemons that reuse a PID within the same second.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached, or answers with something
    /// that is not a pid and a start time this platform's `SystemTime` holds.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-server-generation-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |_session| {
    ///
    /// let generation = server.generation().await?;
    /// // Unchanged while the daemon is the same one.
    /// server.require_generation(generation).await?;
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn generation(&self) -> Result<ServerGeneration, Error> {
        let deadline = self.core.operation_deadline();
        let probe =
            libtmux_core::OrdinaryGenerationProbe::new(crate::tokio::internal::operation::nonce()?);
        let (result, late) = self
            .core
            .execute_operation(
                probe.arguments(),
                Command::new("run-shell").summary(),
                crate::tokio::internal::operation::OperationContext::observation(deadline),
            )
            .await?;
        if !late {
            if let Some(error @ Error::ServerGone { .. }) = result.refusal_for("server generation")
            {
                return Err(error);
            }
        }
        probe
            .decode(result.exit_code(), result.stdout(), result.stderr(), late)
            .map_err(Into::into)
    }

    /// Fail unless the daemon answering is still the one that was captured.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ServerGenerationChanged`] when a different daemon now
    /// holds this endpoint, or a transport error when tmux cannot be reached.
    pub async fn require_generation(&self, expected: ServerGeneration) -> Result<(), Error> {
        let found = self.generation().await?;
        if found == expected {
            return Ok(());
        }

        Err(Error::ServerGenerationChanged { expected, found })
    }

    /// Report whether a tmux daemon is answering at this endpoint.
    ///
    /// Every failure becomes `false`, including a missing executable. Use
    /// [`Server::check_alive`] when the difference matters.
    pub async fn is_alive(&self) -> bool {
        self.check_alive().await.is_ok()
    }

    /// Require a tmux daemon to be answering at this endpoint.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ServerGone`] when no daemon is answering, or another
    /// dispatch error when tmux cannot be asked.
    pub async fn check_alive(&self) -> Result<(), Error> {
        let result = self.cmd(Command::new("list-sessions")).await?;
        if result.success() {
            return Ok(());
        }

        Err(Error::from_refused_result("list-sessions", &result, None))
    }

    #[cfg(test)]
    pub(in crate::tokio) fn from_executor_for_test(
        executor: Arc<dyn crate::tokio::internal::executor::Executor>,
    ) -> Self {
        Self {
            core: Arc::new(Core::from_executor_for_test(executor)),
        }
    }

    /// Use an attached control connection for commands with bounded, unambiguous replies.
    ///
    /// Numeric projections and commands such as `send-keys` can share the connection.
    /// A command that waits, prints arbitrary text or cannot be encoded as a control
    /// line runs through an ordinary tmux client. A chain uses one route for all of
    /// its commands. Route selection happens before submission. A failed command
    /// is never submitted again on the other route.
    ///
    /// Ordinary commands use the configured executable and tmux's ordinary client
    /// context. Pass an explicit target when the selected session or pane matters.
    /// The daemon generation checked at attach applies on both routes. Standalone
    /// executable diagnostics such as `-V` run without contacting that daemon.
    ///
    /// The source and its routed servers share ordinary request IDs, admission
    /// and shutdown. Calling [`Server::shutdown`] on the routed server drains
    /// that pool and ends dispatch through the view. The caller can still use
    /// the independently held sender until the connection owner closes it.
    ///
    /// The sender's [reply timeout] bounds control replies. The server's
    /// [default timeout] bounds ordinary dispatch. A slow event consumer can
    /// receive a gap while the connection continues processing command replies.
    ///
    /// # Errors
    ///
    /// Returns an error when the sender belongs to another endpoint or the
    /// server expects another daemon generation. Also returns an error if the
    /// configured executable cannot report its version.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::control::ControlMode;
    ///
    /// # let name = format!("doc-server-over-control-mode-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// # let version = server.daemon_version().await?;
    /// # let eligible = version.has_behavior(&libtmux::tokio::since::CONTROL_ACQUISITION);
    /// # if !eligible {
    /// #     return Ok(());
    /// # }
    ///
    /// let (sender, events) = ControlMode::attach(server, session.id())
    ///     .await?
    ///     .split();
    /// let routed = server.over_control_mode(&sender).await?;
    ///
    /// let same = routed.session_by_id(session.id()).await?.ok_or("session disappeared")?;
    /// let pane = same.panes().await?.into_iter().next().ok_or("session has no pane")?;
    /// pane.send_line("true").await?;
    ///
    /// events.shutdown().await?;
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [reply timeout]: crate::tokio::control::ControlSender::reply_timeout
    /// [default timeout]: Server::default_timeout
    #[cfg(feature = "control-mode")]
    pub async fn over_control_mode(
        &self,
        sender: &crate::tokio::control::ControlSender,
    ) -> Result<Self, Error> {
        self.core
            .require_same_server(sender.identity(), "over_control_mode")?;
        if let Some(expected) = self.core.expected_generation() {
            if expected != sender.generation() {
                return Err(Error::ServerGenerationChanged {
                    expected,
                    found: sender.generation(),
                });
            }
        }
        let capabilities = self.core.capabilities().await?.clone();

        Ok(Self {
            core: Arc::new(self.core.over_control_mode(sender.clone(), capabilities)?),
        })
    }
}

impl PartialEq for Server {
    fn eq(&self, other: &Self) -> bool {
        self.identity() == other.identity()
    }
}

impl Eq for Server {}

impl Hash for Server {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.identity().hash(state);
    }
}

impl fmt::Debug for Server {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Server")
            .field("identity", self.identity())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {

    use std::os::unix::process::ExitStatusExt as _;
    use std::process::ExitStatus;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use tokio::sync::{Notify, watch};

    use super::{AccessMode, NewSession, Principal, Server, parse_access_rule};
    use crate::tokio::command::{CommandRequest, CommandResult, ProcessStatus};
    use crate::tokio::formats::{DecoderKind, FormatDescriptor, FormatPlan, ListProfile};
    use crate::tokio::internal::executor::{DispatchFuture, Executor, ShutdownFuture};
    use crate::tokio::{Error, ErrorKind, TmuxVersion};

    struct RefusingExecutor;

    #[derive(Clone, Copy)]
    enum SessionFollowup {
        DispatchError,
        EmptyListing,
    }

    struct ComposedSessionExecutor {
        calls: AtomicUsize,
        sessions_stdout: Vec<u8>,
        followup: SessionFollowup,
    }

    impl Executor for ComposedSessionExecutor {
        fn execute(&self, request: CommandRequest) -> DispatchFuture {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let sessions_stdout = self.sessions_stdout.clone();
            let followup = self.followup;
            DispatchFuture::new(async move {
                if call == 3 && matches!(followup, SessionFollowup::DispatchError) {
                    return Err(Error::from_overloaded(
                        request.request_id().get(),
                        request.summary().clone(),
                        1,
                    ));
                }

                let stdout = match call {
                    0 => b"tmux 3.7b\n".to_vec(),
                    1 => sessions_stdout,
                    2 | 3 => Vec::new(),
                    _ => panic!("one probe, one listing, one mutation, and one refresh"),
                };
                Ok(CommandResult::new(
                    request.request_id(),
                    request.summary().clone(),
                    ProcessStatus::from_exit_status(ExitStatus::from_raw(0)),
                    stdout,
                    Vec::new(),
                ))
            })
        }

        fn shutdown(&self) -> ShutdownFuture {
            ShutdownFuture::new(async { Ok(()) })
        }
    }

    fn default_format_value(descriptor: &FormatDescriptor) -> &'static [u8] {
        match descriptor.name() {
            "session_id" => b"$1",
            "window_id" => b"@1",
            "pane_id" => b"%1",
            "client_name" => b"client",
            _ => match descriptor.decoder() {
                DecoderKind::Ascii => b"ascii",
                DecoderKind::Text => b"text",
                DecoderKind::Bool
                | DecoderKind::U8
                | DecoderKind::U32
                | DecoderKind::U64
                | DecoderKind::I32
                | DecoderKind::Timestamp
                | DecoderKind::PaneProgress => b"0",
                DecoderKind::SessionId => b"$1",
                DecoderKind::WindowId => b"@1",
                DecoderKind::PaneId => b"%1",
                DecoderKind::PaneProgressState => b"normal",
            },
        }
    }

    fn session_listing_stdout() -> Vec<u8> {
        let version = TmuxVersion::parse_output(b"tmux 3.7b\n").expect("fixture version");
        let plan = FormatPlan::for_profile(ListProfile::Sessions, &version);
        let mut stdout = Vec::new();
        for descriptor in plan.descriptors_for_test() {
            for byte in default_format_value(descriptor) {
                if matches!(*byte, b'\\' | b'%' | b'=') {
                    stdout.push(b'\\');
                }
                stdout.push(*byte);
            }
            stdout.push(b'=');
        }
        stdout.push(b'\n');
        stdout
    }

    impl Executor for RefusingExecutor {
        fn execute(&self, request: CommandRequest) -> DispatchFuture {
            DispatchFuture::new(async move {
                assert_eq!(request.summary().sensitive_argument_count(), 1);
                Ok(CommandResult::new(
                    request.request_id(),
                    request.summary().clone(),
                    ProcessStatus::from_exit_status(ExitStatus::from_raw(1 << 8)),
                    Vec::new(),
                    b"sentinel-run-shell-output\n".to_vec(),
                ))
            })
        }

        fn shutdown(&self) -> ShutdownFuture {
            ShutdownFuture::new(async { Ok(()) })
        }
    }

    struct BlockingShutdownExecutor {
        closed: AtomicBool,
        shutdown_started: Notify,
        release: watch::Receiver<bool>,
    }

    impl Executor for BlockingShutdownExecutor {
        fn execute(&self, request: CommandRequest) -> DispatchFuture {
            let closed = self.closed.load(Ordering::SeqCst);
            DispatchFuture::new(async move {
                assert!(
                    closed,
                    "test dispatch occurs only after shutdown closes admission"
                );
                Err(Error::executor_shutdown(
                    request.request_id().get(),
                    request.summary().clone(),
                ))
            })
        }

        fn shutdown(&self) -> ShutdownFuture {
            self.closed.store(true, Ordering::SeqCst);
            self.shutdown_started.notify_one();
            let mut release = self.release.clone();
            ShutdownFuture::new(async move {
                while !*release.borrow() {
                    release
                        .changed()
                        .await
                        .expect("test release sender remains alive");
                }
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn aborting_one_server_shutdown_keeps_all_clones_closed_until_later_completion() {
        let (release_sender, release_receiver) = watch::channel(false);
        let executor = Arc::new(BlockingShutdownExecutor {
            closed: AtomicBool::new(false),
            shutdown_started: Notify::new(),
            release: release_receiver,
        });
        let server = Server::from_executor_for_test(executor.clone());
        let started = executor.shutdown_started.notified();
        let shutdown_server = server.clone();
        let shutdown = tokio::spawn(async move { shutdown_server.shutdown().await });
        started.await;
        shutdown.abort();
        assert!(
            shutdown
                .await
                .expect_err("shutdown task was aborted")
                .is_cancelled()
        );

        assert!(matches!(
            server
                .cmd(crate::tokio::Command::new("display-message"))
                .await,
            Err(Error::ExecutorShutdown { .. })
        ));
        release_sender
            .send(true)
            .expect("test release receiver remains alive");
        server
            .clone()
            .shutdown()
            .await
            .expect("later clone completes shutdown");
    }

    #[tokio::test]
    async fn explicit_shutdown_reports_pending_cleanup_and_can_be_awaited_again() {
        let (release, blocked) = watch::channel(false);
        let executor = Arc::new(BlockingShutdownExecutor {
            closed: AtomicBool::new(false),
            shutdown_started: Notify::new(),
            release: blocked,
        });
        let server = Server::from_executor_for_test(executor.clone());
        let error = tokio::time::timeout(
            libtmux_core::supervision::CLEANUP_ALLOWANCE * 3,
            server.shutdown(),
        )
        .await
        .expect("shutdown reports while cleanup is still pending")
        .expect_err("cleanup cannot finish before the supervisor is released");
        assert_eq!(error.kind(), ErrorKind::Timeout);
        assert!(matches!(error, Error::ShutdownPending));
        assert!(executor.closed.load(Ordering::SeqCst));
        release.send_replace(true);
        server.shutdown().await.expect("cleanup finished");
    }

    #[cfg(feature = "test-support")]
    #[tokio::test]
    async fn kill_distinguishes_a_refused_generation_from_a_stopped_endpoint() {
        let fixture = crate::tokio::test::TestServer::new()
            .await
            .expect("private daemon");
        let server = fixture.server();
        let generation = server.generation().await.expect("running generation");
        let stale = server
            .bound_to(crate::tokio::ServerGeneration::from_raw(
                generation.pid(),
                generation.unix_start_time().wrapping_sub(1),
            ))
            .expect("bind the previous observation");

        let result = stale.kill().await;
        assert_eq!(
            server
                .generation()
                .await
                .expect("daemons survive stale kills"),
            generation
        );
        let endpoint = Server::builder()
            .socket_path(fixture.socket_path())
            .build()
            .expect("same private endpoint");
        fixture.shutdown().await.expect("close private fixture");
        result.expect_err("tmux refused the stale generation");
        endpoint
            .kill()
            .await
            .expect("the endpoint is already stopped");
    }

    #[tokio::test]
    async fn run_shell_failure_withholds_sensitive_output() {
        let server = Server::from_executor_for_test(Arc::new(RefusingExecutor));

        let error = server
            .run_shell("sentinel-run-shell-command")
            .await
            .expect_err("the command is refused");
        let diagnostic = format!("{error:?} {error}");
        for secret in ["sentinel-run-shell-command", "sentinel-run-shell-output"] {
            assert!(!diagnostic.contains(secret), "{diagnostic}");
        }
    }

    #[tokio::test]
    async fn session_refresh_failure_after_rename_marks_the_completed_effect() {
        let executor = Arc::new(ComposedSessionExecutor {
            calls: AtomicUsize::new(0),
            sessions_stdout: session_listing_stdout(),
            followup: SessionFollowup::DispatchError,
        });
        let server = Server::from_executor_for_test(executor.clone())
            .bound_to(crate::tokio::ServerGeneration::from_raw(42, 1))
            .expect("the fixture daemon generation");
        let mut session = server
            .sessions()
            .await
            .expect("fixture session listing")
            .pop()
            .expect("one fixture session");

        let error = session
            .rename("renamed")
            .await
            .expect_err("refresh dispatch fails after rename succeeds");

        assert_eq!(executor.calls.load(Ordering::SeqCst), 4);
        assert_eq!(error.kind(), ErrorKind::PartialEffect);
        assert!(
            matches!(
                error,
                Error::AfterEffect { operation: "rename-session", source, .. }
                    if source.kind() == ErrorKind::Refused && source.is_transient()
            ),
            "the refresh error remains available as the source",
        );
    }

    #[tokio::test]
    async fn successful_session_step_requires_an_active_window_postcondition() {
        let executor = Arc::new(ComposedSessionExecutor {
            calls: AtomicUsize::new(0),
            sessions_stdout: session_listing_stdout(),
            followup: SessionFollowup::EmptyListing,
        });
        let server = Server::from_executor_for_test(executor.clone())
            .bound_to(crate::tokio::ServerGeneration::from_raw(42, 1))
            .expect("the fixture daemon generation");
        let session = server
            .sessions()
            .await
            .expect("fixture session listing")
            .pop()
            .expect("one fixture session");

        let error = session
            .next_window()
            .await
            .expect_err("an accepted step must leave an active window");

        assert_eq!(executor.calls.load(Ordering::SeqCst), 4);
        assert!(matches!(
            error,
            Error::AfterEffect { operation: "next-window", source, .. }
                if matches!(*source, Error::ObjectGone { .. })
        ));
    }

    #[test]
    fn new_session_options_redact_the_shell_command() {
        let secret = "sentinel-session-command";
        let options = NewSession::new("work").command(secret);
        assert!(!format!("{options:?}").contains(secret));

        let summary = crate::tokio::Command::new_session(&options, "#{session_id}").summary();
        assert_eq!(summary.sensitive_argument_count(), 1);
        assert!(!summary.to_string().contains(secret));
    }

    #[test]
    fn access_rule_lines_decode_both_the_legacy_and_the_group_acl_grammar() {
        // A release before group ACLs prints no principal marker at all, and
        // every row it can print names a user.
        let legacy_write = parse_access_rule("alice (W)").expect("legacy write row parses");
        assert_eq!(legacy_write.name(), "alice");
        assert_eq!(legacy_write.principal(), Principal::User);
        assert_eq!(legacy_write.mode(), AccessMode::Write);

        let legacy_read = parse_access_rule("bob (R)").expect("legacy read-only row parses");
        assert_eq!(legacy_read.principal(), Principal::User);
        assert_eq!(legacy_read.mode(), AccessMode::ReadOnly);

        // A release with group ACLs marks every row, owner included, so the
        // decoder must not assume the legacy shape just because a row is
        // read-write.
        let user_row = parse_access_rule("carol (U,W)").expect("compound user row parses");
        assert_eq!(user_row.name(), "carol");
        assert_eq!(user_row.principal(), Principal::User);
        assert_eq!(user_row.mode(), AccessMode::Write);

        let group_row = parse_access_rule("admins (G,R)").expect("compound group row parses");
        assert_eq!(group_row.name(), "admins");
        assert_eq!(group_row.principal(), Principal::Group);
        assert_eq!(group_row.mode(), AccessMode::ReadOnly);
    }

    /// An unrecognized `server-access -l` marker is reported through
    /// `Error::UnreadableAccessRule` rather than silently dropped: a
    /// listing with only such a row used to come back empty.
    #[test]
    fn an_unrecognized_access_rule_marker_is_reported_not_dropped() {
        let bad_principal = parse_access_rule("mallory (X,W)")
            .expect_err("an unknown principal letter is rejected");
        assert!(
            matches!(&bad_principal, Error::UnreadableAccessRule { marker, .. } if marker == "(X,W)"),
            "the refusal names the marker rather than silently dropping the row: \
             {bad_principal:?}",
        );
        assert_eq!(bad_principal.kind(), ErrorKind::Decode);

        let bad_mode =
            parse_access_rule("mallory (U,X)").expect_err("an unknown mode letter is rejected");
        assert!(matches!(
            &bad_mode,
            Error::UnreadableAccessRule { marker, .. } if marker == "(U,X)"
        ));

        let no_marker =
            parse_access_rule("mallory").expect_err("a line with no trailing marker is rejected");
        assert!(matches!(no_marker, Error::UnreadableAccessRule { .. }));
    }
}
