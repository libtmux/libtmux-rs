//! Session handles and their snapshot getters.

pub use libtmux_core::EnvironmentEntry;

mod program;
mod settings;

pub use program::{Program, ProgramOutput, ProgramOutputLimits, ProgramReport, ProgramStop};

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::SystemTime;

use crate::tokio::formats::TmuxText;
use crate::tokio::internal::core::Core;
use crate::tokio::internal::listing;
use crate::tokio::internal::scoped;
use crate::tokio::pane::Pane;
#[cfg(feature = "query")]
use crate::tokio::query::{FilterSchema, Filterable, ReadField};
#[cfg(feature = "query")]
use crate::tokio::snapshot::{Availability, FieldRef, SessionFields};
use crate::tokio::snapshot::{SessionInfo, stored_time};
use crate::tokio::target::SessionId;
use crate::tokio::window::Window;
use crate::tokio::{Command, CommandResult, Error, ObjectKind, TmuxArg};

/// One tmux session, together with the snapshot it was discovered with.
///
/// A `Session` is cheap to clone and shares its connection with the [`Server`]
/// that produced it, but owns its snapshot outright. Cloning therefore does
/// not share observed state: refreshing one clone leaves the others as they
/// were.
///
/// Getters are synchronous because they read the owned snapshot. Anything that
/// consults tmux is `async`.
///
/// # What is on here
///
/// The methods on a `Session` fall into a few groups:
///
/// **Finding the session you are in.** Resolve the session this process is
/// running in, from `TMUX_PANE` or from a value you pass. Both go through the
/// pane, report `Ok(None)` when tmux no longer has it, and fail when the value
/// is absent or not a pane ID.
///
/// [`from_env`], [`from_env_value`]
///
/// **Reading the snapshot.** Getters are synchronous: they read the snapshot
/// this handle owns and send nothing to tmux, so a value is as old as the
/// snapshot. Refreshing updates this handle in place or returns a new one,
/// leaves other handles with the snapshot they have, and fails with
/// [`Error::ObjectGone`] once the session no longer exists. With the `query`
/// feature, which is on by default, `get` reads any snapshot field, including
/// those with no getter.
///
/// - Identity: [`id`], [`name`], [`path`], [`Session::creation_receipt`]
/// - State: [`window_count`], [`attached_client_count`], [`is_attached`]
/// - Times: [`created`], [`last_attached`]
#[cfg_attr(feature = "query", doc = "- Any field: [`Session::get`]")]
/// - Refresh: [`refresh`], [`refreshed`]
///
/// **Windows and panes.** List the session's windows, or every pane in it; a
/// failed listing returns an error, not an empty list. `window` and
/// `window_at` report `Ok(None)` when nothing matches, and `active_window` does
/// so only when the session has gone, because a session always has an active
/// window. Moving to the next, previous or last window returns the one that
/// became active, and `Ok(None)` where there is none, which is not a failure;
/// `search_windows` needs the `query` feature, which is on by default.
///
/// - List: [`windows`], [`panes`], [`unique_panes`]
/// - Find one: [`window`], [`window_at`], [`active_window`]
#[cfg_attr(feature = "query", doc = "- Narrow: [`Session::search_windows`]")]
/// - Move: [`next_window`], [`previous_window`], [`last_window`]
///
/// **Changing things.** Create a window from [`NewWindowOptions`] or a bare
/// name, or run an operation in a window that is killed afterwards.
/// [`with_window`] flattens creation, operation and cleanup errors into
/// [`Error`], while [`try_with_window`] preserves separate causes and custom
/// error types in a `ScopeError`, and a cleanup failure carries
/// [`Error::AfterEffect`]. See [`try_with_window`] for cleanup after
/// interruption. Renaming updates this handle and killing consumes it, so every other
/// handle to the session goes stale; locking and detaching act on the attached
/// clients, and detaching succeeds when none is attached. A name is sent as
/// text, and only a [`TmuxArg::format`] value is expanded: see
/// [the crate documentation][crate#a-name-reaches-tmux-as-text].
///
/// - Windows: [`new_window`], [`with_window`], [`try_with_window`]
/// - Session: [`rename`], [`kill`]
/// - Clients: [`lock`], [`detach_clients`]
///
/// **Running a program.** Run a program in a window made for it and removed
/// afterwards. The executable and its arguments are a
/// [`PaneProgram`](crate::tokio::PaneProgram), which no shell reads.
/// `run_program` waits for the program and returns its exit and its output.
/// [`with_program`] lends the running [`Program`] to an operation that
/// waits for it, reads its output or asks it to stop, and [`try_with_program`]
/// keeps the operation's own error type. All three need tmux 3.6 or newer.
///
/// [`run_program`], [`with_program`], [`try_with_program`]
///
/// **Options and hooks.** Read and set options at this session's scope:
/// listings report what this session has set, not what it inherits, and
/// `typed_option` reads `Ok(None)` for an option that holds nothing here.
/// `set_typed_option` checks the value against tmux's option table before
/// anything is sent, `set_option` sends text and leaves tmux to refuse it, and
/// [`OptionValue`] says how the reads and writes fit together. A hook is an
/// array option: `hooks` lists only those holding something, and `hook` reads
/// one, `Ok(None)` when it holds nothing.
///
/// - Read: [`option_names`], [`options`], [`typed_option`]
/// - Write: [`set_typed_option`], [`set_option`], [`append_option`],
///   [`unset_option`]
/// - Hooks: [`set_hook`], [`unset_hook`], [`set_hooks`], [`hooks`], [`hook`]
///
/// **Environment.** Set variables for the processes this session starts;
/// panes already running keep the environment they were started with. tmux can
/// also hold a mark saying a process must not inherit a name at all, which is
/// not the same as absence: [`EnvironmentEntry`] keeps value and mark apart,
/// `hide_environment` sets the mark, and `unset_environment` deletes this
/// session's own entry and lets what tmux inherited show through. A read
/// returns `Ok(None)` only when tmux holds nothing under the name.
///
/// [`environment`], [`environment_all`], [`set_environment`],
/// [`hide_environment`], [`unset_environment`]
///
/// **Formats and messages.** Expand a tmux format in this session's context
/// and get the text back, or show a message to the clients viewing it. Both
/// read their text as a format, so command and recursive formats can run shell
/// commands, and `display` succeeds when nobody is watching.
///
/// [`format`], [`display`]
///
/// Anything tmux can do to a session that is not here is reachable through
/// [`cmd`], which runs an arbitrary command against it and hands back its
/// result.
///
/// [`from_env`]: Session::from_env
/// [`from_env_value`]: Session::from_env_value
/// [`id`]: Session::id
/// [`name`]: Session::name
/// [`path`]: Session::path
/// [`window_count`]: Session::window_count
/// [`attached_client_count`]: Session::attached_client_count
/// [`is_attached`]: Session::is_attached
/// [`created`]: Session::created
/// [`last_attached`]: Session::last_attached
/// [`refresh`]: Session::refresh
/// [`refreshed`]: Session::refreshed
/// [`windows`]: Session::windows
/// [`panes`]: Session::panes
/// [`unique_panes`]: Session::unique_panes
/// [`window`]: Session::window
/// [`window_at`]: Session::window_at
/// [`active_window`]: Session::active_window
/// [`next_window`]: Session::next_window
/// [`previous_window`]: Session::previous_window
/// [`last_window`]: Session::last_window
/// [`new_window`]: Session::new_window
/// [`with_window`]: Session::with_window
/// [`try_with_window`]: Session::try_with_window
/// [`run_program`]: Session::run_program
/// [`with_program`]: Session::with_program
/// [`try_with_program`]: Session::try_with_program
/// [`rename`]: Session::rename
/// [`kill`]: Session::kill
/// [`lock`]: Session::lock
/// [`detach_clients`]: Session::detach_clients
/// [`option_names`]: Session::option_names
/// [`options`]: Session::options
/// [`typed_option`]: Session::typed_option
/// [`set_typed_option`]: Session::set_typed_option
/// [`set_option`]: Session::set_option
/// [`append_option`]: Session::append_option
/// [`unset_option`]: Session::unset_option
/// [`set_hook`]: Session::set_hook
/// [`unset_hook`]: Session::unset_hook
/// [`set_hooks`]: Session::set_hooks
/// [`hooks`]: Session::hooks
/// [`hook`]: Session::hook
/// [`environment`]: Session::environment
/// [`environment_all`]: Session::environment_all
/// [`set_environment`]: Session::set_environment
/// [`hide_environment`]: Session::hide_environment
/// [`unset_environment`]: Session::unset_environment
/// [`format`]: Session::format
/// [`display`]: Session::display
/// [`cmd`]: Session::cmd
/// [`Error::ObjectGone`]: crate::tokio::Error::ObjectGone
/// [`Error::AfterEffect`]: crate::tokio::Error::AfterEffect
/// [`NewWindowOptions`]: crate::tokio::NewWindowOptions
/// [`OptionValue`]: crate::tokio::OptionValue
/// [`EnvironmentEntry`]: crate::tokio::EnvironmentEntry
///
/// [`Server`]: crate::tokio::Server
///
/// # Examples
///
/// ```
/// use libtmux::tokio::{NewSession, Server};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// let name = format!("rustdoc-session-{}", std::process::id());
/// let server = Server::builder().socket_name(name.as_str()).build()?;
/// server.with_session(
///     NewSession::new(name)
///         .size(120, 40)
///         .command("exec /bin/sh"),
///     async |session| {
///         // The name reads the stored snapshot; listing windows contacts tmux.
///         assert!(session.name().as_bytes().starts_with(b"rustdoc-session-"));
///         assert_eq!(session.windows().await?.len(), 1);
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
pub struct Session {
    pub(in crate::tokio) core: Arc<Core>,
    key: crate::tokio::SessionKey,
    info: SessionInfo,
    creation: Option<Arc<libtmux_core::CreatedSession>>,
}

