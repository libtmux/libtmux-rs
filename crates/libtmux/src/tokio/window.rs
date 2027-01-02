//! Window handles and their snapshot getters.

pub use libtmux_core::{
    JoinOptions, LayoutSpec, PaneDirection, ResizeDirection, Respawn, Rotation,
};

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
use crate::tokio::session::Session;
#[cfg(feature = "query")]
use crate::tokio::snapshot::{Availability, FieldRef, WindowFields, WindowInfo};
use crate::tokio::snapshot::{WindowProjection, stored_time};
use crate::tokio::target::{SessionId, WindowId};
use crate::tokio::{Command, CommandResult, Error, ObjectKind, PaneProgram, TmuxArg};

mod link;
mod navigation;
mod settings;

/// A window identified by its daemon generation and window ID.
///
/// A window can appear in several sessions. Handles discovered through different
/// sessions compare equal when they refer to the same underlying window.
/// [`Server::windows`](crate::tokio::Server::windows) lists each window once.
/// [`Server::window_links`](crate::tokio::Server::window_links) lists every placement.
///
/// [`Window::name`] describes the window. [`Window::index`] and
/// [`Window::is_active`] describe its placement at the time of discovery.
/// [`Window::link`] returns a handle to that placement.
///
/// # What is on here
///
/// The methods on a `Window` fall into a few groups:
///
/// **Finding the window you are in.** Resolve the window this process is
/// running in, through the pane `TMUX_PANE` names or through a value you pass.
/// Both report `Ok(None)` when tmux no longer has that pane, and fail when the
/// value is absent or not a pane ID.
///
/// [`from_env`], [`from_env_value`]
///
/// **Reading the snapshot.** Getters are synchronous: they read the snapshot
/// this handle owns and send nothing to tmux. `last_activity` is when the
/// window last produced output, whatever its options say, while `has_activity`
/// is an alert that stays false unless `monitor-activity` is on, which it is
/// not by default. Refreshing updates this handle in place or returns a new
/// one, keeps following the same link, and fails with [`Error::ObjectGone`]
/// when the session no longer links the window; `get` reads any snapshot
/// field, including those with no getter, and needs the `query` feature, which
/// is on by default.
///
/// - Identity: [`id`], [`session_id`], [`index`], [`name`]
/// - Shape: [`pane_count`], [`width`], [`height`], [`layout`], [`is_zoomed`]
/// - State: [`is_active`], [`is_linked`], [`has_activity`], [`has_bell`],
///   [`last_activity`]
#[cfg_attr(feature = "query", doc = "- Any field: [`Window::get`]")]
/// - Refresh: [`refresh`], [`refreshed`]
///
/// **Panes and sessions.** `panes` returns the same panes through every link
/// to the window, and a failed listing is an error, not an empty list;
/// `search_panes` needs the `query` feature, which is on by default. `pane_at`
/// reports `Ok(None)` when nothing matches, and `active_pane` does so only when
/// the window has gone, because a window always has an active pane; `session`
/// re-reads tmux and reports `Ok(None)` when the session is gone. Focus follows
/// the layout rather than pane order: `focus_direction` wraps at the edge and
/// always returns a pane, and `last_pane` reports `Ok(None)` when no other pane
/// has been active.
///
/// - List: [`panes`]
/// - Find one: [`pane_at`], [`active_pane`]
#[cfg_attr(feature = "query", doc = "- Narrow: [`Window::search_panes`]")]
/// - Move focus: [`focus_direction`], [`last_pane`]
/// - Sessions: [`session`], [`linked_sessions`]
///
/// **Adding and arranging panes.** `split` returns the new pane, takes a
/// [`SplitOptions`] or a bare [`SplitDirection`], and leaves focus where it was
/// unless asked. `with_pane` creates a pane, runs an operation with it, and
/// kills the pane afterwards with creation, operation and cleanup failures
/// flattened into [`Error`]; `try_with_pane` preserves separate causes and
/// custom error types in a `ScopeError`, and a cleanup failure carries
/// [`Error::AfterEffect`]. See [`try_with_pane`] for cleanup after interruption. A layout is a [`Layout`] by name, or a
/// saved string from [`Window::layout`] that restores pane sizes exactly; the
/// mirrored layouts need tmux 3.5, and a saved string that tmux 3.8 produced
/// is refused by an older tmux. `rotate` moves the panes round one position and
/// keeps the layout.
///
/// - Add: [`split`], [`with_pane`], [`try_with_pane`]
/// - Layout: [`select_layout`], [`next_layout`], [`previous_layout`]
/// - Order: [`rotate`]
///
/// **Changing the window.** Renaming changes the name for every session that
/// links the window. A name is sent as text, and only a [`TmuxArg::format`]
/// value is expanded: see
/// [the crate documentation][crate#a-name-reaches-tmux-as-text]. Respawning
/// restarts the window's command and replaces every pane with the one it runs
/// in, and fails while a pane is still running unless
/// [`Respawn::Replacing`] says to kill it. `resize` sets the window to an
/// exact size in cells, and `resize_by` moves one of its edges. Killing
/// consumes the handle and closes the window in every session that links it.
///
/// [`rename`], [`resize`], [`resize_by`], [`respawn`], [`kill`]
///
/// **Linking and moving.** Linking puts the same window in another session, so
/// a rename or a split shows in both; unlinking removes only this session's
/// link, and tmux refuses when only one session holds the window. Moving
/// places a [`WindowLink`] at an index, possibly in another session, and
/// swapping trades two observed links. Selection, moving and swapping refuse
/// a reindexed or withdrawn link. A successful move or swap updates the link
/// with its fresh destination placement. Linking, moving and swapping return
/// [`Error::ServerMismatch`] for a window or session on another server.
///
/// [`link_to`], [`select`], [`unlink`], [`move_to`], [`swap_with`]
///
/// **Options and hooks.** Read and set options at this window's scope:
/// listings report what this window has set, not what it inherits, and
/// `typed_option` reads `Ok(None)` for an option that holds nothing here.
/// `set_typed_option` checks the value against tmux's option table before
/// anything is sent, `set_option` sends text and leaves tmux to refuse it, and
/// [`OptionValue`] says how the reads and writes fit together. tmux does not
/// enumerate the hooks set on a window, so there is no listing: read one by
/// name with `hook`, which gives `Ok(None)` when it holds nothing.
///
/// - Read: [`option_names`], [`options`], [`typed_option`]
/// - Write: [`set_typed_option`], [`set_option`], [`append_option`],
///   [`unset_option`]
/// - Hooks: [`set_hook`], [`unset_hook`], [`set_hooks`], [`hook`]
///
/// **Formats and messages.** Expand a tmux format in this window's context and
/// get the text back, or show a message to the clients viewing it. Both read
/// their text as a format, so command and recursive formats can run shell
/// commands, and `display` succeeds when nobody is watching.
///
/// [`format`], [`display`]
///
/// Anything tmux can do to a window that is not here is reachable through
/// [`cmd`], which runs an arbitrary command against it and hands back its
/// result.
///
/// [`from_env`]: Window::from_env
/// [`from_env_value`]: Window::from_env_value
/// [`id`]: Window::id
/// [`session_id`]: Window::session_id
/// [`index`]: Window::index
/// [`name`]: Window::name
/// [`pane_count`]: Window::pane_count
/// [`width`]: Window::width
/// [`height`]: Window::height
/// [`layout`]: Window::layout
/// [`is_zoomed`]: Window::is_zoomed
/// [`is_active`]: Window::is_active
/// [`is_linked`]: Window::is_linked
/// [`has_activity`]: Window::has_activity
/// [`has_bell`]: Window::has_bell
/// [`last_activity`]: Window::last_activity
/// [`refresh`]: Window::refresh
/// [`refreshed`]: Window::refreshed
/// [`panes`]: Window::panes
/// [`pane_at`]: Window::pane_at
/// [`active_pane`]: Window::active_pane
/// [`focus_direction`]: Window::focus_direction
/// [`last_pane`]: Window::last_pane
/// [`session`]: Window::session
/// [`linked_sessions`]: Window::linked_sessions
/// [`split`]: Window::split
/// [`with_pane`]: Window::with_pane
/// [`try_with_pane`]: Window::try_with_pane
/// [`select_layout`]: Window::select_layout
/// [`next_layout`]: Window::next_layout
/// [`previous_layout`]: Window::previous_layout
/// [`rotate`]: Window::rotate
/// [`resize`]: Window::resize
/// [`resize_by`]: Window::resize_by
/// [`rename`]: Window::rename
/// [`select`]: WindowLink::select
/// [`respawn`]: Window::respawn
/// [`kill`]: Window::kill
/// [`link_to`]: Window::link_to
/// [`unlink`]: WindowLink::unlink
/// [`move_to`]: WindowLink::move_to
/// [`swap_with`]: WindowLink::swap_with
/// [`option_names`]: Window::option_names
/// [`options`]: Window::options
/// [`typed_option`]: Window::typed_option
/// [`set_typed_option`]: Window::set_typed_option
/// [`set_option`]: Window::set_option
/// [`append_option`]: Window::append_option
/// [`unset_option`]: Window::unset_option
/// [`set_hook`]: Window::set_hook
/// [`unset_hook`]: Window::unset_hook
/// [`set_hooks`]: Window::set_hooks
/// [`hook`]: Window::hook
/// [`format`]: Window::format
/// [`display`]: Window::display
/// [`cmd`]: Window::cmd
/// [`Error::ObjectGone`]: crate::tokio::Error::ObjectGone
/// [`Error::ServerMismatch`]: crate::tokio::Error::ServerMismatch
/// [`Error::AfterEffect`]: crate::tokio::Error::AfterEffect
/// [`SplitOptions`]: crate::tokio::SplitOptions
/// [`SplitDirection`]: crate::tokio::SplitDirection
/// [`Layout`]: crate::tokio::Layout
/// [`Respawn::Replacing`]: crate::tokio::Respawn::Replacing
/// [`OptionValue`]: crate::tokio::OptionValue
///
/// # Examples
///
/// ```
/// use libtmux::tokio::{NewSession, Server, SplitDirection};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// let name = format!("rustdoc-window-{}", std::process::id());
/// let server = Server::builder().socket_name(name.as_str()).build()?;
/// server.try_with_session(
///     NewSession::new(name)
///         .size(120, 40)
///         .command("exec /bin/sh"),
///     async |session| {
///         let window = session.active_window().await?.ok_or("session has no window")?;
///         let original = window.active_pane().await?.ok_or("window has no pane")?;
///         window.split(SplitDirection::Below).await?;
///         assert_eq!(window.panes().await?.len(), 2);
///         assert_eq!(window.active_pane().await?.as_ref().map(|pane| pane.id()), Some(original.id()));
///         Ok::<_, Box<dyn std::error::Error>>(())
///     },
/// ).await?;
/// server.shutdown().await?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Window {
    core: Arc<Core>,
    projection: WindowProjection,
    key: crate::tokio::WindowKey,
    creation: Option<libtmux_core::CreatedWindow>,
}

