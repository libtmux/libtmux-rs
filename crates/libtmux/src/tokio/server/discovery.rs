use std::collections::{HashMap, HashSet};
#[cfg(feature = "query")]
use std::fmt;
use std::sync::Arc;

use super::Server;
use crate::tokio::client::Client;
use crate::tokio::internal::listing;
use crate::tokio::pane::Pane;
#[cfg(feature = "query")]
use crate::tokio::query::{FilterSchema, Filterable, ManyRelation};
use crate::tokio::session::Session;
#[cfg(feature = "query")]
use crate::tokio::snapshot::{SessionFields, WindowFields};
use crate::tokio::window::Window;
use crate::tokio::{Error, PaneId, SessionId, WindowId};

impl Server {
    /// List the sessions that have at least one client attached.
    ///
    /// # Errors
    ///
    /// Returns an error when the session listing fails.
    pub async fn attached_sessions(&self) -> Result<Vec<Session>, Error> {
        let mut sessions = self.sessions().await?;
        sessions.retain(Session::is_attached);

        Ok(sessions)
    }

    pub(in crate::tokio) async fn for_discovery(&self) -> Result<Self, Error> {
        if self.core.expected_generation().is_some() {
            return Ok(self.clone());
        }
        let observation = self.core.channel_waits().begin_observation();
        let generation = self.generation().await?;
        self.core
            .channel_waits()
            .observed_generation(observation, generation)?;
        self.bound_to(generation)
    }

    /// List each underlying window once, including windows linked into multiple sessions.
    ///
    /// # Errors
    ///
    /// Returns an error if the listing fails or a row cannot be decoded.
    pub async fn windows(&self) -> Result<Vec<Window>, Error> {
        let mut windows = self.windows_by_link().await?;
        let mut seen = HashSet::new();
        windows.retain(|window| seen.insert(window.key().clone()));
        Ok(windows)
    }

    /// List each observed placement, including repeated links to the same window.
    ///
    /// # Errors
    ///
    /// Returns an error if the listing fails or a row cannot be decoded.
    pub async fn window_links(&self) -> Result<Vec<crate::tokio::WindowLink>, Error> {
        Ok(self
            .windows_by_link()
            .await?
            .into_iter()
            .map(Window::into_link)
            .collect())
    }

    async fn windows_by_link(&self) -> Result<Vec<Window>, Error> {
        let server = self.for_discovery().await?;
        let projections = listing::windows(&server.core, listing::Scope::Server, None).await?;

        projections
            .into_iter()
            .map(|projection| Window::new(Arc::clone(&server.core), projection))
            .collect()
    }

    /// List pane observations for every window link on the server.
    ///
    /// A pane appears once per link to its window, in tmux's order. Those
    /// observations share a [`Pane::key`] and carry their respective session
    /// and window index. Use [`Server::unique_panes`] when driving each physical
    /// pane once across linked windows.
    ///
    /// # Errors
    ///
    /// Returns an error when the list command cannot run, or when its output
    /// cannot be decoded into snapshots.
    pub async fn panes(&self) -> Result<Vec<Pane>, Error> {
        let server = self.for_discovery().await?;
        let projections = listing::panes(&server.core, listing::Scope::Server, None).await?;

        projections
            .into_iter()
            .map(|projection| Pane::new(Arc::clone(&server.core), projection))
            .collect()
    }

    /// List each underlying physical pane once, including panes in linked windows.
    ///
    /// Preserves tmux's first-seen ordering while deduplicating by [`Pane::key`],
    /// matching [`Server::windows`]. Use [`Server::panes`] when each link
    /// placement matters.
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

    /// List every client attached to the server, preserving any failure.
    ///
    /// # Errors
    ///
    /// Returns an error when the list command cannot run, or when its output
    /// cannot be decoded into snapshots.
    pub async fn clients(&self) -> Result<Vec<Client>, Error> {
        let server = self.for_discovery().await?;
        let infos = listing::clients(&server.core, None).await?;

        infos
            .into_iter()
            .map(|info| Client::new(Arc::clone(&server.core), info))
            .collect()
    }