impl Session {
    /// Borrow the immutable fields returned by the last listing.
    #[must_use]
    pub const fn snapshot(&self) -> &libtmux_core::SessionSnapshot {
        &self.info
    }

    /// Build a handle from a hydrated snapshot.
    pub(in crate::tokio) fn new(core: Arc<Core>, info: SessionInfo) -> Result<Self, Error> {
        let key = core.observed_key(info.session_id().clone())?;
        Ok(Self {
            core,
            key,
            info,
            creation: None,
        })
    }

    /// Return the original receipt for a session created or inspected by receipt.
    ///
    /// Cloning or refreshing the handle preserves the receipt. Handles from
    /// a listing or lookup return `None`, even for the same session.
    #[must_use]
    pub fn creation_receipt(&self) -> Option<&libtmux_core::CreatedSession> {
        self.creation.as_deref()
    }

    pub(in crate::tokio) fn with_creation(mut self, receipt: libtmux_core::CreatedSession) -> Self {
        self.creation = Some(Arc::new(receipt));
        self
    }

    /// The endpoint, daemon generation and ID that identify this session.
    #[must_use]
    pub const fn key(&self) -> &crate::tokio::SessionKey {
        &self.key
    }

    /// Find the session this process is running in.
    ///
    /// Resolved through the pane, because `TMUX_PANE` names exactly one pane
    /// while a server's `TMUX` value names the session that was current when
    /// the client attached, which may since have changed.
    ///
    /// `Ok(None)` means tmux no longer has that pane.
    ///
    /// # Errors
    ///
    /// Returns an error when `TMUX_PANE` is absent or is not a pane ID, or
    /// when the listing fails.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("libtmux-locating-session-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder()
    /// #     .socket_name(name.as_str()).config_file("/dev/null").build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// use libtmux::tokio::{Pane, Session};
    ///
    /// let pane = session.panes().await?.remove(0);
    ///
    /// // Standing in for the environment tmux gives a process it starts.
    /// let found = Session::from_env_value(server, Some(pane.id().as_ref())).await?;
    ///
    /// assert_eq!(found.expect("the session exists").id(), session.id());
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn from_env(server: &crate::tokio::Server) -> Result<Option<Self>, Error> {
        Self::from_env_value(server, std::env::var_os("TMUX_PANE")).await
    }