impl Window {
    /// Borrow the immutable fields returned by the last listing.
    #[must_use]
    pub const fn snapshot(&self) -> &libtmux_core::WindowSnapshot {
        self.projection.window()
    }

    /// Build a handle from a hydrated projection.
    pub(in crate::tokio) fn new(
        core: Arc<Core>,
        projection: WindowProjection,
    ) -> Result<Self, Error> {
        let key = core.observed_key(projection.window().window_id().clone())?;
        Ok(Self {
            core,
            projection,
            key,
            creation: None,
        })
    }

    /// The window identity shared by all its placements in this daemon.
    #[must_use]
    pub const fn key(&self) -> &crate::tokio::WindowKey {
        &self.key
    }

    /// The receipt retained by a handle returned from window creation.
    #[must_use]
    pub const fn creation_receipt(&self) -> Option<&libtmux_core::CreatedWindow> {
        self.creation.as_ref()
    }

    pub(in crate::tokio) fn with_creation(mut self, receipt: libtmux_core::CreatedWindow) -> Self {
        self.creation = Some(receipt);
        self
    }

    /// The placement through which this handle observed the window.
    #[must_use]
    pub fn link(&self) -> WindowLink {
        self.clone().into_link()
    }

    pub(in crate::tokio) fn into_link(self) -> WindowLink {
        let snapshot = crate::tokio::WindowLinkSnapshot::new(
            self.session_id().clone(),
            self.index(),
            self.key.clone(),
        );
        WindowLink {
            window: self,
            snapshot,
        }
    }