    /// Find the session with this exact name.
    ///
    /// Names are compared as bytes, because tmux permits names that are not
    /// valid UTF-8.
    ///
    /// The comparison happens here rather than through tmux's `-f`, which
    /// would filter server-side but requires building a format string around
    /// the name. A name containing `#`, `}`, or a comma would change the
    /// predicate's meaning, and tmux documents no escaping for those values,
    /// so a lookup would be an injection point.
    ///
    /// This also finds a session whose name holds `:` or `.`, which `-t
    /// name` and `-t =name` both misread as a window or pane separator on
    /// every tmux release, `=` included: tmux splits a target on `:`/`.`
    /// before it looks for `=`. `docs/findings.md` has the detail, including
    /// the `name:` spelling that tmux 3.7a and later do accept for such a
    /// name. Prefer [`Session::id`] over the name for any target built after
    /// this call; an ID target parses with no split at all.
    ///
    /// # Errors
    ///
    /// Returns an error when the session listing fails.
    pub async fn session(&self, name: impl AsRef<[u8]>) -> Result<Option<Session>, Error> {
        let name = name.as_ref();

        Ok(self
            .sessions()
            .await?
            .into_iter()
            .find(|session| session.name() == name))
    }

    /// Find the session with this id.
    ///
    /// # Errors
    ///
    /// Returns an error when the session listing fails.
    pub async fn session_by_id(&self, id: &SessionId) -> Result<Option<Session>, Error> {
        let server = self.for_discovery().await?;
        // An id is a sigil and digits, so it can be handed to tmux as a
        // predicate and matched server-side. tmux returns the one row rather
        // than every row for this to scan.
        let infos = listing::sessions(&server.core, Some(id)).await?;

        infos
            .into_iter()
            .next()
            .map(|info| Session::new(Arc::clone(&server.core), info))
            .transpose()
    }