    /// Find a session from an explicit `TMUX_PANE` value.
    ///
    /// # Errors
    ///
    /// Returns an error when the value is absent or is not a pane ID, or when
    /// the listing fails.
    pub async fn from_env_value(
        server: &crate::tokio::Server,
        value: Option<impl AsRef<OsStr>>,
    ) -> Result<Option<Self>, Error> {
        let Some(pane) = Pane::from_env_value(server, value).await? else {
            return Ok(None);
        };

        server
            .bound_to(pane.key().generation())?
            .session_by_id(pane.session_id())
            .await
    }

    /// Return the tmux session identity.
    ///
    /// This is the `$`-prefixed id tmux assigns, which is stable across
    /// renames. It is always present.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-session-id-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    ///
    /// assert!(session.id().to_string().starts_with('$'));
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn id(&self) -> &SessionId {
        self.info.session_id()
    }

    /// Return the session name.
    ///
    /// Names are byte-preserving: tmux permits bytes that are not valid UTF-8,
    /// so this is [`TmuxText`] rather than `str`.
    #[must_use]
    pub fn name(&self) -> &TmuxText {
        self.info.session_name()
    }

    /// Return the session's working directory.
    #[must_use]
    pub fn path(&self) -> &TmuxText {
        self.info.session_path()
    }

