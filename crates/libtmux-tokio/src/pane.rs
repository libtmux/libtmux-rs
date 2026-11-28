//! Pane handles and their snapshot getters.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use crate::formats::TmuxText;
use crate::internal::core::Core;
use crate::internal::listing;
#[cfg(feature = "query")]
use crate::query::{FilterSchema, Filterable, ReadField};
use crate::session::Session;
use crate::snapshot::PaneProjection;
#[cfg(feature = "query")]
use crate::snapshot::{Availability, FieldRef, PaneFields, PaneInfo};
use crate::target::{PaneId, SessionId, WindowId};
use crate::version::TmuxVersion;
use crate::window::Respawn;
use crate::window::Window;
use crate::{Command, CommandResult, Error, ObjectKind, TmuxArg};

mod observe;
mod settings;

const fn pane_mode_is_active(count: u32) -> bool {
    count > 0
}

/// One tmux pane, as reached through one window link.
///
/// A pane belongs to exactly one window, but that window can be linked into
/// several sessions. The handle retains the link it was discovered through so
/// traversal back up the hierarchy lands where the caller came from.
///
/// # What is on here
///
/// The methods on a `Pane` fall into a few groups:
///
/// **Finding the pane you are in.** Resolve the pane this process is running
/// in, through `TMUX_PANE` or through a value you pass. Both report `Ok(None)`
/// when tmux no longer has that pane, and fail when the value is absent or not
/// a pane ID.
///
/// [`from_env`], [`from_env_value`]
///
/// **Reading the snapshot.** Getters are synchronous: they read the snapshot
/// this handle owns and send nothing to tmux, so a value is as old as the
/// snapshot. `current_path` is `None` when tmux reported none, which a pane
/// straight from `split` can do until its process has started. `pid` is
/// `None` when tmux reports none, as 3.8 does after the process has exited, and
/// a value is not evidence the process is alive: `is_dead` says that, and only
/// when `remain-on-exit` keeps the pane. Refreshing updates this handle in place or
/// returns a new one and fails with [`Error::ObjectGone`] when the pane no
/// longer exists; `get` reads any snapshot field, including those with no
/// getter, and needs the `query` feature, which is on by default.
///
/// - Identity: [`id`], [`window_id`], [`window_index`], [`session_id`],
///   [`index`]
/// - Process: [`current_command`], [`current_path`], [`pid`], [`tty`],
///   [`is_dead`]
/// - Geometry: [`width`], [`height`], [`left`], [`top`], [`is_at_top`],
///   [`is_at_bottom`], [`is_at_left`], [`is_at_right`]
/// - State: [`title`], [`is_active`], [`is_in_mode`], [`is_input_disabled`],
///   [`is_synchronized`], [`is_piped`]
/// - Any field: [`get`]
/// - Refresh: [`refresh`], [`refreshed`]
///
/// **Window and session.** Both re-read tmux rather than the snapshot, so a
/// rename or a move since discovery shows as it is now. `window` reports
/// `Ok(None)` when the pane has no resolvable containing window, and `session`
/// when the session is gone. A window can be linked into several sessions, so
/// `session` is the one this handle was reached through, not the pane's only
/// one.
///
/// [`window`], [`session`]
///
/// **Sending input.** Text goes to the pane as if typed, and it is marked
/// sensitive, so it never reaches `Debug`, an error, or a tracing span.
/// `send_keys` sends it literally, so a key name such as `C-c` is typed rather
/// than interpreted; `send_key_names` takes tmux's key vocabulary and fails on
/// a name tmux does not recognize; `send_line` sends the text and Enter as one
/// dispatch, so a dropped future cannot leave a line typed and not submitted.
/// A retry can type the line twice.
///
/// - Keys: [`send_keys`], [`send_key_names`], [`send_line`], [`send_prefix`]
/// - Paste: [`paste_buffer`]
/// - Clear: [`clear_history`]
///
/// **Reading output.** `capture` reads the visible screen as [`TmuxText`] lines,
/// because a terminal can print any bytes. `capture_with` reaches into
/// scrollback, and `capture_lines` also reports the shell prompts tmux marked,
/// which needs tmux 3.7 and reports none unless the shell emits OSC 133.
/// With the `control-mode` feature, `stream_output` subscribes to new pane
/// output. If its queue overflows, the reader receives a gap error and the
/// connection keeps draining. `pipe` copies output to a shell command, and tmux
/// expands that command as a format, so a `%` is a time conversion.
///
/// - Capture: [`capture`], [`capture_with`], [`capture_lines`]
/// - Stream: [`stream_output`], [`stream_output_with_limits`]
/// - Pipe: [`pipe`]
///
/// **Waiting.** A wait polls every 120ms, looks before it first sleeps, and
/// reads scrollback with wrapped lines joined. Running out of time is
/// [`PaneWait::TimedOut`], not an error, and a pane whose process ends answers
/// [`PaneWait::Dead`] rather than running to the deadline. `wait_for_text`
/// matches a literal needle, `wait_until` takes a predicate over the lines, and
/// `wait_for_quiet` waits for a silence.
///
/// [`wait_for_text`], [`wait_until`], [`wait_for_quiet`]
///
/// **Splitting and arranging.** `split` divides the pane you name, where
/// `Window::split` divides whichever is active, and it fails when the pane is
/// too small. `break_out` and `join_into` consume the handle, because the
/// pane's window changes; `join_into` fails for a pane in its own window, and
/// `swap_with` and `join_into` return [`Error::ServerMismatch`] for a pane on
/// another server. Zooming is one toggle, and `resize_by` moves one edge by a
/// number of cells.
///
/// - Add: [`split`]
/// - Move: [`break_out`], [`join_into`], [`swap_with`]
/// - Size: [`resize`], [`resize_by`], [`toggle_zoom`]
/// - Focus: [`select`]
/// - Title: [`set_title`]
///
/// **Modes.** Copy mode is entered with `copy_mode`. `exit_mode` leaves any
/// mode and leaves a pane in no mode alone rather than refusing it.
///
/// [`copy_mode`], [`exit_mode`], [`clock_mode`]
///
/// **Restarting and ending.** `respawn` restarts the pane's command in place,
/// and under [`Respawn::OnlyIfDead`] it fails while the command is still
/// running. Killing consumes the handle, and killing a window's last pane
/// closes the window.
///
/// [`respawn`], [`kill`]
///
/// **Options and hooks.** Read and set options at this pane's scope: listings
/// report what this pane has set, not what it inherits, and `typed_option`
/// reads `Ok(None)` for an option that holds nothing here.
/// `set_typed_option` checks the value against tmux's option table before
/// anything is sent, `set_option` sends text and leaves tmux to refuse it, and
/// [`OptionValue`] says how the reads and writes fit together. tmux does not
/// enumerate the hooks set on a pane, so there is no listing: read one by name
/// with `hook`, which gives `Ok(None)` when it holds nothing.
///
/// - Read: [`option_names`], [`options`], [`typed_option`]
/// - Write: [`set_typed_option`], [`set_option`], [`append_option`],
///   [`unset_option`]
/// - Hooks: [`set_hook`], [`unset_hook`], [`hook`]
///
/// **Formats and messages.** Expand a tmux format in this pane's context and
/// get the text back, or show a message to the clients viewing its window. Both
/// read their text as a format, so command and recursive formats can run shell
/// commands, and `display` succeeds when nobody is watching.
///
/// [`format`], [`display`]
///
/// Anything tmux can do to a pane that is not here is reachable through
/// [`cmd`], which runs an arbitrary command against it and hands back its
/// result.
///
/// [`from_env`]: Pane::from_env
/// [`from_env_value`]: Pane::from_env_value
/// [`id`]: Pane::id
/// [`window_id`]: Pane::window_id
/// [`window_index`]: Pane::window_index
/// [`session_id`]: Pane::session_id
/// [`index`]: Pane::index
/// [`current_command`]: Pane::current_command
/// [`current_path`]: Pane::current_path
/// [`pid`]: Pane::pid
/// [`tty`]: Pane::tty
/// [`is_dead`]: Pane::is_dead
/// [`width`]: Pane::width
/// [`height`]: Pane::height
/// [`left`]: Pane::left
/// [`top`]: Pane::top
/// [`is_at_top`]: Pane::is_at_top
/// [`is_at_bottom`]: Pane::is_at_bottom
/// [`is_at_left`]: Pane::is_at_left
/// [`is_at_right`]: Pane::is_at_right
/// [`title`]: Pane::title
/// [`is_active`]: Pane::is_active
/// [`is_in_mode`]: Pane::is_in_mode
/// [`is_input_disabled`]: Pane::is_input_disabled
/// [`is_synchronized`]: Pane::is_synchronized
/// [`is_piped`]: Pane::is_piped
/// [`get`]: Pane::get
/// [`refresh`]: Pane::refresh
/// [`refreshed`]: Pane::refreshed
/// [`window`]: Pane::window
/// [`session`]: Pane::session
/// [`send_keys`]: Pane::send_keys
/// [`send_key_names`]: Pane::send_key_names
/// [`send_line`]: Pane::send_line
/// [`send_prefix`]: Pane::send_prefix
/// [`paste_buffer`]: Pane::paste_buffer
/// [`clear_history`]: Pane::clear_history
/// [`capture`]: Pane::capture
/// [`capture_with`]: Pane::capture_with
/// [`capture_lines`]: Pane::capture_lines
/// [`stream_output`]: Pane::stream_output
/// [`stream_output_with_limits`]: Pane::stream_output_with_limits
/// [`pipe`]: Pane::pipe
/// [`wait_for_text`]: Pane::wait_for_text
/// [`wait_until`]: Pane::wait_until
/// [`wait_for_quiet`]: Pane::wait_for_quiet
/// [`split`]: Pane::split
/// [`break_out`]: Pane::break_out
/// [`join_into`]: Pane::join_into
/// [`swap_with`]: Pane::swap_with
/// [`resize`]: Pane::resize
/// [`resize_by`]: Pane::resize_by
/// [`toggle_zoom`]: Pane::toggle_zoom
/// [`select`]: Pane::select
/// [`set_title`]: Pane::set_title
/// [`copy_mode`]: Pane::copy_mode
/// [`exit_mode`]: Pane::exit_mode
/// [`clock_mode`]: Pane::clock_mode
/// [`respawn`]: Pane::respawn
/// [`kill`]: Pane::kill
/// [`option_names`]: Pane::option_names
/// [`options`]: Pane::options
/// [`typed_option`]: Pane::typed_option
/// [`set_typed_option`]: Pane::set_typed_option
/// [`set_option`]: Pane::set_option
/// [`append_option`]: Pane::append_option
/// [`unset_option`]: Pane::unset_option
/// [`set_hook`]: Pane::set_hook
/// [`unset_hook`]: Pane::unset_hook
/// [`hook`]: Pane::hook
/// [`format`]: Pane::format
/// [`display`]: Pane::display
/// [`cmd`]: Pane::cmd
/// [`Error::ObjectGone`]: crate::Error::ObjectGone
/// [`Error::ServerMismatch`]: crate::Error::ServerMismatch
/// [`PaneWait::TimedOut`]: crate::PaneWait::TimedOut
/// [`PaneWait::Dead`]: crate::PaneWait::Dead
/// [`Respawn::OnlyIfDead`]: crate::Respawn::OnlyIfDead
/// [`OptionValue`]: crate::OptionValue
/// [`TmuxText`]: crate::TmuxText
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// let guard = libtmux_tokio::test::TestServer::new().await?;
/// let session = guard.session("work").await?;
/// let window = session.active_window().await?.expect("a session has a window");
/// let pane = window.active_pane().await?.expect("a window has a pane");
///
/// pane.send_line("echo hello").await?;
///
/// // Capture returns `TmuxText`, because a pane can print any bytes.
/// let lines = pane.capture().await?;
/// assert!(!lines.is_empty());
///
/// guard.shutdown().await?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Pane {
    pub(crate) core: Arc<Core>,
    key: crate::PaneKey,
    creation: Option<libtmux_core::CreatedPane>,
    projection: PaneProjection,
}

