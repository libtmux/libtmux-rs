use crate::tokio::internal::listing;
use crate::tokio::{Error, ObjectKind, Pane, Server, Window};
use libtmux_core::{CreatedPane, CreatedWindow};
use std::sync::Arc;

impl Server {
    /// Read a handle for the window acknowledged by either native client.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint, a replacement daemon, or a failed refresh.
    /// The error retains the supplied creation receipt.
    pub async fn inspect_window(&self, receipt: &CreatedWindow) -> Result<Window, Error> {
        self.inspect_created_window(receipt)
            .await
            .map_err(|error| error.after_creation(receipt.clone()))
    }

    async fn inspect_created_window(&self, receipt: &CreatedWindow) -> Result<Window, Error> {
        self.core
            .require_same_server(receipt.pane().server_identity(), "inspect-window")?;
        let server = self.bound_to(receipt.generation())?;
        let projection = listing::window_by_id(&server.core, &receipt.window(), None)
            .await?
            .ok_or_else(|| {
                Error::from_object_gone(ObjectKind::Window, receipt.window().to_string())
            })?;
        Window::new(Arc::clone(&server.core), projection)
            .map(|window| window.with_creation(receipt.clone()))
    }

    /// Read a handle for the pane acknowledged by either native client.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint, a replacement daemon, or a failed refresh.
    /// The error retains the supplied creation receipt.
    pub async fn inspect_pane(&self, receipt: &CreatedPane) -> Result<Pane, Error> {
        self.inspect_created_pane(receipt)
            .await
            .map_err(|error| error.after_creation(receipt.clone()))
    }

    async fn inspect_created_pane(&self, receipt: &CreatedPane) -> Result<Pane, Error> {
        self.core
            .require_same_server(receipt.pane().server_identity(), "inspect-pane")?;
        let server = self.bound_to(receipt.generation())?;
        let target = receipt.pane().id().to_string();
        let projection = listing::panes(&server.core, listing::Scope::Target(&target), None)
            .await?
            .into_iter()
            .find(|projection| projection.pane().pane_id() == &receipt.pane().id())
            .ok_or_else(|| Error::from_object_gone(ObjectKind::Pane, target))?;
        Pane::new(Arc::clone(&server.core), projection)
            .map(|pane| pane.with_creation(receipt.clone()))
    }
}