    /// Find the window this process is running in.
    ///
    /// Resolved through the pane named by `TMUX_PANE`, which is the only
    /// value tmux gives a process that identifies exactly where it is.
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
    /// # let name = format!("libtmux-locating-window-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder()
    /// #     .socket_name(name.as_str()).config_file("/dev/null").build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// use libtmux::tokio::Window;
    ///
    /// let pane = session.panes().await?.remove(0);
    ///
    /// // Standing in for the environment tmux gives a process it starts.
    /// let found = Window::from_env_value(server, Some(pane.id().as_ref())).await?;
    ///
    /// assert_eq!(found.expect("the window exists").id(), pane.window_id());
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

    /// Find a window from an explicit `TMUX_PANE` value.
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
            .window_by_id(pane.window_id())
            .await
    }

    /// Return the tmux window identity.
    ///
    /// This is the `@`-prefixed id, which is shared by every link to the same
    /// window.
    #[must_use]
    pub const fn id(&self) -> &WindowId {
        self.projection.window().window_id()
    }

    /// Return the session this handle reached the window through.
    #[must_use]
    pub const fn session_id(&self) -> &SessionId {
        self.projection.link().identity().session_id()
    }

    /// Return the window's index within [`Window::session_id`].
    ///
    /// A linked window can hold a different index in each session, so this is
    /// a property of the link rather than of the window.
    #[must_use]
    pub const fn index(&self) -> i32 {
        self.projection.link().identity().window_index()
    }

    /// Return the window name.
    #[must_use]
    pub fn name(&self) -> &TmuxText {
        self.projection.window().window_name()
    }

    /// Return how many panes the window contains.
    #[must_use]
    pub fn pane_count(&self) -> u32 {
        *self.projection.window().window_panes()
    }

    /// Return the window width in cells.
    #[must_use]
    pub fn width(&self) -> u32 {
        *self.projection.window().window_width()
    }

    /// Return the window height in cells.
    #[must_use]
    pub fn height(&self) -> u32 {
        *self.projection.window().window_height()
    }

    /// Return the window's pane layout string.
    #[must_use]
    pub fn layout(&self) -> &TmuxText {
        self.projection.window().window_layout()
    }

    /// Report whether this window is the active one in its session.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.projection.link().is_active()
    }

    /// Report whether the window is linked into more than one session.
    #[must_use]
    pub const fn is_linked(&self) -> bool {
        self.projection.link().is_linked()
    }

    /// Report whether the window has unseen activity in this session.
    #[must_use]
    pub const fn has_activity(&self) -> bool {
        self.projection.link().has_activity()
    }

    /// Report whether the window rang a bell in this session.
    #[must_use]
    pub const fn has_bell(&self) -> bool {
        self.projection.link().has_bell()
    }

    /// Return when the window last produced output.
    ///
    /// tmux stamps this on every byte a pane in the window writes, whatever
    /// the window options say. That is what separates it from
    /// [`Self::has_activity`], which is an alert and stays false unless
    /// `monitor-activity` was turned on -- and it is off by default.
    ///
    /// tmux keeps whole seconds. `WindowFields::window_activity` filters and
    /// reads the same field as the `i64` of Unix seconds tmux reports, because
    /// the query grammar compares integers.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use std::time::{Duration, SystemTime};
    ///
    /// # let name = format!("doc-window-last-activity-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let window = session.active_window().await?.expect("a window");
    ///
    /// // A window that has just been made has already produced output.
    /// let idle = SystemTime::now().duration_since(window.last_activity())?;
    /// assert!(idle < Duration::from_secs(3600));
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
    pub fn last_activity(&self) -> SystemTime {
        stored_time(*self.projection.window().window_activity())
    }

    /// Report whether one of the window's panes is zoomed to fill it.
    ///
    /// This is the window's own flag rather than the pane's, because tmux
    /// only reports `pane_zoomed_flag` from 3.7 onwards.
    #[must_use]
    pub fn is_zoomed(&self) -> bool {
        *self.projection.window().window_zoomed_flag()
    }

    /// Replace this handle's snapshot with the window's current state.
    ///
    /// Refresh keeps the observed placement if it still exists. Otherwise it
    /// prefers another link in the same session, then an active link and the
    /// lowest index among the surviving placements. Previously obtained
    /// [`WindowLink`] handles continue to address their original placements.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ObjectGone`] when the bound daemon has no link to the
    /// window, or a listing error when tmux could not be read.
    pub async fn refresh(&mut self) -> Result<&mut Self, Error> {
        let previous = self.projection.link().identity();
        let projection = listing::window_by_id(&self.core, self.id(), Some(previous))
            .await?
            .ok_or_else(|| Error::from_object_gone(ObjectKind::Window, self.id().to_string()))?;

        self.projection = projection;
        Ok(self)
    }

    /// Return a new handle holding the window's current state.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::refresh`].
    pub async fn refreshed(&self) -> Result<Self, Error> {
        let mut refreshed = self.clone();
        refreshed.refresh().await?;
        Ok(refreshed)
    }

    /// Split this window and return the new pane.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the split, which includes a target
    /// pane that is too small to divide. A later hook or refresh can fail
    /// after creation. [`Error::created_pane`] retains its verified receipt.
    pub async fn split(&self, options: impl Into<SplitOptions>) -> Result<Pane, Error> {
        let server = crate::tokio::Server::from_core(Arc::clone(&self.core));
        let receipt = server.split_window(self.key(), options).await?;
        server.inspect_pane(&receipt).await
    }

    /// Rename the window and update this handle.
    ///
    /// The name belongs to the window, so every session linking it sees the
    /// change.
    ///
    /// A name given as text reaches tmux as that text, `#` included. Only a
    /// [`TmuxArg::format`] value is expanded as a format, so `#(command)` in
    /// one runs a shell command. See
    /// [the crate documentation][crate#a-name-reaches-tmux-as-text].
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the name.
    pub async fn rename(&mut self, name: impl Into<TmuxArg>) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "rename-window",
            Command::new("rename-window")
                .arg("-t")
                .arg(self.id().to_string())
                .arg("--")
                .arg(name.into().into_os_string()),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("rename-window"))?;
        Ok(self)
    }

    /// Set the window's pane layout.
    ///
    /// Takes a [`Layout`] tmux knows by name, or a layout string tmux itself
    /// produced through [`LayoutSpec::Saved`]. A `&str`, `String`, or
    /// `OsString` is read as a saved layout, so a caller who already had one
    /// keeps working. Strings also accept unique named-layout abbreviations.
    /// Checksums and nonempty trees are checked before dispatch; tmux owns
    /// geometry correction and pruning. Nesting is limited to 256 groups.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidLayout`] for unsafe syntax or an ambiguous name,
    /// an error when tmux refuses the layout, and
    /// [`crate::tokio::ErrorKind::UnsupportedVersion`] when a named layout needs a
    /// newer tmux than this endpoint runs. See [`Layout::minimum_release`].
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::Layout;
    ///
    /// # let name = format!("doc-window-select-layout-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let mut window = session.active_window().await?.expect("a window");
    ///
    /// window.select_layout(Layout::Tiled).await?;
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn select_layout(
        &mut self,
        layout: impl Into<LayoutSpec>,
    ) -> Result<&mut Self, Error> {
        let layout = layout.into();
        let argument = match &layout {
            LayoutSpec::Named(named) => {
                crate::tokio::Server::from_core(Arc::clone(&self.core))
                    .require(named.as_str(), named.minimum_release())
                    .await?;
                OsString::from(named.as_str())
            }
            LayoutSpec::Saved(saved) => {
                Self::validate_saved_layout(&self.core.format_version().await?, saved)?
            }
        };
        crate::tokio::Server::from_core(Arc::clone(&self.core))
            .validate_layouts([(argument.as_os_str(), 1)])
            .await?;

        listing::mutate(
            &self.core,
            "select-layout",
            Command::new("select-layout")
                .arg("-t")
                .arg(self.id().to_string())
                .arg("--")
                .arg(argument),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("select-layout"))?;
        Ok(self)
    }

    /// Validate a saved layout string before it reaches tmux, and return the
    /// argument to send.
    ///
    /// The guard [`Self::select_layout`] applies to a [`LayoutSpec::Saved`]
    /// value, factored out so every caller that dispatches `select-layout`
    /// with a caller-supplied string goes through the same refusal rather
    /// than reimplementing it: [`crate::tokio::plan::ops::SelectLayout`] validates
    /// each recorded operation this way before a plan's first command, and
    /// an MCP or other integration should call this (or [`Self::select_layout`]
    /// directly, when it already holds a [`Window`]) rather than building the
    /// `select-layout` command itself.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnrecognizedLayout`] for a value that is not a
    /// preset name, a unique preset prefix, a classic layout string, or
    /// JSON; [`Error::AmbiguousLayout`] for a prefix that names more than
    /// one preset available on the running release; and
    /// [`crate::tokio::ErrorKind::UnsupportedVersion`] for a preset or a JSON
    /// layout this release predates.
    pub(in crate::tokio) fn validate_saved_layout(
        version: &crate::tokio::TmuxVersion,
        saved: &OsStr,
    ) -> Result<OsString, Error> {
        // Checked here rather than left to tmux: 3.3 and 3.3a exit on a
        // value `select-layout` cannot parse, taking every session on the
        // socket with them, and `--` does not help -- it turns `-o` from
        // the undo flag into exactly such a value.
        match SavedLayout::classify(saved, version) {
            SavedLayout::Preset(named) => {
                version.require(named.as_str(), named.minimum_release())?;
                // The resolved name, not whatever prefix the caller spelled:
                // a caller who typed `tile` gets `tiled` sent, not a second
                // round of tmux's own matching.
                Ok(OsString::from(named.as_str()))
            }
            SavedLayout::Classic => Ok(saved.to_owned()),
            SavedLayout::Json => {
                version.require(
                    "a JSON layout string",
                    crate::tokio::version::since::JSON_LAYOUTS,
                )?;
                Ok(saved.to_owned())
            }
            SavedLayout::Ambiguous(candidates) => Err(Error::from_ambiguous_layout(
                saved.to_string_lossy().into_owned(),
                candidates,
            )),
            SavedLayout::Unrecognized => Err(Error::UnrecognizedLayout),
        }
    }

    /// Restart the window's command in place.
    ///
    /// Passing `None` reruns whatever the window started with. Every pane in
    /// the window is replaced by the one the command runs in, which is what
    /// makes this different from respawning a pane: [`crate::tokio::Pane::respawn`]
    /// restarts one pane and leaves its neighbours alone.
    ///
    /// # Errors
    ///
    /// Returns an error when a pane is still running and `kill` is not set.
    pub async fn respawn(
        &mut self,
        command: Option<impl Into<OsString>>,
        respawn_mode: Respawn,
    ) -> Result<&mut Self, Error> {
        self.respawn_with(respawn_mode, |respawn| {
            respawn.pane_shell_command(command.map(Into::into))
        })
        .await
    }

    /// Restart the window with an executable and literal arguments.
    ///
    /// The effect on the window is the same as [`Self::respawn`].
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the restart, including a live
    /// process under [`Respawn::OnlyIfDead`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{PaneProgram, Respawn, Window};
    ///
    /// # async fn example(window: &mut Window) -> Result<(), Box<dyn std::error::Error>> {
    /// let program = PaneProgram::new("tail")?.args(["-f", "build log"]);
    /// window.respawn_program(program, Respawn::OnlyIfDead).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn respawn_program(
        &mut self,
        program: PaneProgram,
        respawn_mode: Respawn,
    ) -> Result<&mut Self, Error> {
        self.respawn_with(respawn_mode, |respawn| respawn.pane_program(program))
            .await
    }

    async fn respawn_with(
        &mut self,
        respawn_mode: Respawn,
        append_command: impl FnOnce(Command) -> Command,
    ) -> Result<&mut Self, Error> {
        let mut respawn = Command::new("respawn-window")
            .arg("-t")
            .arg(self.id().to_string());
        if respawn_mode.kills() {
            respawn = respawn.arg("-k");
        }
        let respawn = append_command(respawn);
        listing::mutate(&self.core, "respawn-window", respawn).await?;
        self.refresh()
            .await
            .map_err(|error| error.after_effect("respawn-window"))?;
        Ok(self)
    }

    /// Move to the next named layout, and return the window.
    ///
    /// tmux steps through its own list rather than taking a name, so this is a
    /// flag on `select-layout` and not something [`Window::select_layout`]
    /// could express.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn next_layout(&mut self) -> Result<&mut Self, Error> {
        self.step_layout("-n").await
    }

    /// Move to the previous named layout, and return the window.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn previous_layout(&mut self) -> Result<&mut Self, Error> {
        self.step_layout("-p").await
    }

    /// Step through tmux's layout list in one direction.
    async fn step_layout(&mut self, flag: &'static str) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "select-layout",
            Command::new("select-layout")
                .arg(flag)
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("select-layout"))?;
        Ok(self)
    }

    /// Move the window's panes round one position, keeping the layout.
    ///
    /// The panes swap places within the arrangement rather than the
    /// arrangement changing, so a rotation of a three-pane window three times
    /// returns it to where it started.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses the rotation.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::{Rotation, SplitDirection, SplitOptions};
    ///
    /// # let name = format!("doc-window-rotate-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let mut window = session.active_window().await?.expect("a window");
    /// window.split(SplitOptions::new(SplitDirection::Below)).await?;
    ///
    /// let before: Vec<_> = window.panes().await?.iter().map(|p| p.id().clone()).collect();
    /// window.rotate(Rotation::Up).await?;
    /// let after: Vec<_> = window.panes().await?.iter().map(|p| p.id().clone()).collect();
    ///
    /// assert_ne!(before, after, "the panes moved");
    /// window.rotate(Rotation::Down).await?;
    /// let back: Vec<_> = window.panes().await?.iter().map(|p| p.id().clone()).collect();
    /// assert_eq!(before, back, "and the other way undoes it");
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn rotate(&self, rotation: Rotation) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "rotate-window",
            Command::new("rotate-window")
                .arg(rotation.flag())
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }

    /// Kill the window, closing it in every session that links it.
    ///
    /// This consumes the handle. Use [`WindowLink::unlink`] to remove only this
    /// session's link while leaving the window alive elsewhere.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn kill(self) -> Result<(), Error> {
        listing::mutate_guarded(
            &self.core,
            "kill-window",
            Command::new("kill-window")
                .arg("-t")
                .arg(self.id().to_string()),
        )
        .await
    }

    /// Run a raw tmux command against this window.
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
    /// # let name = format!("doc-window-cmd-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let window = session.active_window().await?.expect("a window");
    ///
    /// let result = window
    ///     .cmd(libtmux::tokio::Command::new("display-message").arg("-p").arg("#{window_id}"))
    ///     .await?;
    /// assert_eq!(result.stdout_lossy().trim(), window.id().to_string());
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

    /// Expand a tmux format string in this window's context.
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
    /// # let name = format!("doc-window-format-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let window = session.active_window().await?.expect("a window");
    ///
    /// let expanded = window.format("#{window_id}").await?;
    /// assert_eq!(expanded.to_string_lossy(), window.id().to_string());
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

    /// Show a message on the clients viewing this window.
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

    /// Create a pane, run an operation with it, then kill it.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] when creation, the operation, or cleanup fails.
    /// Cleanup errors carry [`Error::AfterEffect`] because creation succeeded.
    /// Use [`Self::try_with_pane`] when returning a custom error type `E` or
    /// recovering `T` after a cleanup failure.
    ///
    /// # Cancel safety
    ///
    /// While the runtime is alive, a supervisor attempts cleanup for an
    /// acknowledged pane even when the caller drops the future or panics, and
    /// [`Server::shutdown`](crate::tokio::Server::shutdown) waits for it.
    /// The `tracing` feature records cleanup failures when the caller is gone.
    pub async fn with_pane<T>(
        &self,
        options: impl Into<SplitOptions>,
        operation: impl AsyncFnOnce(&Pane) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.try_with_pane(options, operation)
            .await
            .map_err(crate::tokio::ScopeError::into_error)
    }

    /// Create a pane, run a custom-error operation with it, then kill it.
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
    /// When a failed acquisition carries a verified pane receipt, cleanup
    /// uses that receipt. If cleanup also fails, `ScopeError::Creation` holds
    /// [`Error::OperationAndCleanup`] with both original errors.
    /// An interrupted creation without a receipt may have an unknown effect
    /// and leave an unidentified pane; no cleanup by ID is attempted.
    ///
    /// # Cancel safety
    ///
    /// While the runtime is alive, a supervisor attempts cleanup for an
    /// acknowledged pane even when the caller drops the future or panics, and
    /// [`Server::shutdown`](crate::tokio::Server::shutdown) waits for it.
    /// The `tracing` feature records cleanup failures when the caller is gone.
    pub async fn try_with_pane<T, E>(
        &self,
        options: impl Into<SplitOptions>,
        operation: impl AsyncFnOnce(&Pane) -> Result<T, E>,
    ) -> Result<T, crate::tokio::ScopeError<T, E>> {
        let window = self.clone();
        let options = options.into();
        scoped::run_in(
            &self.core,
            "with-pane",
            async move {
                let result = window.split(options).await;
                let Err(primary) = result else {
                    return result;
                };
                let Some(receipt) = primary.created_pane() else {
                    return Err(primary);
                };
                let server = crate::tokio::Server::from_core(Arc::clone(&window.core));
                let cleanup = server.kill_created_pane(receipt).await;
                Error::after_cleanup(Err(primary), cleanup)
            },
            Pane::kill,
            operation,
        )
        .await
    }

    /// Resize the window to an exact size in cells.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the size.
    /// Move one edge of the window by a number of cells.
    ///
    /// This is the form a keybinding uses: "make it two columns wider" rather
    /// than a size computed from the current one.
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
    /// # let name = format!("doc-window-resize-by-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// use libtmux::tokio::ResizeDirection;
    ///
    /// let mut window = session.windows().await?.remove(0);
    ///
    /// window.resize(80, 24).await?;
    /// window.resize_by(ResizeDirection::Down, 4).await?;
    /// assert_eq!(window.height(), 28);
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn resize_by(
        &mut self,
        direction: ResizeDirection,
        cells: u32,
    ) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "resize-window",
            Command::new("resize-window")
                .arg("-t")
                .arg(self.id().to_string())
                .arg(direction.flag())
                .arg(cells.to_string()),
        )
        .await?;

        self.refresh()
            .await
            .map_err(|error| error.after_effect("resize-window"))?;
        Ok(self)
    }

    /// Link this window into another session, so both hold the same window.
    ///
    /// A linked window keeps its identity. Renaming it or splitting a pane
    /// shows up through every link. Members of the destination session group
    /// share the new placement. Use [`WindowLink::unlink`] to remove a link.
    ///
    /// `index` places the link at a window index, or appends when `None`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ServerMismatch`] when `session` belongs to another
    /// server, or an error when tmux refuses the link, including an occupied
    /// index.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let server = &libtmux::tokio::Server::builder()
    /// #     .socket_name(format!("libtmux-doc-link-to-{}", std::process::id()))
    /// #     .config_file("/dev/null")
    /// #     .build()?;
    /// # let name = format!("libtmux-linking-from-{}", std::process::id());
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |source| {
    /// # let name = format!("libtmux-linking-to-{}", std::process::id());
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |target| {
    /// let window = source.windows().await?.remove(0);
    ///
    /// window.link_to(target, None).await?;
    ///
    /// let linked = target.windows().await?;
    /// assert!(linked.iter().any(|other| other.id() == window.id()));
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn link_to(&self, session: &Session, index: Option<i32>) -> Result<(), Error> {
        self.link_with(session, index, Command::new("link-window"))
            .await
    }

    /// Link this window into `session` and leave its current window selected.
    ///
    /// This is tmux's `link-window -d`. Use an explicit index to choose the
    /// placement, or `None` to let tmux choose a free index.
    /// Members of the destination session group share the new placement.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Window::link_to`], including refusal
    /// when another window occupies the requested index.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{Session, Window};
    ///
    /// # async fn example(build: &Window, review: &Session) -> Result<(), Box<dyn std::error::Error>> {
    /// build.link_to_detached(review, Some(4)).await?;
    /// let shared = review.window_at(4).await?.ok_or("missing build link")?;
    /// assert_eq!(shared.id(), build.id());
    /// # Ok(())
    /// # }
    /// ```
    pub async fn link_to_detached(
        &self,
        session: &Session,
        index: Option<i32>,
    ) -> Result<(), Error> {
        self.link_with(session, index, Command::new("link-window").arg("-d"))
            .await
    }

    async fn link_with(
        &self,
        session: &Session,
        index: Option<i32>,
        command: Command,
    ) -> Result<(), Error> {
        self.core
            .require_same_instance(&session.core, "link-window")?;
        let target = index.map_or_else(
            || session.id().to_string(),
            |index| format!("{}:{index}", session.id()),
        );

        listing::mutate(
            &self.core,
            "link-window",
            command
                .arg("-s")
                .arg(self.id().to_string())
                .arg("-t")
                .arg(target),
        )
        .await?;

        Ok(())
    }

    /// Resize the window to an exact size in cells.
    ///
    /// Use [`Window::resize_by`] to move one edge instead.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the size.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-window-resize-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let mut window = session.windows().await?.remove(0);
    ///
    /// window.resize(100, 40).await?;
    /// assert_eq!((window.width(), window.height()), (100, 40));
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn resize(&mut self, width: u32, height: u32) -> Result<&mut Self, Error> {
        listing::mutate(
            &self.core,
            "resize-window",
            Command::new("resize-window")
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
            .map_err(|error| error.after_effect("resize-window"))?;
        Ok(self)
    }
}

/// Every placement of the same window on the same daemon compares equal.
impl PartialEq for Window {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Window {}

impl Hash for Window {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

/// A live handle to one observed window index in a session.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// # let server = &libtmux::tokio::Server::builder()
/// #     .socket_name(format!("libtmux-doc-get-{}", std::process::id()))
/// #     .config_file("/dev/null")
/// #     .build()?;
/// # let name = format!("libtmux-link-source-{}", std::process::id());
/// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |source| {
/// # let name = format!("libtmux-link-target-{}", std::process::id());
/// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |target| {
/// let window = source.active_window().await?.ok_or("missing window")?;
/// window.link_to(target, Some(9)).await?;
/// let mut link = target.windows().await?.into_iter()
///     .find(|candidate| candidate.id() == window.id())
///     .ok_or("missing target link")?.link();
/// link.select().await?;
/// assert_eq!(link.snapshot().window(), window.key());
/// link.unlink().await?;
/// assert!(server.window_by_id(window.id()).await?.is_some());
/// #     Ok::<_, Box<dyn std::error::Error>>(())
/// # }).await?;
/// #     Ok::<_, Box<dyn std::error::Error>>(())
/// # }).await?;
/// # server.shutdown().await?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct WindowLink {
    window: Window,
    snapshot: crate::tokio::WindowLinkSnapshot,
}

impl fmt::Debug for WindowLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.snapshot.fmt(f)
    }
}

impl fmt::Debug for Window {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Window")
            .field("id", &self.id())
            .field("session_id", &self.session_id())
            .field("index", &self.index())
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "query")]
impl libtmux_core::snapshot::SnapshotFields for Window {
    fn stored_field(&self, name: &str) -> Option<Availability<FieldRef<'_>>> {
        self.stored(name)
    }
}