    /// Return how many windows the session contains.
    #[must_use]
    pub fn window_count(&self) -> u32 {
        *self.info.session_windows()
    }

    /// Return how many clients are attached to the session.
    #[must_use]
    pub fn attached_client_count(&self) -> u32 {
        *self.info.session_attached()
    }

    /// Report whether any client is attached.
    ///
    /// A session tmux has never reported on is treated as unattached.
    #[must_use]
    pub fn is_attached(&self) -> bool {
        self.attached_client_count() > 0
    }

    /// Return when the session was created.
    ///
    /// tmux keeps whole seconds. `SessionFields::session_created` filters and
    /// reads the same field as the `i64` of Unix seconds tmux reports, because
    /// the query grammar compares integers.
    #[must_use]
    pub fn created(&self) -> SystemTime {
        stored_time(*self.info.session_created())
    }

    /// Return when a client last attached.
    ///
    /// This is `None` for a session that has never been attached, which is the
    /// ordinary state for one started with `new-session -d`. tmux keeps whole
    /// seconds. `SessionFields::session_last_attached` filters and reads the
    /// same field as the `i64` of Unix seconds tmux reports, because the query
    /// grammar compares integers.
    #[must_use]
    pub fn last_attached(&self) -> Option<SystemTime> {
        self.info
            .session_last_attached()
            .copied()
            .available()
            .map(stored_time)
    }

    /// List the windows linked into this session, preserving any failure.
    ///
    /// A window linked into other sessions appears here once, under this
    /// session's own index for it.
    ///
    /// # Errors
    ///
    /// Returns an error when the list command cannot run, or when its output
    /// cannot be decoded into snapshots.
    pub async fn windows(&self) -> Result<Vec<Window>, Error> {
        let target = self.id().to_string();
        let projections =
            listing::windows(&self.core, listing::Scope::Target(&target), None).await?;

        projections
            .into_iter()
            .map(|projection| Window::new(Arc::clone(&self.core), projection))
            .collect()
    }