fn send_line_command(target: &PaneId, mut text: OsString) -> Command {
    text.push("\r");
    Command::new("send-keys")
        .arg("-t")
        .arg(target.to_string())
        .arg("-l")
        .arg("--")
        .sensitive_arg(text)
}

impl Pane {
    /// Borrow the immutable fields returned by the last listing.
    #[must_use]
    pub const fn snapshot(&self) -> &libtmux_core::PaneSnapshot {
        self.projection.pane()
    }

    /// Build a handle from a hydrated projection.
    pub(crate) fn new(core: Arc<Core>, projection: PaneProjection) -> Result<Self, Error> {
        let key = core.observed_key(projection.pane().pane_id().clone())?;
        Ok(Self {
            core,
            key,
            projection,
            creation: None,
        })
    }

    /// The endpoint, daemon generation and ID that identify this pane.
    #[must_use]
    pub const fn key(&self) -> &crate::PaneKey {
        &self.key
    }

    /// The receipt retained by a handle returned from a pane split.
    #[must_use]
    pub const fn creation_receipt(&self) -> Option<&libtmux_core::CreatedPane> {
        self.creation.as_ref()
    }

    pub(crate) fn with_creation(mut self, receipt: libtmux_core::CreatedPane) -> Self {
        self.creation = Some(receipt);
        self
    }