    /// Find a session by endpoint, daemon generation and ID.
    ///
    /// Returns `Ok(None)` if the same daemon no longer has this session.
    /// A new session with the same name has a different key.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint or a replacement daemon. Listing and
    /// decoding errors also reach the caller.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{Server, SessionOutcome};
    ///
    /// # pub async fn example(server: &Server, outcome: &SessionOutcome) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Some(session) = server.session_by_key(&outcome.session_key()).await? {
    ///     println!("{}", session.id());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn session_by_key(
        &self,
        key: &crate::tokio::SessionKey,
    ) -> Result<Option<Session>, Error> {
        self.core
            .require_same_server(key.server_identity(), "session-by-key")?;
        self.bound_to(key.generation())?
            .session_by_id(&key.id())
            .await
    }

    /// Find the window with this id, preferring an active link then the lowest index.
    ///
    /// A window linked into several sessions is returned once. Use
    /// [`Server::window_links`] when the placement matters.
    ///
    /// # Errors
    ///
    /// Returns an error when the window listing fails.
    pub async fn window_by_id(&self, id: &WindowId) -> Result<Option<Window>, Error> {
        let server = self.for_discovery().await?;
        listing::window_by_id(&server.core, id, None)
            .await?
            .map(|projection| Window::new(Arc::clone(&server.core), projection))
            .transpose()
    }

    /// Find the pane with this id.
    ///
    /// # Errors
    ///
    /// Returns an error when the pane listing fails.
    pub async fn pane_by_id(&self, id: &PaneId) -> Result<Option<Pane>, Error> {
        let server = self.for_discovery().await?;
        let projections = listing::panes(
            &server.core,
            listing::Scope::Server,
            Some(listing::By::Id(id)),
        )
        .await?;

        projections
            .into_iter()
            .next()
            .map(|projection| Pane::new(Arc::clone(&server.core), projection))
            .transpose()
    }

    /// Find a pane using the endpoint, daemon and pane ID in its key.
    ///
    /// A key from session creation or another client addresses the same pane.
    /// If its window is linked into several sessions, the returned handle uses
    /// one of those placements. Use a session's pane listing to select a placement.
    ///
    /// Returns `Ok(None)` if the bound daemon is running and no longer has the pane.
    ///
    /// # Errors
    ///
    /// Refuses a key from a different endpoint or daemon. Listing and decoding
    /// errors also reach the caller.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{CreatedSession, Server};
    ///
    /// # pub async fn example(server: &Server, receipt: &CreatedSession) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Some(pane) = server.pane_by_key(receipt.pane()).await? {
    ///     println!("{}", pane.id());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn pane_by_key(&self, key: &crate::tokio::PaneKey) -> Result<Option<Pane>, Error> {
        self.core
            .require_same_server(key.server_identity(), "pane-by-key")?;
        let server = self.for_discovery().await?.bound_to(key.generation())?;
        server.pane_by_id(&key.id()).await
    }

    /// Find the client attached to this terminal.
    ///
    /// # Errors
    ///
    /// Returns an error when the client listing fails.
    pub async fn client(&self, name: impl AsRef<[u8]>) -> Result<Option<Client>, Error> {
        let name = name.as_ref();

        Ok(self
            .clients()
            .await?
            .into_iter()
            .find(|client| client.name() == name))
    }

    /// Fetch the whole hierarchy with three listings.
    ///
    /// Walking down with [`Server::sessions`], then each session's windows,
    /// then each window's panes costs one command per object. tmux can answer
    /// the same question with `list-sessions`, `list-windows -a`, and
    /// `list-panes -a`, regardless of how much is running. An unbound server
    /// first discovers the daemon generation, then fences all three listings
    /// to it. After the initial version check, that is four dispatches; an
    /// already bound server reuses its generation and needs three.
    ///
    /// Use it when you want everything. Use the scoped accessors when you
    /// want one branch: they fetch less.
    ///
    /// The three listings are separate tmux commands, so this is not an
    /// atomic capture. Only sessions in the session listing become roots,
    /// and only windows in the window listing join them. Each pane carries
    /// the session and index of its parent window link. A listed session
    /// or window can remain with no observed children; empty children do
    /// not prove that the branch was empty at one instant.
    ///
    /// # Errors
    ///
    /// Returns an error when generation discovery or any listing fails.
    pub async fn hierarchy(&self) -> Result<Vec<SessionTree>, Error> {
        let server = self.for_discovery().await?;
        let (sessions, windows, panes) =
            tokio::try_join!(server.sessions(), server.windows_by_link(), server.panes(),)?;

        // Each row comes from one winlink. The window ID keeps a pane row
        // from joining a different window that occupied the same index.
        let mut panes_by_link: HashMap<_, Vec<_>> = HashMap::new();
        for pane in panes {
            let link = (
                pane.session_id().number(),
                pane.window_index(),
                pane.window_id().number(),
            );
            panes_by_link.entry(link).or_default().push(pane);
        }

        let mut windows_by_session: HashMap<u32, Vec<WindowTree>> = HashMap::new();
        for window in windows {
            let link = (
                window.session_id().number(),
                window.index(),
                window.id().number(),
            );
            let panes = panes_by_link.remove(&link).unwrap_or_default();
            windows_by_session
                .entry(window.session_id().number())
                .or_default()
                .push(WindowTree { window, panes });
        }

        Ok(sessions
            .into_iter()
            .map(|session| {
                let windows = windows_by_session
                    .remove(&session.id().number())
                    .unwrap_or_default();
                SessionTree { session, windows }
            })
            .collect())
    }

    /// Report whether a session with this exact name exists.
    ///
    /// The comparison is over raw bytes, because tmux permits session names
    /// that are not valid UTF-8. It answers correctly for a name holding
    /// `:` or `.` too, on releases that keep such a name at all -- see
    /// [`Server::session`] for what that name then cannot be targeted with.
    ///
    /// # Errors
    ///
    /// Returns an error when the session listing fails.
    pub async fn has_session(&self, name: impl AsRef<[u8]>) -> Result<bool, Error> {
        let name = name.as_ref();

        Ok(self
            .sessions()
            .await?
            .iter()
            .any(|session| session.name() == name))
    }

    /// List every session on the server, preserving any failure.
    ///
    /// # Errors
    ///
    /// Returns an error when the list command cannot run, or when its output
    /// cannot be decoded into snapshots.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-server-sessions-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    ///
    /// let sessions = server.sessions().await?;
    /// assert!(sessions.iter().any(|found| found.key() == session.key()));
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn sessions(&self) -> Result<Vec<Session>, Error> {
        let server = self.for_discovery().await?;
        let infos = listing::sessions(&server.core, None).await?;

        infos
            .into_iter()
            .map(|info| Session::new(Arc::clone(&server.core), info))
            .collect()
    }
}

/// One session and everything under it, from [`Server::hierarchy`].
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// # let name = format!("doc-server-session-tree-{}", std::process::id());
/// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
/// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
/// session.new_window("editor").await?;
///
/// // One round of listings for the whole hierarchy, rather than one call per
/// // session and another per window.
/// let tree = server.hierarchy().await?;
/// let found = tree
///     .iter()
///     .find(|branch| branch.session.key() == session.key())
///     .expect("the session just created");
/// assert_eq!(found.windows.len(), 2);
///
/// #     Ok::<_, Box<dyn std::error::Error>>(())
/// # }).await?;
/// # server.shutdown().await?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SessionTree {
    /// The session.
    pub session: Session,
    /// Its windows, in tmux's order. A window linked into several sessions
    /// appears under each of them, as the listings report it.
    pub windows: Vec<WindowTree>,
}