    /// The windows under this session that a matcher accepts, reporting why
    /// if the listing fails.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses the listing.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::query::Filterable as _;
    ///
    /// # let name = format!("doc-session-search-windows-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// session.new_window("build").await?;
    ///
    /// let fields = libtmux::tokio::Window::filter_fields();
    /// let found = session.search_windows(&fields.window_name.eq("build")).await?;
    /// assert_eq!(found.len(), 1);
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "query")]
    pub async fn search_windows<M: crate::tokio::query::Matcher<Window>>(
        &self,
        matcher: M,
    ) -> Result<Vec<Window>, Error> {
        use crate::tokio::query::QueryIteratorExt as _;

        let all = self.windows().await?;
        Ok(all.iter().matching(matcher).cloned().collect())
    }

    /// Move to the next window, and return it.
    ///
    /// `None` when there is no next window, which a session holding one
    /// window never has. That is an ordinary state rather than a failure, so
    /// it is reported as absence; an error means tmux could not be reached or
    /// refused the move for some other reason.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses the move.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-session-next-window-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    ///
    /// // One window, so there is nowhere to go and nothing broke.
    /// assert!(session.next_window().await?.is_none());
    ///
    /// session.new_window("second").await?;
    /// assert!(session.next_window().await?.is_some());
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn next_window(&self) -> Result<Option<Window>, Error> {
        self.step("next-window").await
    }

    /// Move to the previous window, and return it.
    ///
    /// `None` when there is none; see [`Self::next_window`].
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses the move.
    pub async fn previous_window(&self) -> Result<Option<Window>, Error> {
        self.step("previous-window").await
    }

    /// Move to the window that was active before this one, and return it.
    ///
    /// `None` when nothing else has been active yet; see
    /// [`Self::next_window`].
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses the move.
    pub async fn last_window(&self) -> Result<Option<Window>, Error> {
        self.step("last-window").await
    }

    /// Run one window move and report what became active.
    async fn step(&self, command: &'static str) -> Result<Option<Window>, Error> {
        let target = self.id().to_string();
        let result = self
            .core
            .execute(Command::new(command).arg("-t").arg(&target))
            .await?;
        if !result.success() {
            let stderr = result.stderr_lossy();
            if crate::tokio::error::NO_SUCH_NEIGHBOUR.contains(&stderr.trim_end()) {
                return Ok(None);
            }
            return Err(Error::from_refused_result(
                command,
                &result,
                Some(OsStr::new(&target)),
            ));
        }

        let active = self
            .active_window()
            .await
            .map_err(|error| error.after_effect(command))?;
        active
            .ok_or_else(|| {
                Error::from_object_gone(ObjectKind::Session, target).after_effect(command)
            })
            .map(Some)
    }
    /// Return the session's active window.
    ///
    /// # Errors
    ///
    /// Returns an error when the window listing fails. A session always has an
    /// active window, so `Ok(None)` means the session disappeared between the
    /// snapshot and this call.
    pub async fn active_window(&self) -> Result<Option<Window>, Error> {
        Ok(self.windows().await?.into_iter().find(Window::is_active))
    }

    /// List every pane in this session, preserving any failure.
    ///
    /// Returns one observation per window link in this session. Use
    /// [`Session::unique_panes`] when physical pane deduplication matters.
    ///
    /// # Errors
    ///
    /// Returns an error when the list command cannot run, or when its output
    /// cannot be decoded into snapshots.
    pub async fn panes(&self) -> Result<Vec<Pane>, Error> {
        let target = self.id().to_string();
        let projections =
            listing::panes(&self.core, listing::Scope::SessionTarget(&target), None).await?;

        projections
            .into_iter()
            .map(|projection| Pane::new(Arc::clone(&self.core), projection))
            .collect()
    }

    /// List each underlying physical pane in this session once, including panes in linked windows.
    ///
    /// Preserves tmux's first-seen ordering while deduplicating by [`Pane::key`],
    /// matching [`super::Server::unique_panes`]. Use [`Session::panes`] when
    /// each link placement matters.
    ///
    /// # Errors
    ///
    /// Returns an error when the list command cannot run, or when its output
    /// cannot be decoded into snapshots.
    pub async fn unique_panes(&self) -> Result<Vec<Pane>, Error> {
        let mut panes = self.panes().await?;
        let mut seen = HashSet::new();
        panes.retain(|pane| seen.insert(pane.key().clone()));
        Ok(panes)
    }
    /// Replace this handle's snapshot with the session's current state.
    ///
    /// The listing requests only this session's ID. Clones keep their own
    /// snapshots. If the read fails, this handle keeps its old snapshot too.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ObjectGone`] when the session no longer exists, or a
    /// listing error when tmux could not be read.
    pub async fn refresh(&mut self) -> Result<&mut Self, Error> {
        let info = listing::sessions(&self.core, Some(self.id()))
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| Error::from_object_gone(ObjectKind::Session, self.id().to_string()))?;

        self.info = info;
        Ok(self)
    }

    /// Return a new handle holding the session's current state.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ObjectGone`] when the session no longer exists, or a
    /// listing error when tmux could not be read.
    pub async fn refreshed(&self) -> Result<Self, Error> {
        let mut refreshed = self.clone();
        refreshed.refresh().await?;
        Ok(refreshed)
    }

    /// Create a window in this session and return it.
    ///
    /// A name given as text reaches tmux as that text, `#` included. Only a
    /// name built with [`TmuxArg::format`], through [`NewWindowOptions::new`],
    /// is expanded as a format, so `#(command)` in one runs a shell command.
    /// See [the crate documentation][crate#a-name-reaches-tmux-as-text].
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command or its output cannot be
    /// decoded. A later hook or refresh can fail after creation. Inspect
    /// [`Error::created_window`] for its verified receipt before deciding
    /// whether to repeat the request.
    pub async fn new_window(&self, options: impl Into<NewWindowOptions>) -> Result<Window, Error> {
        let server = crate::tokio::Server::from_core(Arc::clone(&self.core));
        let receipt = server.new_window(self.key(), options).await?;
        server.inspect_window(&receipt).await
    }

    /// Rename the session and update this handle.
    ///
    /// A name given as text reaches tmux as that text, `#` included. Only a
    /// [`TmuxArg::format`] value is expanded as a format, so `#(command)` in
    /// one runs a shell command. See
    /// [the crate documentation][crate#a-name-reaches-tmux-as-text].
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the name, which includes one that
    /// is empty or already taken.
    pub async fn rename(&mut self, name: impl Into<TmuxArg>) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "rename-session",
            Command::new("rename-session")
                .arg("-t")
                .arg(self.id().to_string())
                .arg("--")
                .arg(name.into().into_os_string()),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("rename-session"))?;
        Ok(self)
    }

    /// Kill the session.
    ///
    /// This consumes the handle: every other handle to the same session is now
    /// stale, and refreshing one reports [`Error::ObjectGone`].
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn kill(self) -> Result<(), Error> {
        listing::mutate_guarded(
            &self.core,
            "kill-session",
            Command::new("kill-session")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }

    /// Run a raw tmux command against this session.
    ///
    /// The escape hatch for anything this crate does not wrap. `-t` is placed
    /// after the subcommand for you, because tmux stops reading flags at the
    /// first positional: a target appended after one is taken as text, and the
    /// command then succeeds having acted on something else.
    ///
    /// A non-zero exit status comes back in the [`CommandResult`] rather than
    /// as an error, the same as [`crate::tokio::Server::cmd`].
    ///
    /// # Errors
    ///
    /// Returns an error if the client cannot start, read the result or reap the child.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-session-cmd-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    ///
    /// let result = session
    ///     .cmd(libtmux::tokio::Command::new("display-message").arg("-p").arg("#{session_name}"))
    ///     .await?;
    /// assert_eq!(result.stdout_lossy().trim(), session.name().to_string_lossy());
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn cmd(&self, command: Command) -> Result<CommandResult, Error> {
        self.core
            .execute(command.targeting(self.id().to_string()))
            .await
    }

    /// Expand a tmux format string in this session's context.
    ///
    /// This returns `display-message` output instead of showing it in front of
    /// a person with [`Self::display`]. See [`crate::tokio::Server::format`] for the
    /// shell boundary around command and recursive formats.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses the format.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-session-format-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    ///
    /// let expanded = session.format("#{session_name}").await?;
    /// assert_eq!(expanded.to_string_lossy(), session.name().to_string_lossy());
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn format(&self, template: &str) -> Result<TmuxText, Error> {
        let result = self
            .cmd(
                Command::new("display-message")
                    .arg("-p")
                    .arg("--")
                    .arg(OsString::from(template)),
            )
            .await?;
        if !result.success() {
            return Err(Error::from_refused_result(
                "display-message",
                &result,
                Some(OsStr::new(&self.id().to_string())),
            ));
        }

        // `-p` ends its output with a newline that frames it rather than
        // belonging to the expansion.
        let stdout = result.stdout();
        Ok(TmuxText::from(
            stdout.strip_suffix(b"\n").unwrap_or(stdout).to_vec(),
        ))
    }

    /// Show a message on the clients viewing this session.
    ///
    /// The showing half of tmux's `display-message`. Nothing is returned
    /// because nothing is read: use [`Self::format`] to get text back.
    /// Succeeds when nobody is watching, having shown it to nobody.
    /// Like [`Self::format`], this interprets the message as a tmux format;
    /// command and recursive formats can run shell commands.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses the message.
    pub async fn display(&self, message: &str) -> Result<(), Error> {
        let result = self
            .cmd(
                Command::new("display-message")
                    .arg("--")
                    .arg(OsString::from(message)),
            )
            .await?;
        if result.success() {
            return Ok(());
        }

        Err(Error::from_refused_result(
            "display-message",
            &result,
            Some(OsStr::new(&self.id().to_string())),
        ))
    }

    /// Lock every client attached to this session.
    ///
    /// tmux runs the `lock-command` to lock, so what a locked client shows is
    /// that command's business rather than this one's.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses the lock.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-session-lock-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    ///
    /// // Locking a session nobody is attached to is accepted and does nothing.
    /// session.lock().await?;
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn lock(&self) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "lock-session",
            Command::new("lock-session")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }

    /// Detach every client attached to this session.
    ///
    /// Succeeds when no client was attached. tmux reports that as a failure,
    /// but the state this asks for -- nobody attached to this session -- is
    /// already true, and a caller that has to tell "detached them" from
    /// "there was nobody" can compare [`crate::tokio::Server::clients`] before and
    /// after.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses the detach for
    /// any other reason.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-session-detach-clients-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    ///
    /// // The new session is detached, so this succeeds with no clients to detach.
    /// session.detach_clients().await?;
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn detach_clients(&self) -> Result<(), Error> {
        let target = self.id().to_string();
        let result = self
            .core
            .execute(Command::new("detach-client").arg("-s").arg(&target))
            .await?;
        if result.success() {
            return Ok(());
        }

        // tmux says this when it has no client to act on, which is the state
        // the caller was asking for.
        let stderr = result.stderr_lossy();
        if stderr.trim_end() == crate::tokio::error::NO_CURRENT_CLIENT {
            return Ok(());
        }

        Err(Error::from_refused_result(
            "detach-client",
            &result,
            Some(OsStr::new(&target)),
        ))
    }

    /// Create a window, run an operation with it, then kill it.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] when creation, the operation, or cleanup fails.
    /// Cleanup errors carry [`Error::AfterEffect`] because creation succeeded.
    /// Use [`Self::try_with_window`] when returning a custom error type `E` or
    /// recovering `T` after a cleanup failure.
    ///
    /// # Cancel safety
    ///
    /// While the runtime is alive, a supervisor attempts cleanup for an
    /// acknowledged window even when the caller drops the future or panics, and
    /// [`Server::shutdown`](crate::tokio::Server::shutdown) waits for it.
    /// The `tracing` feature records cleanup failures when the caller is gone.
    pub async fn with_window<T>(
        &self,
        options: impl Into<NewWindowOptions>,
        operation: impl AsyncFnOnce(&Window) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.try_with_window(options, operation)
            .await
            .map_err(crate::tokio::ScopeError::into_error)
    }

    /// Create a window, run a custom-error operation with it, then kill it.
    ///
    /// [`crate::tokio::ScopeError`] retains creation, operation and cleanup failures
    /// separately. If operation and cleanup both fail, both original errors
    /// are returned. Cleanup errors carry [`Error::AfterEffect`] because
    /// creation succeeded.
    ///
    /// # Errors
    ///
    /// Returns [`crate::tokio::ScopeError`] when creation, the operation, or cleanup
    /// fails. The operation's error needs no conversion into [`Error`].
    ///
    /// When a failed acquisition carries a verified window receipt, cleanup
    /// uses that receipt. If cleanup also fails, `ScopeError::Creation` holds
    /// [`Error::OperationAndCleanup`] with both original errors.
    /// An interrupted creation without a receipt may have an unknown effect
    /// and leave an unidentified window; no cleanup by ID is attempted.
    ///
    /// # Cancel safety
    ///
    /// While the runtime is alive, a supervisor attempts cleanup for an
    /// acknowledged window even when the caller drops the future or panics, and
    /// [`Server::shutdown`](crate::tokio::Server::shutdown) waits for it.
    /// The `tracing` feature records cleanup failures when the caller is gone.
    pub async fn try_with_window<T, E>(
        &self,
        options: impl Into<NewWindowOptions>,
        operation: impl AsyncFnOnce(&Window) -> Result<T, E>,
    ) -> Result<T, crate::tokio::ScopeError<T, E>> {
        let session = self.clone();
        let options = options.into();
        scoped::run_in(
            &self.core,
            "with-window",
            async move {
                let result = session.new_window(options).await;
                let Err(primary) = result else {
                    return result;
                };
                let Some(receipt) = primary.created_window() else {
                    return Err(primary);
                };
                let server = crate::tokio::Server::from_core(Arc::clone(&session.core));
                let cleanup = server.kill_created_window(receipt).await;
                Error::after_cleanup(Err(primary), cleanup)
            },
            Window::kill,
            operation,
        )
        .await
    }

    /// Find this session's window with the given name.
    ///
    /// Names are compared as bytes. A session can hold several windows with
    /// one name, in which case the first in tmux's order is returned.
    ///
    /// # Errors
    ///
    /// Returns an error when the window listing fails.
    pub async fn window(&self, name: impl AsRef<[u8]>) -> Result<Option<Window>, Error> {
        let name = name.as_ref();

        Ok(self
            .windows()
            .await?
            .into_iter()
            .find(|window| window.name() == name))
    }

    /// Find this session's window at the given index.
    ///
    /// # Errors
    ///
    /// Returns an error when the window listing fails.
    pub async fn window_at(&self, index: i32) -> Result<Option<Window>, Error> {
        // An index is an integer, so tmux can match it and return one row.
        let target = self.id().to_string();
        let projections = listing::windows(
            &self.core,
            listing::Scope::Target(&target),
            Some(listing::By::Index(index)),
        )
        .await?;

        projections
            .into_iter()
            .next()
            .map(|projection| Window::new(Arc::clone(&self.core), projection))
            .transpose()
    }
}