    /// Find the pane this process is running in.
    ///
    /// tmux sets `TMUX_PANE` in every process it starts, so a program running
    /// inside a pane can locate itself without being told which one it is.
    /// Pair it with [`crate::Server::from_env`], which reads the server from
    /// the same place.
    ///
    /// `Ok(None)` means tmux no longer has that pane, which is possible when
    /// the value came from an environment that outlived it.
    ///
    /// # Errors
    ///
    /// Returns an error when `TMUX_PANE` is absent or is not a pane ID, or
    /// when the pane listing fails.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let guard = libtmux_tokio::test::TestServer::new().await?;
    /// # let server = guard.server();
    /// use libtmux_tokio::Pane;
    ///
    /// let receipt = server.new_session("locating").await?;
    /// let session = server.inspect_session(&receipt).await?;
    /// let expected = session.panes().await?.remove(0);
    ///
    /// // Standing in for the environment tmux gives a process it starts.
    /// let found = Pane::from_env_value(server, Some(expected.id().as_ref())).await?;
    ///
    /// assert_eq!(found.expect("the pane exists").id(), expected.id());
    /// # guard.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn from_env(server: &crate::Server) -> Result<Option<Self>, Error> {
        Self::from_env_value(server, std::env::var_os("TMUX_PANE")).await
    }

    /// Find a pane from an explicit `TMUX_PANE` value.
    ///
    /// # Errors
    ///
    /// Returns an error when the value is absent or is not a pane ID, or when
    /// the pane listing fails.
    pub async fn from_env_value(
        server: &crate::Server,
        value: Option<impl AsRef<OsStr>>,
    ) -> Result<Option<Self>, Error> {
        server
            .pane_by_id(&parse_env_id(value.as_ref().map(AsRef::as_ref))?)
            .await
    }

    /// Return the tmux pane identity.
    #[must_use]
    pub const fn id(&self) -> &PaneId {
        self.projection.pane().pane_id()
    }

    /// Return the window that contains this pane.
    #[must_use]
    pub const fn window_id(&self) -> &WindowId {
        self.projection.link_identity().window_id()
    }

    /// Return the window index for the session through which this pane was
    /// reached.
    #[must_use]
    pub const fn window_index(&self) -> i32 {
        self.projection.link_identity().window_index()
    }

    /// Return the session this handle reached the pane through.
    ///
    /// A pane reached through a linked window can report a different session
    /// depending on which link discovery followed.
    #[must_use]
    pub const fn session_id(&self) -> &SessionId {
        self.projection.link_identity().session_id()
    }

    /// Return the pane's index within its window.
    #[must_use]
    pub fn index(&self) -> u32 {
        *self.projection.pane().pane_index()
    }

    /// Return the command currently running in the pane.
    #[must_use]
    pub fn current_command(&self) -> Option<&TmuxText> {
        self.projection.pane().pane_current_command().available()
    }

    /// Return the pane's working directory.
    ///
    /// `None` when tmux reported none, which a pane straight from
    /// [`Self::split`] can do until its process has started; [`Self::refresh`]
    /// asks again. Reading `pane_current_path` through [`Self::get`] says
    /// which kind of missing it is.
    #[must_use]
    pub fn current_path(&self) -> Option<&TmuxText> {
        self.projection.pane().pane_current_path().available()
    }

    /// Return the pane title.
    #[must_use]
    pub fn title(&self) -> &TmuxText {
        self.projection.pane().pane_title()
    }

    /// Return the pane's controlling terminal.
    #[must_use]
    pub fn tty(&self) -> &TmuxText {
        self.projection.pane().pane_tty()
    }

    /// Return the process id of the pane's foreground process.
    ///
    /// `None` for a pane with no process: tmux 3.8 reports `#{pane_pid}` as
    /// an empty string once the pane's process has exited (`remain-on-exit`
    /// keeps such a pane instead of closing it). A value is not evidence the
    /// process is still alive, on any release: every release before 3.8
    /// keeps reporting the exited process's own pid rather than clearing the
    /// field, and a pid can be reused once its process is gone. Check
    /// [`Self::is_dead`] for liveness; do not infer it from this.
    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        self.projection.pane().pane_pid().available().copied()
    }

    /// Return the pane width in cells.
    #[must_use]
    pub fn width(&self) -> u32 {
        *self.projection.pane().pane_width()
    }

    /// Return the pane height in cells.
    #[must_use]
    pub fn height(&self) -> u32 {
        *self.projection.pane().pane_height()
    }

    /// Return the pane's left edge, in cells from its window's own left edge.
    #[must_use]
    pub fn left(&self) -> i32 {
        *self.projection.pane().pane_left()
    }

    /// Return the pane's top edge, in cells from its window's own top edge.
    #[must_use]
    pub fn top(&self) -> i32 {
        *self.projection.pane().pane_top()
    }

    /// Report whether this pane is the active one in its window.
    #[must_use]
    pub fn is_active(&self) -> bool {
        *self.projection.pane().pane_active()
    }

    /// Report whether the pane touches the top edge of its window.
    ///
    /// The four edge predicates are what tell a caller a directional move has
    /// nowhere to go: a pane at the top has no neighbour above it, so
    /// selecting one would wrap or fail rather than move.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux_tokio::{SplitDirection, SplitOptions};
    ///
    /// let guard = libtmux_tokio::test::TestServer::new().await?;
    /// let session = guard.session("edges").await?;
    /// let mut window = session.active_window().await?.expect("a window");
    ///
    /// // One pane fills the window, so it touches every edge.
    /// let only = window.active_pane().await?.expect("a pane");
    /// assert!(only.is_at_top() && only.is_at_bottom());
    ///
    /// // Splitting below leaves the original touching the top and not the
    /// // bottom, and the new one the other way round.
    /// let lower = window.split(SplitOptions::new(SplitDirection::Below)).await?;
    /// let upper = window
    ///     .panes()
    ///     .await?
    ///     .into_iter()
    ///     .find(|pane| pane.id() != lower.id())
    ///     .expect("the original pane");
    ///
    /// assert!(upper.is_at_top() && !upper.is_at_bottom());
    /// assert!(lower.is_at_bottom() && !lower.is_at_top());
    ///
    /// guard.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn is_at_top(&self) -> bool {
        *self.projection.pane().pane_at_top()
    }

    /// Report whether the pane touches the bottom edge of its window.
    ///
    /// See [`Self::is_at_top`] for what the edge predicates are for.
    #[must_use]
    pub fn is_at_bottom(&self) -> bool {
        *self.projection.pane().pane_at_bottom()
    }

    /// Report whether the pane touches the left edge of its window.
    ///
    /// See [`Self::is_at_top`] for what the edge predicates are for.
    #[must_use]
    pub fn is_at_left(&self) -> bool {
        *self.projection.pane().pane_at_left()
    }

    /// Report whether the pane touches the right edge of its window.
    ///
    /// See [`Self::is_at_top`] for what the edge predicates are for.
    #[must_use]
    pub fn is_at_right(&self) -> bool {
        *self.projection.pane().pane_at_right()
    }

    /// Report whether the pane's process has exited while the pane remains.
    ///
    /// This is only observable when `remain-on-exit` keeps the pane open.
    #[must_use]
    pub fn is_dead(&self) -> bool {
        *self.projection.pane().pane_dead()
    }

    /// Report whether tmux has disabled input for this pane.
    #[must_use]
    pub fn is_input_disabled(&self) -> bool {
        *self.projection.pane().pane_input_off()
    }

    /// Report whether this pane has synchronized input enabled.
    #[must_use]
    pub fn is_synchronized(&self) -> bool {
        *self.projection.pane().pane_synchronized()
    }

    /// Report whether tmux is copying this pane's output to a command.
    ///
    /// [`Self::pipe`] toggles when given no command, so a caller who lost track
    /// of whether it is on cannot ask by calling it again -- that would turn it
    /// off, or start a second one. This says which state the pane is in.
    ///
    /// The value arrives with every pane listing already, so reading it costs
    /// nothing beyond the listing a caller has done anyway.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// let guard = libtmux_tokio::test::TestServer::new().await?;
    /// let session = guard.session("piped").await?;
    /// let mut pane = session.panes().await?.remove(0);
    ///
    /// assert!(!pane.is_piped());
    ///
    /// pane.pipe(Some("cat >/dev/null")).await?;
    /// pane.refresh().await?;
    /// assert!(pane.is_piped());
    ///
    /// pane.pipe(None::<String>).await?;
    /// pane.refresh().await?;
    /// assert!(!pane.is_piped());
    /// # guard.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn is_piped(&self) -> bool {
        *self.projection.pane().pane_pipe()
    }

    /// Report whether the pane is in copy mode or another pane mode.
    ///
    /// tmux reports this as a count rather than a flag, so any nonzero value
    /// means the pane has a mode open.
    #[must_use]
    pub fn is_in_mode(&self) -> bool {
        pane_mode_is_active(*self.projection.pane().pane_in_mode())
    }

    /// Replace this handle's snapshot with the pane's current state.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ObjectGone`] when the pane no longer exists, or a
    /// listing error when tmux could not be read.
    pub async fn refresh(&mut self) -> Result<&mut Self, Error> {
        let target = self.id().to_string();
        let projection = listing::panes(&self.core, listing::Scope::Target(&target), None)
            .await?
            .into_iter()
            .find(|projection| projection.pane().pane_id() == self.id())
            .ok_or_else(|| Error::from_object_gone(ObjectKind::Pane, self.id().to_string()))?;

        self.projection = projection;
        Ok(self)
    }

    /// Return a new handle holding the pane's current state.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ObjectGone`] when the pane no longer exists, or a
    /// listing error when tmux could not be read.
    pub async fn refreshed(&self) -> Result<Self, Error> {
        let mut refreshed = self.clone();
        refreshed.refresh().await?;
        Ok(refreshed)
    }

    /// Return the window that contains this pane.
    ///
    /// This re-reads tmux, so a window renamed or moved since discovery is
    /// reported as it is now. `Ok(None)` means the pane no longer has a
    /// resolvable containing window.
    /// For a linked window, tmux chooses the session context for the pane-ID
    /// target rather than preserving this handle's cached session link.
    ///
    /// # Errors
    ///
    /// Returns an error when the parent lookup fails.
    pub async fn window(&self) -> Result<Option<Window>, Error> {
        listing::window_for_pane(&self.core, self.id())
            .await?
            .map(|projection| Window::new(Arc::clone(&self.core), projection))
            .transpose()
    }

    /// Return the session this pane was reached through.
    ///
    /// This re-reads tmux rather than the snapshot, so a session renamed or
    /// removed since discovery is reported as it is now. `Ok(None)` means the
    /// session no longer exists.
    ///
    /// A window can be linked into several sessions, so this is the session
    /// this handle was reached through rather than the pane's only one; the
    /// pane itself belongs to exactly one window.
    ///
    /// # Errors
    ///
    /// Returns an error when the session listing fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # async fn example(pane: &libtmux_tokio::Pane) -> Result<(), libtmux_tokio::Error> {
    /// if let Some(session) = pane.session().await? {
    ///     println!("{}", session.name().to_string_lossy());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn session(&self) -> Result<Option<Session>, Error> {
        let infos = listing::sessions(&self.core, None).await?;

        infos
            .into_iter()
            .find(|info| info.session_id() == self.session_id())
            .map(|info| Session::new(Arc::clone(&self.core), info))
            .transpose()
    }

    /// Split this pane, putting a new one beside it.
    ///
    /// [`Window::split`] divides whichever pane is active; this divides the
    /// one you name, which is what building a layout needs.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the split, which includes a pane
    /// too small to divide.
    ///
    /// A failing `after-split-window` hook can leave the new pane in the
    /// window without returning its ID. Inspect the window before retrying.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let guard = libtmux_tokio::test::TestServer::new().await?;
    /// # let server = guard.server();
    /// use libtmux_tokio::{PaneSize, SplitDirection, SplitOptions};
    ///
    /// let receipt = server.new_session("split-from-pane").await?;
    /// let session = server.inspect_session(&receipt).await?;
    /// let pane = session.panes().await?.remove(0);
    ///
    /// let above = pane
    ///     .split(
    ///         SplitOptions::new(SplitDirection::Above)
    ///             .size(PaneSize::Percent(30))
    ///             .command("sleep 300"),
    ///     )
    ///     .await?;
    ///
    /// assert_ne!(above.id(), pane.id());
    /// assert_eq!(above.window_id(), pane.window_id());
    /// # guard.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn split(&self, options: impl Into<crate::SplitOptions>) -> Result<Self, Error> {
        let server = crate::Server::from_core(Arc::clone(&self.core));
        let receipt = server.split_pane(self.key(), options).await?;
        server.inspect_pane(&receipt).await
    }

    /// Move one edge of the pane by a number of cells.
    ///
    /// This is the form a keybinding uses: "two rows taller" rather than a
    /// size computed from the current one. A pane that is alone in its window
    /// has no edge to move, and tmux accepts the request without doing
    /// anything.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the resize.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let guard = libtmux_tokio::test::TestServer::new().await?;
    /// # let server = guard.server();
    /// use libtmux_tokio::{ResizeDirection, SplitDirection, SplitOptions};
    ///
    /// let receipt = server.new_session("resized-pane").await?;
    /// let session = server.inspect_session(&receipt).await?;
    /// let pane = session.panes().await?.remove(0);
    /// pane.split(SplitOptions::new(SplitDirection::Below).command("sleep 300")).await?;
    ///
    /// let mut pane = pane.refreshed().await?;
    /// let before = pane.height();
    /// pane.resize_by(ResizeDirection::Down, 2).await?;
    ///
    /// assert_eq!(pane.height(), before + 2);
    /// # guard.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn resize_by(
        &mut self,
        direction: crate::ResizeDirection,
        cells: u32,
    ) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "resize-pane",
            Command::new("resize-pane")
                .arg("-t")
                .arg(self.id().to_string())
                .arg(direction.flag())
                .arg(cells.to_string()),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("resize-pane"))?;
        Ok(self)
    }

    /// Zoom the pane to fill its window, or restore it if it already fills it.
    ///
    /// tmux models this as one toggle rather than two operations, and
    /// [`Window::is_zoomed`] reports which way it went.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the request.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let guard = libtmux_tokio::test::TestServer::new().await?;
    /// # let server = guard.server();
    /// use libtmux_tokio::{SplitDirection, SplitOptions};
    ///
    /// let receipt = server.new_session("zoomed").await?;
    /// let session = server.inspect_session(&receipt).await?;
    /// let pane = session.panes().await?.remove(0);
    /// pane.split(SplitOptions::new(SplitDirection::Below).command("sleep 300")).await?;
    ///
    /// let mut pane = pane.refreshed().await?;
    /// pane.toggle_zoom().await?;
    /// assert!(pane.window().await?.expect("the window").is_zoomed());
    ///
    /// pane.toggle_zoom().await?;
    /// assert!(!pane.window().await?.expect("the window").is_zoomed());
    /// # guard.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn toggle_zoom(&mut self) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "resize-pane",
            Command::new("resize-pane")
                .arg("-t")
                .arg(self.id().to_string())
                .arg("-Z"),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("resize-pane"))?;
        Ok(self)
    }

    /// Send keys to the pane as if typed.
    ///
    /// The text is sent literally with tmux's `-l` flag, so key names such as
    /// `C-c` are typed rather than interpreted. Use [`Pane::send_key_names`]
    /// for tmux's key vocabulary.
    ///
    /// The text is marked sensitive, so it never reaches `Debug`, an error, or
    /// a tracing span: a pane is where passwords get typed.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn send_keys(&self, keys: impl Into<OsString>) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "send-keys",
            Command::new("send-keys")
                .arg("-t")
                .arg(self.id().to_string())
                .arg("-l")
                .arg("--")
                .sensitive_arg(keys.into()),
        )
        .await
    }

    /// Send literal text followed by Enter as one dispatch.
    ///
    /// The text is sensitive and stays out of diagnostics.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the line.
    ///
    /// # Cancel safety
    ///
    /// The effect may or may not have happened, but never half of it: the text
    /// and its Enter travel as one `send-keys`, so a dropped future cannot leave
    /// a line typed and not submitted. A retry can type the line twice.
    pub async fn send_line(&self, text: impl Into<OsString>) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "send-keys",
            send_line_command(self.id(), text.into()),
        )
        .await
    }

    /// Send tmux key names, such as `C-c` or `Enter`.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux does not recognize a key name.
    pub async fn send_key_names<I, K>(&self, keys: I) -> Result<(), Error>
    where
        I: IntoIterator<Item = K>,
        K: Into<OsString>,
    {
        let mut command = Command::new("send-keys")
            .arg("-t")
            .arg(self.id().to_string())
            .arg("--");
        for key in keys {
            command = command.arg(key.into());
        }

        listing::mutate(&self.core, "send-keys", command).await
    }

    /// Make this pane active in its window.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn select(&mut self) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "select-pane",
            Command::new("select-pane")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("select-pane"))?;
        Ok(self)
    }

    /// Resize the pane to an exact size in cells.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the size.
    pub async fn resize(&mut self, width: u32, height: u32) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "resize-pane",
            Command::new("resize-pane")
                .arg("-t")
                .arg(self.id().to_string())
                .arg("-x")
                .arg(width.to_string())
                .arg("-y")
                .arg(height.to_string()),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("resize-pane"))?;
        Ok(self)
    }

    /// Kill the pane.
    ///
    /// This consumes the handle. Killing a window's last pane closes the
    /// window.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn kill(self) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "kill-pane",
            Command::new("kill-pane")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }

    /// Run a raw tmux command against this pane.
    ///
    /// The escape hatch for anything this crate does not wrap. `-t` is placed
    /// after the subcommand for you, because tmux stops reading flags at the
    /// first positional: a target appended after one is taken as text, and the
    /// command then succeeds having acted on something else.
    ///
    /// A non-zero exit status comes back in the [`CommandResult`] rather than
    /// as an error, the same as [`crate::Server::cmd`].
    ///
    /// # Errors
    ///
    /// Returns an error when the process cannot be started, captured, or
    /// awaited.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// let guard = libtmux_tokio::test::TestServer::new().await?;
    /// let session = guard.session("raw").await?;
    /// let window = session.active_window().await?.expect("a window");
    /// let pane = window.active_pane().await?.expect("a pane");
    ///
    /// let result = pane
    ///     .cmd(libtmux_tokio::Command::new("display-message").arg("-p").arg("#{pane_id}"))
    ///     .await?;
    /// assert_eq!(result.stdout_lossy().trim(), pane.id().to_string());
    ///
    /// guard.shutdown().await?;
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

    /// Expand a tmux format string in this pane's context.
    ///
    /// This returns `display-message` output instead of showing it in front of
    /// a person with [`Self::display`]. See [`crate::Server::format`] for the
    /// shell boundary around command and recursive formats, and for why a `%`
    /// in the template is a time conversion rather than literal text.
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
    /// let guard = libtmux_tokio::test::TestServer::new().await?;
    /// let session = guard.session("shown").await?;
    /// let window = session.active_window().await?.expect("a window");
    /// let pane = window.active_pane().await?.expect("a pane");
    ///
    /// let expanded = pane.format("#{pane_id}").await?;
    /// assert_eq!(expanded.to_string_lossy(), pane.id().to_string());
    ///
    /// guard.shutdown().await?;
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

    /// Show a message on the clients viewing this pane's window.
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

    /// Set the pane's title.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the title.
    pub async fn set_title(&mut self, title: impl Into<TmuxArg>) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "select-pane",
            Command::new("select-pane")
                .arg("-t")
                .arg(self.id().to_string())
                .arg("-T")
                .sensitive_arg(title.into().into_os_string()),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("select-pane"))?;
        Ok(self)
    }

    /// Clear the pane's scrollback history.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn clear_history(&self) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "clear-history",
            Command::new("clear-history")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }

    /// Paste a buffer's contents into the pane.
    ///
    /// Passing `None` pastes the most recent buffer.
    ///
    /// # Errors
    ///
    /// Returns an error when no such buffer exists.
    pub async fn paste_buffer(&self, name: Option<&str>) -> Result<(), Error> {
        let mut command = Command::new("paste-buffer")
            .arg("-t")
            .arg(self.id().to_string());
        if let Some(name) = name {
            command = command.arg("-b").arg(OsString::from(name));
        }

        listing::mutate(&self.core, "paste-buffer", command).await
    }

    /// Pipe the pane's output to a shell command.
    ///
    /// Passing `None` stops any pipe already running for this pane.
    ///
    /// tmux expands the command as a format, through `strftime` first: it
    /// calls `format_expand_time` for `pipe-pane` as it does for
    /// `display-message`. So `#{pane_id}` resolves, and a `%` is a time
    /// conversion -- `>> log-%Y` writes to a file named for the year. Write
    /// `%%` for a literal `%`, and see [`crate::Server::format`] for what an
    /// undefined conversion does differently on macOS.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn pipe(&self, command: Option<impl Into<OsString>>) -> Result<(), Error> {
        let mut pipe = Command::new("pipe-pane")
            .arg("-t")
            .arg(self.id().to_string());
        if let Some(command) = command {
            pipe = pipe.arg("--").sensitive_arg(command.into());
        }

        listing::mutate(&self.core, "pipe-pane", pipe).await
    }

    /// Restart the pane's command in place.
    ///
    /// Passing `None` reruns whatever the pane started with.
    ///
    /// # Errors
    ///
    /// Returns an error under [`Respawn::OnlyIfDead`] when the command is
    /// still running.
    pub async fn respawn(
        &mut self,
        command: Option<impl Into<OsString>>,
        respawn_mode: Respawn,
    ) -> Result<&mut Self, Error> {
        let mut respawn = Command::new("respawn-pane")
            .arg("-t")
            .arg(self.id().to_string());
        if respawn_mode.kills() {
            respawn = respawn.arg("-k");
        }
        if let Some(command) = command {
            respawn = respawn.arg("--").arg(command.into());
        }

        listing::mutate(&self.core, "respawn-pane", respawn).await?;
        self.refresh()
            .await
            .map_err(|error| error.after_effect("respawn-pane"))?;
        Ok(self)
    }

    /// Swap this pane's position with another.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ServerMismatch`] when `other` belongs to another
    /// server, or an error when tmux refuses the swap.
    pub async fn swap_with(&mut self, other: &Self) -> Result<&mut Self, Error> {
        self.core.require_same_instance(&other.core, "swap-pane")?;
        listing::mutate(
            &self.core,
            "swap-pane",
            Command::new("swap-pane")
                .arg("-s")
                .arg(self.id().to_string())
                .arg("-t")
                .arg(other.id().to_string()),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("swap-pane"))?;
        Ok(self)
    }

    /// Move this pane out into a window of its own.
    ///
    /// This consumes the handle, because the pane's window changes and any
    /// snapshot of its old position is now wrong.
    ///
    /// A pane that is already alone in its window is a no-op, not a refusal.
    /// tmux relinks the window rather than rejecting the command -- see
    /// `cmd-break-pane.c`, which links the window into the target session and
    /// unlinks it from the source when the pane count is one -- so within one
    /// session nothing moves and the call still succeeds. The returned handle
    /// names the window it is in either way, which is how a caller tells the
    /// two apart.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command. Being the window's only
    /// pane is not one of those, and neither is it a no-op: tmux relinks the
    /// window rather than breaking a pane out of it, which moves the window to
    /// a free index. The window and pane ids are unchanged, so a [`Window`]
    /// held across this call keeps its identity and loses its index.
    ///
    /// [`Window`]: crate::Window
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux_tokio::{SplitDirection, SplitOptions};
    ///
    /// let guard = libtmux_tokio::test::TestServer::new().await?;
    /// let session = guard.session("broken-out").await?;
    /// let pane = session.panes().await?.remove(0);
    /// let stays = pane.window_id().clone();
    ///
    /// let moved = pane.split(SplitOptions::new(SplitDirection::Below)).await?;
    /// let moved = moved.break_out().await?;
    ///
    /// // The window it landed in, without listing the server to find it.
    /// assert_ne!(moved.window_id(), &stays);
    /// # guard.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn break_out(self) -> Result<Self, Error> {
        listing::mutate(
            &self.core,
            "break-pane",
            Command::new("break-pane")
                .arg("-d")
                .arg("-s")
                .arg(self.id().to_string()),
        )
        .await?;

        self.refreshed()
            .await
            .map_err(|error| error.after_effect("break-pane"))
    }

    /// Move this pane into another window, beside a pane already there.
    ///
    /// The inverse of [`Pane::break_out`], and it consumes the handle for the
    /// same reason: the pane's window changes, so a snapshot of where it used
    /// to be is wrong. The pane keeps its id and everything running in it, so
    /// the handle returned is this same pane read again where it now lives.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ServerMismatch`] when `beside` belongs to another
    /// server, or an error when tmux refuses the move, including a pane joined
    /// to its own window.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux_tokio::{JoinOptions, SplitDirection};
    ///
    /// let guard = libtmux_tokio::test::TestServer::new().await?;
    /// let session = guard.session("moving").await?;
    /// let window = session.active_window().await?.expect("a window");
    /// let elsewhere = session.new_window("elsewhere").await?;
    ///
    /// let stranded = elsewhere.panes().await?.remove(0);
    /// let here = window.panes().await?.remove(0);
    /// let moved = stranded
    ///     .join_into(&here, JoinOptions::new(SplitDirection::Below))
    ///     .await?;
    ///
    /// assert_eq!(moved.window_id(), window.id());
    ///
    /// guard.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn join_into(
        self,
        beside: &Self,
        options: crate::JoinOptions,
    ) -> Result<Self, Error> {
        self.core.require_same_instance(&beside.core, "join-pane")?;
        let command = options.apply(
            Command::new("join-pane")
                .arg("-d")
                .arg("-s")
                .arg(self.id().to_string())
                .arg("-t")
                .arg(beside.id().to_string()),
        );
        listing::mutate(&self.core, "join-pane", command).await?;

        self.refreshed()
            .await
            .map_err(|error| error.after_effect("join-pane"))
    }

    /// Enter copy mode.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn copy_mode(&self) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "copy-mode",
            Command::new("copy-mode")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }

    /// Leave copy mode, or any other mode the pane is in.
    ///
    /// A pane that is in no mode is left alone rather than refused, so this can
    /// be called to reach a known state without asking first.
    ///
    /// This dispatches `copy-mode -q` rather than the cancel key, because the
    /// key reaches a pane through the copy-mode key table and clock mode and
    /// tree mode have none: sending it there is answered "not in a mode" while
    /// the pane stays in one. `-q` is the only exit that covers every mode,
    /// including the ones [`Self::clock_mode`] and `choose-tree` create.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn exit_mode(&self) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "copy-mode",
            Command::new("copy-mode")
                .arg("-q")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }

    /// Show the clock in this pane.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn clock_mode(&self) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "clock-mode",
            Command::new("clock-mode")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }

    /// Send the configured prefix key to the pane.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn send_prefix(&self) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "send-prefix",
            Command::new("send-prefix")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }
}

