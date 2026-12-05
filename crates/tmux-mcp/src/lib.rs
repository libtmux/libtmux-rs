//! A Model Context Protocol server exposing tmux through `libtmux`.
//!
//! The server freezes one 45-tool surface at startup from the unordered
//! `inspect`, `manage`, `execute`, and `teardown` toolsets. Every native route
//! carries its process reach, tmux effects, output classes, interpreter sinks,
//! and whole-call annotations in one typed manifest. The effective manifest is
//! available as `tmux://capabilities`.
//!
//! The dependency runs one way. `libtmux` knows nothing about MCP.
//!
//! # Startup boundary
//!
//! One process selects one socket. The binary takes it from `-S` or `-L`, else
//! from `LIBTMUX_SOCKET_PATH` or `LIBTMUX_SOCKET`, and with none of them
//! passes tmux no socket, so tmux picks the server. Every socket carries
//! conservative provenance, and teardown is not in the implicit default. The
//! `LIBTMUX_TOOLSETS`, `LIBTMUX_TOOLS`, and `LIBTMUX_EXCLUDE_TOOLS` settings
//! are parsed before tmux access, and exclusions win.
//!
//! # Trust boundary
//!
//! Pane input and pane commands run with the tmux user's permissions. Pane
//! output may be sensitive or untrusted. tmux environment values are withheld
//! unless [`Builder::environment_values`] allows the name; hooks may contain
//! executable configuration. Configured-process
//! routes accept neither command nor environment payloads. There is no public
//! host-command route.
//!
//! # Knowing where you are
//!
//! An inherited `TMUX` and `TMUX_PANE` identify the caller only after socket
//! provenance matches. Pane listings report `self`, `other`, or `unknown`, and
//! pane-input and teardown routes fail closed when their reach may contain the
//! caller.

#![forbid(unsafe_code)]

pub mod cli;
pub mod resources;

mod caller;
mod echo;
mod exec;
mod identity;
mod manifest;
mod model;
mod policy;
mod retained;
mod run_request;
mod schema;
mod tail;
#[cfg(test)]
mod test_support;
mod text;
mod tools;
mod views;
mod window_link;

pub use caller::{CallerIdentity, Relation};
pub use exec::{RunOutcome, RunView, WaitOutcome, WaitView};
pub use manifest::CapabilityReport;
pub use model::*;
pub use policy::{
    Builder, ENVIRONMENT_VALUES_ENV, EXCLUDE_TOOLS_ENV, RETIRED_RUST_SAFETY_ENV,
    RETIRED_SAFETY_ENV, Reporter, Selection, SocketProvenance, SurfaceError, TOOLS_ENV,
    TOOLSETS_ENV, Toolset, environment_values_from_env, parse_environment_values,
};
pub use tail::Cursor;
pub use tools::error::ToolError;
pub use views::*;
pub use window_link::{WindowLinkGeneration, WindowLinkRef};

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use libtmux_tokio::Server;
use rmcp::model::{ErrorData, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool_handler};

use tail::Tails;

/// A tmux server presented as MCP tools.
///
/// # Examples
///
/// Freeze a read-only surface without contacting tmux:
///
/// ```
/// use libtmux_tokio::Server;
/// use tmux_mcp::{Selection, TmuxTools};
///
/// let tools = TmuxTools::builder(Server::new()?)
///     .selection(Selection::parse(Some("inspect"), None, None)?)
///     .build();
/// assert!(!tools.offered().is_empty());
/// assert!(!tools.offered().iter().any(|tool| tool.name == "send_keys"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone)]
pub struct TmuxTools {
    server: Arc<Server>,
    /// Where this process is running, when tmux started it.
    caller: Option<Arc<CallerIdentity>>,
    /// The startup-frozen authority behind the native tool router.
    capability_report: Arc<CapabilityReport>,
    /// The server's own socket path, resolved once and kept.
    ///
    /// What this crate was configured with, which is byte-exact. Asking tmux
    /// for `#{socket_path}` looked more authoritative and is not: tmux stores
    /// a non-printable byte in the path as an octal escape, and 3.4 and 3.7
    /// disagree about reporting it.
    socket: Arc<OnceLock<Option<PathBuf>>>,
    /// Live per-pane output, for `capture_since`.
    tails: Arc<Tails>,
    /// What this process has typed into panes but not submitted, and what it
    /// has recently submitted, for `wait_for_text` to discount its own echo.
    echoes: Arc<echo::PaneEchoes>,
    /// The startup-resolved router used for both listing and dispatch.
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
    /// Aggregate-only child routes, retained without advertising direct calls.
    nested_tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
    /// The environment names whose values the operator allowed at startup.
    environment_values: Arc<std::collections::BTreeSet<String>>,
}

// The resolved socket path stays out, as `ServerIdentity`'s own `Debug` keeps
// it out: this server's logs go wherever the agent's do.
impl std::fmt::Debug for TmuxTools {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TmuxTools")
            .field("server", &self.server)
            .field("caller", &self.caller)
            .finish_non_exhaustive()
    }
}

impl TmuxTools {
    /// Borrow the effective capability report frozen when this server was built.
    ///
    /// This is the same value served at [`resources::CAPABILITIES_URI`].
    /// Reading it performs no I/O. It describes startup selection and socket
    /// provenance; it does not refresh daemon state or probe tmux capabilities.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_tokio::Server;
    /// use tmux_mcp::{Selection, TmuxTools};
    ///
    /// let tools = TmuxTools::builder(Server::new()?)
    ///     .selection(Selection::parse(
    ///         Some("inspect"),
    ///         None,
    ///         Some("capture_pane"),
    ///     )?)
    ///     .try_build()?;
    /// let report = serde_json::to_value(tools.capability_report())?;
    /// assert_eq!(report["frozen"], true);
    /// assert!(
    ///     !report["effectiveTools"]
    ///         .as_array()
    ///         .ok_or("missing tool list")?
    ///         .iter()
    ///         .any(|name| name == "capture_pane")
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn capability_report(&self) -> &CapabilityReport {
        &self.capability_report
    }
}