#[cfg(feature = "query")]
impl Window {
    /// Read one field of this window's snapshot, named by the handle that
    /// filters it.
    ///
    /// Every field in [`WindowFields`] reads this way, including those with no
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
    /// use libtmux::tokio::{Availability, Window};
    ///
    /// # let name = format!("doc-window-get-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let window = session.active_window().await?.expect("a session has a window");
    /// let fields = Window::filter_fields();
    ///
    /// // The layout as shown, which only differs from the layout while zoomed.
    /// assert_eq!(
    ///     window.get(fields.window_visible_layout),
    ///     Availability::Available(window.layout()),
    /// );
    /// assert_eq!(window.get(fields.window_id), Availability::Available(window.id()));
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
        self.projection.window().stored(name)
    }
}

/// Filtering a window uses the same handles as the snapshot beneath it.
///
/// Matching and validation delegate to that snapshot, so an expression can
/// only name fields the catalog knows. The companion is re-parameterized to
/// [`Window`] so the type a listing returns is the type an expression
/// filters.
#[cfg(feature = "query")]
impl Filterable for Window {
    type Fields = WindowFields<Self>;

    const FILTER_TARGET: &'static str = <WindowInfo as Filterable>::FILTER_TARGET;

    fn filter_fields() -> Self::Fields {
        Self::Fields::for_target(Self::FILTER_TARGET)
    }