/// One window and its panes, from [`Server::hierarchy`].
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// use libtmux::tokio::SplitDirection;
///
/// # let name = format!("doc-server-window-tree-{}", std::process::id());
/// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
/// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
/// let window = session.active_window().await?.expect("a session has a window");
/// window.split(SplitDirection::Below).await?;
///
/// let tree = server.hierarchy().await?;
/// let panes: usize = tree
///     .iter()
///     .filter(|branch| branch.session.key() == session.key())
///     .flat_map(|branch| branch.windows.iter())
///     .map(|branch| branch.panes.len())
///     .sum();
/// assert_eq!(panes, 2);
///
/// #     Ok::<_, Box<dyn std::error::Error>>(())
/// # }).await?;
/// # server.shutdown().await?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct WindowTree {
    /// The window, carrying the link it was reached through.
    pub window: Window,
    /// Its panes in tmux's order, reached through the window's link.
    pub panes: Vec<Pane>,
}

/// Typed filter handles for [`SessionTree`].
///
/// The session's own fields sit under [`session`], and [`windows`] is the
/// relation that makes a question about a session's contents expressible.
///
/// [`session`]: SessionTreeFields::session
/// [`windows`]: SessionTreeFields::windows
///
/// # Examples
///
/// ```
/// # #[cfg(feature = "query")] {
/// use libtmux::tokio::query::Filterable as _;
/// use libtmux::tokio::{SessionTree, WindowTree};
///
/// let sessions = SessionTree::filter_fields();
/// let windows = WindowTree::filter_fields();
///
/// // The session's own fields sit beside the relation rather than behind it, so
/// // a question about the session and a question about what it contains compose.
/// let building = sessions
///     .session
///     .session_name
///     .starts_with("build")
///     .and(sessions.windows.any(windows.window.window_name.eq("editor")));
/// # let _ = building;
/// # }
/// ```
#[cfg(feature = "query")]
#[non_exhaustive]
pub struct SessionTreeFields {
    /// The session's own fields, the same set [`Session`] filters on.
    pub session: SessionFields<SessionTree>,
    /// The windows under this session.
    pub windows: ManyRelation<SessionTree, WindowTree>,
}

// Named rather than exhaustive, as the generated field sets are: every handle
// is a zero-sized name, so listing them prints a page of nothing.
#[cfg(feature = "query")]
impl fmt::Debug for SessionTreeFields {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionTreeFields")
            .finish_non_exhaustive()
    }
}

/// Typed filter handles for [`WindowTree`].
///
/// # Examples
///
/// ```
/// # #[cfg(feature = "query")] {
/// use libtmux::tokio::query::Filterable as _;
/// use libtmux::tokio::{Pane, WindowTree};
///
/// let windows = WindowTree::filter_fields();
/// let panes = Pane::filter_fields();
///
/// // `any` asks whether some pane matches, which is not the same question as
/// // filtering the panes themselves: this keeps whole windows.
/// let has_dead_pane = windows.panes.any(panes.pane_dead.eq(true));
/// # let _ = has_dead_pane;
/// # }
/// ```
#[cfg(feature = "query")]
#[non_exhaustive]
pub struct WindowTreeFields {
    /// The window's own fields, the same set [`Window`] filters on.
    pub window: WindowFields<WindowTree>,
    /// The panes in this window.
    pub panes: ManyRelation<WindowTree, Pane>,
}

#[cfg(feature = "query")]
impl fmt::Debug for WindowTreeFields {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WindowTreeFields")
            .finish_non_exhaustive()
    }
}

/// The wire name of the relation from a session to its windows.
#[cfg(feature = "query")]
const WINDOWS_RELATION: &str = "windows";

/// The wire name of the relation from a window to its panes.
#[cfg(feature = "query")]
const PANES_RELATION: &str = "panes";

/// Filtering a hierarchy branch reaches the session's fields and its windows.
///
/// A [`Session`] handle cannot carry a relation, because it does not hold its
/// windows -- it fetches them. This is the shape that does hold them, so it is
/// the shape a relation can be asked about.
#[cfg(feature = "query")]
impl Filterable for SessionTree {
    type Fields = SessionTreeFields;