/// Panes compare by endpoint, daemon generation and pane ID.
impl PartialEq for Pane {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Pane {}

impl Hash for Pane {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

/// Renders identity only, never snapshot text.
///
/// Pane titles and paths carry arbitrary bytes from the user's shell, so they
/// stay out of diagnostics.
impl fmt::Debug for Pane {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Pane")
            .field("id", &self.id())
            .field("window_id", &self.window_id())
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "query")]
impl libtmux_core::snapshot::SnapshotFields for Pane {
    fn stored_field(&self, name: &str) -> Option<Availability<FieldRef<'_>>> {
        self.stored(name)
    }
}

#[cfg(feature = "query")]
impl Pane {
    /// Read one field of this pane's snapshot, named by the handle that
    /// filters it.
    ///
    /// Every field a pane listing fetches reads this way, including those
    /// with no getter of their own. Nothing is sent to tmux, so the value is
    /// as old as the snapshot; [`Self::refresh`] renews it. The result says
    /// why a field holds no value: see [`Availability`].
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux_tokio::query::Filterable as _;
    /// use libtmux_tokio::{Availability, Pane, TmuxText};
    ///
    /// let guard = libtmux_tokio::test::TestServer::new().await?;
    /// let session = guard.session("read").await?;
    /// let mut pane = session.panes().await?.remove(0);
    /// let fields = Pane::filter_fields();
    ///
    /// // Outside copy mode tmux reports no scroll position at all.
    /// assert_eq!(pane.get(fields.scroll_position), Availability::Absent);
    ///
    /// pane.copy_mode().await?;
    /// pane.refresh().await?;
    /// assert_eq!(pane.get(fields.scroll_position), Availability::Available(0));
    /// assert_eq!(
    ///     pane.get(fields.pane_mode),
    ///     Availability::Available(&TmuxText::from("copy-mode")),
    /// );
    /// assert_eq!(pane.get(fields.pane_id), Availability::Available(pane.id()));
    ///
    /// guard.shutdown().await?;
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
    pub(crate) fn stored(&self, name: &str) -> Option<Availability<FieldRef<'_>>> {
        self.projection.pane().stored(name)
    }
}