    fn __filter_matches(&self, predicate: &crate::tokio::query::__private::Predicate) -> bool {
        self.projection.window().__filter_matches(predicate)
    }

    fn __filter_validate(
        predicate: &crate::tokio::query::__private::Predicate,
    ) -> Result<(), crate::tokio::query::FilterExpressionError> {
        <WindowInfo as Filterable>::__filter_validate(predicate)
    }
}

#[cfg(feature = "query")]
impl FilterSchema for Window {
    fn __filter_schema() -> crate::tokio::query::__private::FilterSchemaDescriptor {
        <WindowInfo as FilterSchema>::__filter_schema()
    }
}

pub use libtmux_core::layout::Layout;

/// The shape of a saved layout value, read before it reaches tmux.
#[cfg_attr(test, derive(Debug, PartialEq))]
enum SavedLayout {
    /// A preset name, or a prefix of exactly one, passed as text rather than
    /// as a [`Layout`].
    Preset(Layout),
    /// tmux's checksum-prefixed string: four hex digits and a comma.
    Classic,
    /// The JSON form tmux reports from [`crate::tokio::since::JSON_LAYOUTS`].
    Json,
    /// A prefix that names more than one preset available on the running
    /// release.
    Ambiguous(Vec<&'static str>),
    /// Nothing tmux ever reported, and nothing `select-layout` can parse.
    Unrecognized,
}

impl SavedLayout {
    /// Every preset [`select_layout`](Window::select_layout) knows, in the
    /// order tmux itself declares them.
    const PRESETS: [Layout; 7] = [
        Layout::EvenHorizontal,
        Layout::EvenVertical,
        Layout::MainHorizontal,
        Layout::MainHorizontalMirrored,
        Layout::MainVertical,
        Layout::MainVerticalMirrored,
        Layout::Tiled,
    ];