    const FILTER_TARGET: &'static str = "session_tree";

    fn filter_fields() -> Self::Fields {
        Self::Fields {
            session: SessionFields::for_target(Self::FILTER_TARGET),
            windows: crate::tokio::query::__private::many_relation(
                Self::FILTER_TARGET,
                WINDOWS_RELATION,
            ),
        }
    }

    fn __filter_matches(&self, predicate: &crate::tokio::query::__private::Predicate) -> bool {
        if predicate.field() == WINDOWS_RELATION {
            return predicate.matches_many(&self.windows);
        }

        self.session.__filter_matches(predicate)
    }

    fn __filter_validate(
        predicate: &crate::tokio::query::__private::Predicate,
    ) -> Result<(), crate::tokio::query::FilterExpressionError> {
        if predicate.field() == WINDOWS_RELATION {
            return predicate.validate_many::<WindowTree>();
        }

        <Session as Filterable>::__filter_validate(predicate)
    }
}

#[cfg(feature = "query")]
impl FilterSchema for SessionTree {
    fn __filter_schema() -> crate::tokio::query::__private::FilterSchemaDescriptor {
        <Session as FilterSchema>::__filter_schema()
            .retarget(Self::FILTER_TARGET)
            .with_field(crate::tokio::query::__private::FilterFieldSchema::new(
                WINDOWS_RELATION,
                crate::tokio::query::__private::FilterValueSchema::Many(
                    crate::tokio::query::__private::filter_schema::<WindowTree>,
                ),
            ))
    }
}

/// Filtering a window branch reaches the window's fields and its panes.
#[cfg(feature = "query")]
impl Filterable for WindowTree {
    type Fields = WindowTreeFields;

    const FILTER_TARGET: &'static str = "window_tree";

    fn filter_fields() -> Self::Fields {
        Self::Fields {
            window: WindowFields::for_target(Self::FILTER_TARGET),
            panes: crate::tokio::query::__private::many_relation(
                Self::FILTER_TARGET,
                PANES_RELATION,
            ),
        }
    }

    fn __filter_matches(&self, predicate: &crate::tokio::query::__private::Predicate) -> bool {
        if predicate.field() == PANES_RELATION {
            return predicate.matches_many(&self.panes);
        }

        self.window.__filter_matches(predicate)
    }

    fn __filter_validate(
        predicate: &crate::tokio::query::__private::Predicate,
    ) -> Result<(), crate::tokio::query::FilterExpressionError> {
        if predicate.field() == PANES_RELATION {
            return predicate.validate_many::<Pane>();
        }

        <Window as Filterable>::__filter_validate(predicate)
    }
}

#[cfg(feature = "query")]
impl FilterSchema for WindowTree {
    fn __filter_schema() -> crate::tokio::query::__private::FilterSchemaDescriptor {
        <Window as FilterSchema>::__filter_schema()
            .retarget(Self::FILTER_TARGET)
            .with_field(crate::tokio::query::__private::FilterFieldSchema::new(
                PANES_RELATION,
                crate::tokio::query::__private::FilterValueSchema::Many(
                    crate::tokio::query::__private::filter_schema::<Pane>,
                ),
            ))
    }
}

impl Server {
    /// Report whether this process itself opened the control client with
    /// this pid, and it is still running.
    ///
    /// [`crate::tokio::Client::is_own`] is the usual form, and reads better: ask a handle
    /// from [`Self::clients`] rather than doing pid arithmetic. This one is
    /// for a caller that already has a pid and no handle -- reading
    /// `list-clients` itself to get sessions and pids in one command, which a
    /// per-client lookup would turn into one command each.
    ///
    /// [`crate::tokio::Pane::stream_output`], [`crate::tokio::Client::pid`] and friends can
    /// all open or report a control-mode connection; tmux counts any of them
    /// as an attached client the same as a human's terminal. A caller telling
    /// its own observation apart from an attached human reads every
    /// [`crate::tokio::Client::pid`] it cares about through this rather than
    /// tracking one connection it happened to keep, because more than one may
    /// be open at once.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-server-owns-control-client-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |_session| {
    ///
    /// // Nothing has opened a control client yet.
    /// assert!(!server.owns_control_client(std::process::id()));
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "control-mode")]
    #[must_use]
    pub fn owns_control_client(&self, pid: u32) -> bool {
        self.core.owns_control_client(pid)
    }
}