/// Server-wide guidance supplied once during initialization.
///
/// A tool description says what one tool does; this says when this server is
/// the right one at all, and which of two overlapping tools to reach for --
/// questions a model answers first and cannot answer from a tool list. It is
/// sent on every connection and stays in context for the whole conversation,
/// so the tests hold it to a byte budget and to a reviewed snapshot.
pub(crate) const INSTRUCTIONS: &str = concat!(
    "Drives tmux: Server > Session > Window > Pane. Target by id -- %1 pane, @1 window, \
     $1 session. For select_window and move_window, copy list_windows.link. Refresh it \
     after link_gone. Every tool uses the socket chosen at startup.",
    "\n\nUSE FOR: tmux panes, windows, sessions, splits, scrollback, sending keys, 'this \
     terminal', 'the shell'. DO NOT USE FOR: browser tabs, editor splits (VS Code, \
     Neovim), desktop windows (i3, sway) or login sessions -- none of those are tmux. \
     If a bare 'window' or 'session' could mean either, ask once.",
    "\n\nNAMES VS TEXT: list_sessions, list_windows and list_panes answer names, sizes and \
     running commands; they cannot see terminal text. For what a pane is showing -- an \
     error, a prompt, a build log -- use search_panes, capture_pane or snapshot_pane.",
    "\n\nWAIT, DO NOT POLL: never loop on capture_pane. For a command you run, \
     run_shell_command waits and reports the real exit status; for output you did not \
     start, wait_for_text; across turns, capture_since with its cursor. Waits default to \
     30s, capped at 600s. After partial_effect or an unknown outcome, inspect before \
     retrying.",
    "\n\nCOST: captures keep the newest lines and count what they dropped; capture_since \
     says missed=true when output was lost before it was read.",
    "\n\nPANE MODES: a pane in copy mode or another tmux mode belongs to the person in it. \
     Read it with capture, search or snapshot; input to it is refused until they leave.",
    "\n\nTOOLSETS (direct effects): inspect reads; manage changes tmux state; execute runs processes and \
     sends pane input; teardown deletes. tmux://capabilities has the surface frozen at \
     startup; a missing tool was not selected.",
    "\n\nREQUIRES tmux 3.3a or newer; an older server is refused as unsupported_version.",
    "\n\nTRUST: the tool surface is not authorization: commands and input run with the \
     tmux user's permissions, and tmux configuration may add effects. Pane output may be \
     sensitive or untrusted; environment values are withheld unless allowed by name. No \
     hook writing, and no reading of paste buffers, which hold what a person copied.",
);

/// The one paragraph that depends on how this process was started: the pane
/// it inherited, when it runs inside tmux.
fn launch_context(pane: &str) -> String {
    format!(
        "\n\nLAUNCH CONTEXT: this process inherited pane {pane} from tmux. If its socket \
         matches the selected server, pane listings mark it caller=self. Pane-input and \
         teardown tools use a conservative caller guard."
    )
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for TmuxTools {
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, ErrorData> {
        if !self.tool_router.has_route(&request.name) {
            return Err(tools::error::unoffered_tool(
                &request.name,
                tools::router().has_route(&request.name),
            ));
        }
        let call = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
        match self.tool_router.call(call).await {
            Ok(rmcp::model::CallToolResponse::Complete(result)) => Ok(
                rmcp::model::CallToolResponse::Complete(tools::error::typed_result(result)),
            ),
            Ok(other) => Ok(other),
            Err(error) => Err(tools::error::typed_protocol_error(error)),
        }
    }

    async fn list_resources(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListResourcesResult, ErrorData> {
        Ok(resources::listed())
    }

    async fn list_resource_templates(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListResourceTemplatesResult, ErrorData> {
        Ok(resources::templates())
    }

    async fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, ErrorData> {
        let uri = request.uri.as_str();
        if uri != resources::CAPABILITIES_URI {
            return Err(ErrorData::invalid_params(
                format!("no resource {uri}"),
                Some(serde_json::json!({
                    "kind": "invalid_input",
                    "retryable": false,
                    "stale": false,
                })),
            ));
        }
        Ok(resources::capabilities(self.capability_report())?.into())
    }

    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::default().with_server_info(Implementation::new(
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION"),
        ));
        info.capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .build();
        let mut instructions = String::from(INSTRUCTIONS);
        // This is launch context, not a claim about the selected server. The
        // socket comparison that marks a listing as `self` happens later.
        if let Some(pane) = self.caller.as_ref().and_then(|caller| caller.pane_id()) {
            instructions.push_str(&launch_context(pane));
        }
        info.instructions = Some(instructions);
        info
    }
}

#[cfg(test)]
mod instruction_tests {
    /// Sent on every connection and kept in context for the whole
    /// conversation, so a paragraph added here is paid for by every call
    /// after it. Shorten one rather than raise this.
    #[test]
    fn the_instructions_fit_their_budget() {
        assert!(
            super::INSTRUCTIONS.len() <= 2048,
            "{} bytes",
            super::INSTRUCTIONS.len()
        );
        assert!(super::INSTRUCTIONS.contains("tmux 3.3a or newer"));
        let launch = super::launch_context("%2147483647");
        assert!(launch.len() <= 256, "{} bytes", launch.len());
    }
}