/// Filtering a pane uses the same handles as the snapshot beneath it.
///
/// Matching and validation delegate to that snapshot, so an expression can
/// only name fields the catalog knows. The companion is re-parameterized to
/// [`Pane`] so the type a listing returns is the type an expression
/// filters.
#[cfg(feature = "query")]
impl Filterable for Pane {
    type Fields = PaneFields<Self>;

    const FILTER_TARGET: &'static str = <PaneInfo as Filterable>::FILTER_TARGET;

    fn filter_fields() -> Self::Fields {
        Self::Fields::for_target(Self::FILTER_TARGET)
    }

    fn __filter_matches(&self, predicate: &crate::query::__private::Predicate) -> bool {
        self.projection.pane().__filter_matches(predicate)
    }

    fn __filter_validate(
        predicate: &crate::query::__private::Predicate,
    ) -> Result<(), crate::query::FilterExpressionError> {
        <PaneInfo as Filterable>::__filter_validate(predicate)
    }
}

#[cfg(feature = "query")]
impl FilterSchema for Pane {
    fn __filter_schema() -> crate::query::__private::FilterSchemaDescriptor {
        <PaneInfo as FilterSchema>::__filter_schema()
    }
}

/// Renders the pane id, which is what a tmux target wants.
impl fmt::Display for Pane {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.id())
    }
}