/// Sessions compare by endpoint, daemon generation and session ID.
///
/// Equal-looking ids on different servers are different sessions, and two
/// handles for the same session remain equal even when their snapshots were
/// taken at different times.
impl PartialEq for Session {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Session {}

impl Hash for Session {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

/// Renders identity only, never snapshot text.
///
/// Session names can carry arbitrary bytes from the user's environment, so
/// they stay out of diagnostics.
impl fmt::Debug for Session {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Session")
            .field("id", &self.id())
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "query")]
impl libtmux_core::snapshot::SnapshotFields for Session {
    fn stored_field(&self, name: &str) -> Option<Availability<FieldRef<'_>>> {
        self.stored(name)
    }
}

#[cfg(feature = "query")]
impl Session {
    /// Read one field of this session's snapshot, named by the handle that
    /// filters it.
    ///
    /// Every field in [`SessionFields`] reads this way, including those with no
    /// getter of their own. Nothing is sent to tmux, so the value is as old as
    /// the snapshot. The result says why a field holds no value: see
    /// [`Availability`].
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::query::Filterable as _;
    /// use libtmux::tokio::{Availability, Session};
    ///
    /// # let name = format!("doc-session-get-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let fields = Session::filter_fields();
    ///
    /// // Nobody is attached, so nobody is attached twice.
    /// assert_eq!(session.get(fields.session_many_attached), Availability::Available(false));
    /// assert_eq!(session.get(fields.session_id), Availability::Available(session.id()));
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn get<F: ReadField<Self>>(&self, field: F) -> Availability<F::Value<'_>> {
        field.__read(self).unwrap_or(Availability::Absent)
    }

    /// Return the stored field tmux names `name`.
    pub(in crate::tokio) fn stored(&self, name: &str) -> Option<Availability<FieldRef<'_>>> {
        self.info.stored(name)
    }
}

