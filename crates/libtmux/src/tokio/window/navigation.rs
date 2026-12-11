use std::collections::HashSet;
use std::ffi::OsStr;
use std::sync::Arc;

use super::{PaneDirection, Window};
use crate::tokio::internal::listing::{self, Pushdown as _};
use crate::tokio::pane::Pane;
use crate::tokio::session::Session;
use crate::tokio::{Command, Error, ObjectKind};

impl Window {
    /// List this window's panes, preserving any failure.
    ///
    /// Panes are addressed by window id rather than by session and index, so
    /// this returns the same panes through every link to the window.
    ///
    /// # Errors
    ///
    /// Returns an error when the list command cannot run, or when its output
    /// cannot be decoded into snapshots.
    pub async fn panes(&self) -> Result<Vec<Pane>, Error> {
        let target = self.id().to_string();
        let projections = listing::panes(&self.core, listing::Scope::Target(&target), None).await?;

        projections
            .into_iter()
            .map(|projection| Pane::new(Arc::clone(&self.core), projection))
            .collect()
    }

    /// The panes under this window that a matcher accepts, reporting why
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
    /// # let name = format!("doc-window-search-panes-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let window = session.active_window().await?.expect("a window");
    ///
    /// let fields = libtmux::tokio::Pane::filter_fields();
    /// let found = window.search_panes(&fields.pane_active.eq(true)).await?;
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
    pub async fn search_panes<M: crate::tokio::query::Matcher<Pane>>(
        &self,
        matcher: M,
    ) -> Result<Vec<Pane>, Error> {
        use crate::tokio::query::QueryIteratorExt as _;

        let all = self.panes().await?;
        Ok(all.iter().matching(matcher).cloned().collect())
    }

    /// Return the window's active pane.
    ///
    /// # Errors
    ///
    /// Returns an error when the pane listing fails. A window always has an
    /// active pane, so `Ok(None)` means the window disappeared between the
    /// snapshot and this call.
    pub async fn active_pane(&self) -> Result<Option<Pane>, Error> {
        Ok(self.panes().await?.into_iter().find(Pane::is_active))
    }

    /// Move focus one pane in this direction, and report where it landed.
    ///
    /// tmux wraps: asking to go up from the topmost pane lands on the bottom
    /// one, and a window holding a single pane stays where it is. Neither is
    /// a failure, and tmux reports neither, so this returns the pane rather
    /// than absence. A caller that wants to know whether it moved compares
    /// the returned ID with the one it started from.
    ///
    /// Direction follows the layout, not the pane index: "up" means the pane
    /// drawn above this one.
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
    /// use libtmux::tokio::{PaneDirection, SplitDirection};
    ///
    /// # let name = format!("doc-window-focus-direction-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let window = session.active_window().await?.expect("a session has a window");
    ///
    /// // Splitting leaves focus where it was, so the top pane is still active.
    /// let lower = window.split(SplitDirection::Below).await?;
    ///
    /// let moved = window.focus_direction(PaneDirection::Below).await?;
    /// assert_eq!(moved.id(), lower.id(), "focus moved down to the new pane");
    ///
    /// // Down again from the bottom wraps rather than failing.
    /// let wrapped = window.focus_direction(PaneDirection::Below).await?;
    /// assert_ne!(wrapped.id(), lower.id(), "the edge wraps back to the top");
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn focus_direction(&self, direction: PaneDirection) -> Result<Pane, Error> {
        let target = self.id().to_string();
        listing::mutate(
            &self.core,
            "select-pane",
            Command::new("select-pane")
                .arg(direction.flag())
                .arg("-t")
                .arg(&target),
        )
        .await?;

        self.active_pane()
            .await
            .map_err(|error| error.after_effect("select-pane"))?
            .ok_or_else(|| {
                Error::from_object_gone(ObjectKind::Window, target).after_effect("select-pane")
            })
    }

    /// Move to the pane that was active before this one, and return it.
    ///
    /// `None` when nothing else has been active yet, which a window holding
    /// one pane never has. That is an ordinary state rather than a failure,
    /// so it is reported as absence; an error means tmux could not be reached
    /// or refused the move for some other reason.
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
    /// use libtmux::tokio::{SplitDirection, SplitOptions};
    ///
    /// # let name = format!("doc-window-last-pane-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// let mut window = session.active_window().await?.expect("a window");
    ///
    /// // One pane, so there is nowhere to go back to and nothing broke.
    /// assert!(window.last_pane().await?.is_none());
    ///
    /// window.split(SplitOptions::new(SplitDirection::Below).select()).await?;
    /// assert!(window.last_pane().await?.is_some());
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn last_pane(&self) -> Result<Option<Pane>, Error> {
        let target = self.id().to_string();
        let result = self
            .core
            .execute(Command::new("last-pane").arg("-t").arg(&target))
            .await?;
        if !result.success() {
            let stderr = result.stderr_lossy();
            if crate::tokio::error::NO_SUCH_NEIGHBOUR.contains(&stderr.trim_end()) {
                return Ok(None);
            }
            return Err(Error::from_refused_result(
                "last-pane",
                &result,
                Some(OsStr::new(&target)),
            ));
        }

        let active = self
            .active_pane()
            .await
            .map_err(|error| error.after_effect("last-pane"))?;
        active
            .ok_or_else(|| {
                Error::from_object_gone(ObjectKind::Window, target).after_effect("last-pane")
            })
            .map(Some)
    }

    /// The sessions this window is linked into, reporting why if it cannot.
    ///
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses a listing.
    pub async fn linked_sessions(&self) -> Result<Vec<Session>, Error> {
        // The window id is a sigil and digits, so tmux matches it server-side
        // and returns only the winlink rows that reach this window.
        let links = listing::windows(
            &self.core,
            listing::Scope::Server,
            Some(&self.id().predicate("window_id")),
        )
        .await?;

        let mut sessions = Vec::with_capacity(links.len());
        let mut seen = HashSet::with_capacity(links.len());
        for link in &links {
            let session = link.link().identity().session_id();
            if !seen.insert(session.number()) {
                continue;
            }
            let infos =
                listing::sessions(&self.core, Some(&session.predicate("session_id"))).await?;
            // A session that goes away between the two listings is dropped
            // rather than reported half-formed.
            sessions.extend(
                infos
                    .into_iter()
                    .next()
                    .map(|info| Session::new(Arc::clone(&self.core), info))
                    .transpose()?,
            );
        }

        Ok(sessions)
    }
    /// Return the session this window was reached through.
    ///
    /// This re-reads tmux rather than the snapshot, so a session renamed or
    /// removed since discovery is reported as it is now. `Ok(None)` means the
    /// session no longer exists.
    ///
    /// # Errors
    ///
    /// Returns an error when the session listing fails.
    pub async fn session(&self) -> Result<Option<Session>, Error> {
        let infos = listing::sessions(&self.core, None).await?;

        infos
            .into_iter()
            .find(|info| info.session_id() == self.session_id())
            .map(|info| Session::new(Arc::clone(&self.core), info))
            .transpose()
    }

    /// Find this window's pane at the given index.
    ///
    /// # Errors
    ///
    /// Returns an error when the pane listing fails.
    pub async fn pane_at(&self, index: u32) -> Result<Option<Pane>, Error> {
        let target = self.id().to_string();
        let projections = listing::panes(
            &self.core,
            listing::Scope::Target(&target),
            Some(&index.predicate("pane_index")),
        )
        .await?;

        projections
            .into_iter()
            .next()
            .map(|projection| Pane::new(Arc::clone(&self.core), projection))
            .transpose()
    }
}