/// How often a wait looks at the pane.
///
/// A poll costs one `capture-pane`, so this trades answer latency against
/// commands per second. Chosen to keep a wait under ten dispatches a second
/// while still answering inside the time a person notices.
const POLL_INTERVAL: Duration = Duration::from_millis(120);

/// Whether `haystack` holds `needle`, byte for byte.
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// What came of waiting for a pane to do something.
///
/// Running out of time is an outcome rather than an error, because a caller
/// retries "it has not happened yet" and "tmux could not be reached"
/// differently, and an error kind would make them look alike.
///
/// # Examples
///
/// ```
/// use libtmux_tokio::PaneWait;
///
/// fn keep_waiting(outcome: PaneWait) -> bool {
///     matches!(outcome, PaneWait::TimedOut)
/// }
///
/// assert!(keep_waiting(PaneWait::TimedOut));
/// assert!(!keep_waiting(PaneWait::Dead));
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum PaneWait {
    /// What was waited for happened.
    Arrived,
    /// The pane's process ended before it happened. Waiting longer cannot
    /// change the answer, which is why this is not a timeout.
    Dead,
    /// The time ran out with the pane still alive.
    TimedOut,
}

/// How far back a capture reaches, and in what form.
///
/// Line numbers follow tmux: zero is the top of the visible screen, negative
/// numbers are scrollback, and positive numbers run down the screen.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// use libtmux_tokio::CaptureOptions;
///
/// let guard = libtmux_tokio::test::TestServer::new().await?;
/// let session = guard.session("capture").await?;
/// let window = session.active_window().await?.expect("a session has a window");
/// let pane = window.active_pane().await?.expect("a window has a pane");
///
/// // The constructors name the two questions people actually ask, rather
/// // than making a caller remember that zero is the top of the screen.
/// let visible = pane.capture_with(CaptureOptions::visible()).await?;
/// let everything = pane.capture_with(CaptureOptions::history()).await?;
/// assert!(everything.len() >= visible.len());
///
/// guard.shutdown().await?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// # Ok(())
/// # }
/// ```
#[must_use = "options describe a capture but do not perform one"]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each field is one independent capture-pane flag, and tmux \
              combines them freely; there is no state to factor out"
)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CaptureOptions {
    start: Option<CaptureBound>,
    end: Option<CaptureBound>,
    escape_sequences: bool,
    join_wrapped: bool,
    line_flags: bool,
    trailing_spaces: bool,
    trim_blank_cells: bool,
    pending_escape: bool,
}