    fn classify(saved: &OsStr, version: &crate::tokio::TmuxVersion) -> Self {
        let Some(text) = saved.to_str() else {
            return Self::Unrecognized;
        };
        if let Some(named) = Self::PRESETS
            .into_iter()
            .filter(|named| named.is_in(version))
            .find(|named| named.as_str() == text)
        {
            return Self::Preset(named);
        }
        // tmux's own `layout_set_lookup` is a prefix match, so `tile` and
        // `even-h` both apply on every release; matched only against the
        // presets the running release actually has, so `main-h` is unique
        // on 3.2a (five presets) even though it is ambiguous from 3.5,
        // where the mirrored pair exists. An empty string matches every
        // preset's prefix and must stay unrecognized rather than reading as
        // ambiguous among all seven.
        if !text.is_empty() {
            let candidates: Vec<Layout> = Self::PRESETS
                .into_iter()
                .filter(|named| named.is_in(version))
                .filter(|named| named.as_str().starts_with(text))
                .collect();
            match candidates.as_slice() {
                [only] => return Self::Preset(*only),
                [_, ..] => {
                    return Self::Ambiguous(
                        candidates.iter().map(|named| named.as_str()).collect(),
                    );
                }
                [] => {}
            }
        }
        // `layout_parse` reads `%hx,` and insists it consumed exactly five
        // bytes; tmux itself always writes the checksum as four lowercase
        // digits.
        let bytes = text.as_bytes();
        if bytes.len() > 5 && bytes[..4].iter().all(u8::is_ascii_hexdigit) && bytes[4] == b',' {
            return Self::Classic;
        }
        if text.starts_with('{') {
            return Self::Json;
        }
        Self::Unrecognized
    }
}

pub use libtmux_core::SplitDirection;

pub use libtmux_core::PaneSize;

pub use libtmux_core::SplitPane as SplitOptions;

/// Renders `session:id`, the form tmux targets one of a window's links by.
///
/// The id alone would be ambiguous about which link is meant, and this is the
/// spelling that can be pasted into a tmux command. It names the window by
/// identity rather than by index: an index is a place within a session, and
/// the window sitting at one changes whenever anything renumbers or unlinks,
/// so a rendered coordinate goes stale in a handle that has not refreshed and
/// reaches a different window rather than nothing.
impl fmt::Display for Window {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.session_id(), self.id())
    }
}