/// Filtering a session uses the same handles as the snapshot beneath it.
///
/// Matching and validation delegate to that snapshot, so an expression can
/// only name fields the catalog knows. The companion is re-parameterized to
/// [`Session`] so the type a listing returns is the type an expression
/// filters.
#[cfg(feature = "query")]
impl Filterable for Session {
    type Fields = SessionFields<Self>;

    const FILTER_TARGET: &'static str = <SessionInfo as Filterable>::FILTER_TARGET;

    fn filter_fields() -> Self::Fields {
        Self::Fields::for_target(Self::FILTER_TARGET)
    }

    fn __filter_matches(&self, predicate: &crate::tokio::query::__private::Predicate) -> bool {
        self.info.__filter_matches(predicate)
    }

    fn __filter_validate(
        predicate: &crate::tokio::query::__private::Predicate,
    ) -> Result<(), crate::tokio::query::FilterExpressionError> {
        <SessionInfo as Filterable>::__filter_validate(predicate)
    }
}

#[cfg(feature = "query")]
impl FilterSchema for Session {
    fn __filter_schema() -> crate::tokio::query::__private::FilterSchemaDescriptor {
        <SessionInfo as FilterSchema>::__filter_schema()
    }
}

pub use libtmux_core::{NewWindow as NewWindowOptions, WindowPlacement};

/// Renders the session id, which is what a tmux target wants.
impl fmt::Display for Session {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.id())
    }
}

#[cfg(test)]
mod option_tests {
    use super::NewWindowOptions;

    #[test]
    fn new_window_options_redact_process_inputs() {
        let secret = "sentinel-window-process";
        let options = NewWindowOptions::new("work")
            .environment("TOKEN", secret)
            .command(secret);
        assert!(!format!("{options:?}").contains(secret));

        let summary = options
            .command_for_target("$1".as_ref(), "#{window_id}")
            .summary();
        assert_eq!(summary.sensitive_argument_count(), 2);
        assert!(!summary.to_string().contains(secret));
    }
}