impl CaptureOptions {
    /// Capture the visible screen, which is what tmux does by default.
    pub const fn visible() -> Self {
        Self {
            start: None,
            end: None,
            escape_sequences: false,
            join_wrapped: false,
            line_flags: false,
            trailing_spaces: false,
            trim_blank_cells: false,
            pending_escape: false,
        }
    }

    /// Capture everything tmux still holds, scrollback included.
    pub const fn history() -> Self {
        Self {
            start: Some(CaptureBound::Limit),
            ..Self::visible()
        }
    }

    /// Start the capture at a line.
    pub const fn start(mut self, line: i32) -> Self {
        self.start = Some(CaptureBound::Line(line));
        self
    }

    /// End the capture at a line.
    pub const fn end(mut self, line: i32) -> Self {
        self.end = Some(CaptureBound::Line(line));
        self
    }

    /// Keep the terminal escape sequences rather than the text alone.
    pub const fn escape_sequences(mut self) -> Self {
        self.escape_sequences = true;
        self
    }

    /// Keep the spaces tmux would otherwise strip from each line's end.
    ///
    /// `capture-pane` trims trailing spaces unless told not to, so a captured
    /// line is normally shorter than the pane is wide and a caller comparing
    /// against what a program printed sees the difference. This is tmux's
    /// `-N`.
    ///
    /// [`Self::join_wrapped`] already keeps them, and additionally joins
    /// lines the pane wrapped; this keeps them without joining anything.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_tokio::CaptureOptions;
    ///
    /// let exact = CaptureOptions::visible().trailing_spaces();
    /// assert_ne!(exact, CaptureOptions::visible());
    /// ```
    #[must_use = "options describe a capture but do not perform one"]
    pub const fn trailing_spaces(mut self) -> Self {
        self.trailing_spaces = true;
        self
    }

    /// Drop the positions at each line's end that hold no character at all.
    ///
    /// A pane's grid is rectangular, so a short line is padded with cells that
    /// were never written. tmux includes them unless told not to; this is its
    /// `-T`. Distinct from [`Self::trailing_spaces`], which is about spaces a
    /// program actually printed -- one asks for the pane's shape, the other
    /// for what was written into it.
    ///
    /// [`Self::join_wrapped`] implies this.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_tokio::CaptureOptions;
    ///
    /// let written = CaptureOptions::visible().trim_blank_cells();
    /// assert_ne!(written, CaptureOptions::visible());
    /// ```
    #[must_use = "options describe a capture but do not perform one"]
    pub const fn trim_blank_cells(mut self) -> Self {
        self.trim_blank_cells = true;
        self
    }

    /// Capture the escape sequence the pane has begun but not finished.
    ///
    /// tmux's `-P`, and narrower than it sounds: the answer is only the bytes
    /// of an escape sequence that arrived incomplete, not output waiting to be
    /// drawn. A pane in the middle of nothing answers with nothing. It
    /// diagnoses a program that stopped mid-sequence; it is not a way to read
    /// output early.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_tokio::CaptureOptions;
    ///
    /// let partial = CaptureOptions::visible().pending_escape();
    /// assert_ne!(partial, CaptureOptions::visible());
    /// ```
    #[must_use = "options describe a capture but do not perform one"]
    pub const fn pending_escape(mut self) -> Self {
        self.pending_escape = true;
        self
    }