#[cfg(test)]
mod split_option_tests {
    use super::{SplitDirection, SplitOptions};

    #[test]
    fn split_options_redact_process_inputs() {
        let secret = "sentinel-split-process";
        let options = SplitOptions::new(SplitDirection::Below)
            .environment("TOKEN", secret)
            .command(secret);
        assert!(!format!("{options:?}").contains(secret));

        let summary = options
            .command_for_target("@1".as_ref(), "#{pane_id}")
            .summary();
        assert_eq!(summary.sensitive_argument_count(), 2);
        assert!(!summary.to_string().contains(secret));
    }
}

#[cfg(test)]
mod layout_version_tests {
    use std::ffi::OsStr;

    use super::{Layout, SavedLayout};
    use crate::tokio::TmuxVersion;

    fn classify(text: &str, raw: &[u8]) -> SavedLayout {
        let version = TmuxVersion::parse_output(raw).expect("a parsable version");
        SavedLayout::classify(OsStr::new(text), &version)
    }

    /// A development tree carries every preset its release number implies, so
    /// resolving one must ask the behaviour question rather than the
    /// conservative one: clamping a development identifier to the crate's
    /// floor hides the mirrored pair on a tmux that has it, and silently
    /// turns an ambiguous prefix back into a unique one.
    #[test]
    fn a_development_release_resolves_the_presets_it_has() {
        for raw in [b"tmux next-3.9\n".as_slice(), b"tmux master\n".as_slice()] {
            assert_eq!(
                classify("main-vertical-mirrored", raw),
                SavedLayout::Preset(Layout::MainVerticalMirrored),
                "{} names a preset this tree has",
                String::from_utf8_lossy(raw).trim(),
            );
            assert!(
                matches!(classify("main-h", raw), SavedLayout::Ambiguous(_)),
                "{}: `main-h` is a prefix of two presets once the mirrored pair exists",
                String::from_utf8_lossy(raw).trim(),
            );
        }
    }

    /// The floor still has five presets, so the same prefix is unique there.
    #[test]
    fn the_minimum_release_resolves_its_own_presets() {
        assert_eq!(
            classify("main-h", b"tmux 3.3a\n"),
            SavedLayout::Preset(Layout::MainHorizontal),
        );
        assert_eq!(
            classify("main-vertical-mirrored", b"tmux 3.3a\n"),
            SavedLayout::Unrecognized,
        );
    }
}