    /// Ask tmux for the per-line flags, which mark where prompts begin.
    ///
    /// Only [`Pane::capture_lines`] reads these; a plain capture would carry
    /// them as text at the front of every line.
    const fn line_flags(mut self) -> Self {
        self.line_flags = true;
        self
    }

    /// Return a wrapped line as one line rather than as the rows it occupies.
    pub const fn join_wrapped(mut self) -> Self {
        self.join_wrapped = true;
        self
    }

    /// Whether a joined line still needs its blank-cell padding trimmed.
    ///
    /// tmux 3.2a's `-J` carries the unwritten cells past a wrapped line's
    /// last printed row into the join; every later release, `-T` (3.4) or
    /// not, already drops them. This crate trims the same padding itself
    /// rather than adding a version gate for one release. Skipped when the
    /// caller asked to keep exactly what a program printed with
    /// [`Self::trailing_spaces`], and moot without [`Self::join_wrapped`],
    /// where every row is tmux's own and already trimmed.
    pub(crate) const fn needs_wrap_trim(&self) -> bool {
        self.join_wrapped && !self.trailing_spaces
    }

    /// Lower these options into a `capture-pane` command for one pane.
    ///
    /// Takes the release so a flag cannot reach tmux without the check that
    /// guards it: the two transports render this command from one place, and
    /// a version is the price of rendering it at all.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedCapability`] when a requested flag needs a
    /// newer tmux than `version`.
    pub(crate) fn lower(self, pane: &str, version: &TmuxVersion) -> Result<Command, Error> {
        if self.line_flags {
            version.require("capture-pane -F", crate::version::since::CAPTURE_LINE_FLAGS)?;
        }
        if self.trim_blank_cells {
            version.require(
                "capture-pane -T",
                crate::version::since::CAPTURE_TRIM_BLANK_CELLS,
            )?;
        }

        Ok(self.into_command(pane))
    }

    /// Lower these options into a `capture-pane` command for one pane.
    fn into_command(self, pane: &str) -> Command {
        let mut command = Command::new("capture-pane").arg("-p").arg("-t").arg(pane);
        if let Some(start) = self.start {
            command = command.arg("-S").arg(start.to_string());
        }
        if let Some(end) = self.end {
            command = command.arg("-E").arg(end.to_string());
        }
        if self.line_flags {
            command = command.arg("-F");
        }
        if self.escape_sequences {
            command = command.arg("-e");
        }
        if self.join_wrapped {
            command = command.arg("-J");
        }
        if self.trailing_spaces {
            command = command.arg("-N");
        }
        if self.trim_blank_cells {
            command = command.arg("-T");
        }
        if self.pending_escape {
            command = command.arg("-P");
        }
        command
    }
}

/// One end of a capture range.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum CaptureBound {
    /// tmux's `-`: as far as the history goes in that direction.
    Limit,
    /// A line number.
    Line(i32),
}

/// One line of a capture, with what tmux knows about it.
///
/// Built by [`Pane::capture_lines`]. The marks come from the OSC 133 sequences
/// a shell emits around its prompt, so they are present only when the pane's
/// shell emits them.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// use libtmux_tokio::{CaptureOptions, CapturedLine};
///
/// let guard = libtmux_tokio::test::TestServer::new().await?;
/// let server = guard.server();
/// let receipt = server.new_session("marked").await?;
/// let session = server.inspect_session(&receipt).await?;
/// let pane = session.panes().await?.remove(0);
///
/// if server.capabilities().await?.tmux_version().has_behavior(&libtmux_tokio::since::CAPTURE_LINE_FLAGS) {
///     let lines: Vec<CapturedLine> = pane.capture_lines(CaptureOptions::visible()).await?;
///     assert!(lines.iter().all(|line| !line.starts_output || !line.starts_prompt));
/// }
///
/// guard.shutdown().await?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub struct CapturedLine {
    /// The line's text, without the flags tmux prefixed to it.
    pub text: TmuxText,
    /// Whether a shell prompt begins on this line.
    pub starts_prompt: bool,
    /// Whether a command's output begins on this line.
    pub starts_output: bool,
    /// Whether the line continues onto the next row rather than ending.
    pub wrapped: bool,
}

impl CapturedLine {
    /// Split one `capture-pane -F` row into its flags and its text.
    ///
    /// tmux writes the flags, then a space, then the line, and writes `-` when
    /// a line has none, so the separator is always present.
    fn parse(row: &TmuxText) -> Self {
        let bytes = row.as_bytes();
        let (flags, text) = bytes
            .iter()
            .position(|byte| *byte == b' ')
            .map_or((bytes, [].as_slice()), |index| {
                (&bytes[..index], &bytes[index + 1..])
            });

        Self {
            starts_prompt: flags.contains(&b'P'),
            starts_output: flags.contains(&b'O'),
            wrapped: flags.contains(&b'W'),
            text: TmuxText::from_bytes(text),
        }
    }
}

impl fmt::Display for CaptureBound {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Limit => formatter.write_str("-"),
            Self::Line(line) => write!(formatter, "{line}"),
        }
    }
}

/// Read a pane ID out of an environment value tmux set.
///
/// Absent and malformed are different answers. Nothing set the variable means
/// this process was not started by tmux; a variable that is set and does not
/// name a pane means something else wrote it, or wrote it wrongly, and telling
/// a caller they are not inside tmux sends them to check the wrong thing.
///
/// [`Server::from_env_value`] already draws this line for `TMUX`, which is the
/// same variable family and the same question.
fn parse_env_id(value: Option<&OsStr>) -> Result<PaneId, Error> {
    let Some(value) = value else {
        return Err(Error::invalid_server_configuration(
            crate::ServerConfigurationErrorKind::NotInsideTmux,
        ));
    };

    value
        .to_str()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| {
            Error::invalid_server_configuration(
                crate::ServerConfigurationErrorKind::MalformedTmuxVariable,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::{CaptureOptions, pane_mode_is_active, send_line_command};
    use crate::TmuxVersion;

    #[test]
    fn a_flag_a_release_lacks_is_refused_before_it_reaches_tmux() {
        let options = CaptureOptions::visible().trim_blank_cells();
        let refused = TmuxVersion::parse_output(b"tmux 3.2a\n").expect("a release");
        let accepted = TmuxVersion::parse_output(b"tmux 3.4\n").expect("a release");

        assert!(options.lower("%1", &refused).is_err());
        assert!(options.lower("%1", &accepted).is_ok());
        // Every other flag is present at the floor.
        assert!(
            CaptureOptions::history()
                .join_wrapped()
                .trailing_spaces()
                .lower("%1", &refused)
                .is_ok()
        );
    }

    #[test]
    fn a_line_keeps_one_length_independent_sensitive_argument() {
        let target = "%7".parse().expect("a pane id");
        for secret in ["short-secret", "a-much-longer-secret-value"] {
            let summary = send_line_command(&target, secret.into()).summary();

            assert_eq!(summary.sensitive_argument_count(), 1);
            assert!(!summary.to_string().contains(secret));
        }
    }

    #[test]
    fn every_nonzero_mode_depth_is_active() {
        assert!(!pane_mode_is_active(0));
        for depth in [1, 2, u32::MAX] {
            assert!(pane_mode_is_active(depth), "mode depth {depth}");
        }
    }
}
