#![expect(
    missing_docs,
    reason = "native route descriptions are the protocol documentation"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use libtmux::tokio::{PaneSize, SplitDirection, SplitOptions};
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{CallToolRequestParams, ErrorData};
use rmcp::schemars;
use rmcp::service::RequestContext;
use rmcp::{tool, tool_router};
use serde::{Deserialize, Serialize};

use crate::{PaneView, SessionView, TmuxTools, WindowView};

use super::error::{ToolError, bad_input, object_gone, tmux_error};
use super::lossy;

const READ_BATCH_MAX_OPERATIONS: usize = 16;
const READ_BATCH_MAX_BYTES: usize = 1_000_000;
const READ_BATCH_TRUNCATED_ERROR: &str =
    "nested tool error was truncated to fit the batch response";

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RenameSessionArgs {
    /// The session to rename, by `$`-prefixed id or name.
    pub(crate) session: String,
    /// The new name. tmux refuses one another session has.
    pub(crate) name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RenameWindowArgs {
    /// The `@`-prefixed window id.
    pub(crate) window: String,
    /// The new name. tmux then stops renaming the window automatically.
    pub(crate) name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowSizeArgs {
    /// The `@`-prefixed window id.
    pub(crate) window: String,
    /// Width in columns.
    pub(crate) width: u32,
    /// Height in rows.
    pub(crate) height: u32,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MoveWindowArgs {
    /// The exact `link` returned by `list_windows` for the placement to move.
    pub(crate) link: crate::WindowLinkRef,
    /// The session to move the window into, by `$`-prefixed id or name.
    pub(crate) destination_session: String,
    /// The window index there. tmux refuses one already in use.
    pub(crate) destination_index: i32,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SwapPaneArgs {
    /// The `%`-prefixed pane id to move; the result describes it.
    pub(crate) source_pane: String,
    /// The `%`-prefixed pane id it trades places with.
    pub(crate) target_pane: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PaneTitleArgs {
    /// The `%`-prefixed pane id.
    pub(crate) pane: String,
    /// The new title, stored as given.
    pub(crate) title: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PositionArgs {
    /// The `@`-prefixed window id.
    pub(crate) window: String,
    /// `top-left`, `top-right`, `bottom-left`, or `bottom-right`.
    pub(crate) corner: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariablesArgs {
    /// tmux format variable names, such as `pane_current_path`.
    #[schemars(
        length(min = 1, max = 32),
        inner(regex(pattern = "^[A-Za-z][A-Za-z0-9_]*$"))
    )]
    pub names: Vec<String>,
    /// The `%`-prefixed pane to read them against. Omit to let tmux pick
    /// its current pane.
    pub pane: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct VariablesValue {
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionFlagArgs {
    /// The session to change, by `$`-prefixed id or name. Omit to change the
    /// global default.
    pub(crate) session: Option<String>,
    /// `true` turns mouse handling on; `false` turns it off.
    pub(crate) enabled: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct HistoryLimitArgs {
    /// The session to change, by `$`-prefixed id or name. Omit to change the
    /// global default.
    pub(crate) session: Option<String>,
    /// Lines of scrollback to keep per pane.
    pub(crate) limit: u32,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowFlagArgs {
    /// The `@`-prefixed window id.
    pub(crate) window: String,
    /// `true` turns synchronized input on; `false` turns it off.
    pub(crate) enabled: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct SettingChanged {
    pub(crate) name: String,
    pub(crate) target: Option<String>,
    pub(crate) value: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateWindowArgs {
    /// The session to create the window in, by `$`-prefixed id or name.
    pub(crate) session: String,
    /// The window name. Omit to let tmux name it after its running command.
    pub(crate) name: Option<String>,
    /// The window's working directory. Omit for the directory this MCP
    /// server started in.
    pub(crate) start_directory: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SplitWindowArgs {
    /// The `%`-prefixed pane to split.
    pub(crate) pane: String,
    /// Where the new pane goes relative to `pane`. Defaults to `below`.
    #[schemars(with = "Option<crate::schema::SplitDirectionSchema>")]
    pub(crate) direction: Option<String>,
    /// The new pane's share of the split, 1 to 100. Defaults to half.
    pub(crate) percent: Option<u32>,
    /// The new pane's working directory. Omit for the directory this MCP
    /// server started in, not `pane`'s current directory.
    pub(crate) start_directory: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RespawnArgs {
    /// The `%`-prefixed pane id.
    pub(crate) pane: String,
    /// Kill a running process first. Defaults to `false`, which respawns
    /// only a dead pane.
    #[serde(default)]
    pub(crate) kill_first: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SendOperation {
    /// The `%`-prefixed pane id.
    pub(crate) pane: String,
    /// Text typed literally. Key names are not interpreted. Omit to type
    /// none.
    pub(crate) text: Option<String>,
    /// tmux key names to press, in order, after any text, such as `C-c`. Omit
    /// to press none.
    pub(crate) keys: Option<Vec<String>>,
    /// Whether to press Enter afterwards.
    #[serde(default)]
    pub(crate) enter: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SendBatchArgs {
    /// The rows to send, in order, 1 to 64.
    pub(crate) operations: Vec<SendOperation>,
    /// `stop`, the default, ends at the first refused row; `continue` sends
    /// the rest.
    #[serde(default)]
    pub(crate) on_error: OnError,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchItem {
    pub(crate) index: usize,
    pub(crate) tool: String,
    pub(crate) success: bool,
    pub(crate) result: Option<serde_json::Value>,
    pub(crate) result_truncated: bool,
    pub(crate) error: Option<ErrorData>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchResult {
    pub(crate) results: Vec<BatchItem>,
    pub(crate) succeeded: usize,
    pub(crate) failed: usize,
    pub(crate) stopped_at: Option<usize>,
    pub(crate) truncated: bool,
    pub(crate) truncated_bytes: usize,
    pub(crate) on_error: OnError,
}

impl BatchResult {
    fn complete(results: Vec<BatchItem>, on_error: OnError, stopped_at: Option<usize>) -> Self {
        Self::from_results(results, on_error, stopped_at, false, 0)
    }

    fn from_results(
        results: Vec<BatchItem>,
        on_error: OnError,
        stopped_at: Option<usize>,
        truncated: bool,
        truncated_bytes: usize,
    ) -> Self {
        let succeeded = results.iter().filter(|item| item.success).count();
        Self {
            failed: results.len() - succeeded,
            succeeded,
            results,
            stopped_at,
            truncated,
            truncated_bytes,
            on_error,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BatchResultRef<'a> {
    results: &'a [BatchItem],
    succeeded: usize,
    failed: usize,
    stopped_at: Option<usize>,
    truncated: bool,
    truncated_bytes: usize,
    on_error: OnError,
}

#[derive(Default)]
struct ByteCounter(usize);

impl io::Write for ByteCounter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone)]
struct ReadBatchWire {
    request_id: rmcp::model::RequestId,
    result_type_supported: bool,
}

impl Default for ReadBatchWire {
    fn default() -> Self {
        Self {
            request_id: rmcp::model::RequestId::Number(0),
            result_type_supported: true,
        }
    }
}

impl ReadBatchWire {
    fn from_context(context: &RequestContext<rmcp::RoleServer>) -> Self {
        let result_type_supported = context.protocol_version().as_ref().is_some_and(|version| {
            version.as_str() >= rmcp::model::ProtocolVersion::V_2026_07_28.as_str()
        });
        Self {
            request_id: context.id.clone(),
            result_type_supported,
        }
    }

    fn response_bytes<T: Serialize>(&self, batch: &T) -> usize {
        let Ok(value) = serde_json::to_value(batch) else {
            return usize::MAX;
        };
        let mut result = rmcp::model::ServerResult::CallToolResult(
            rmcp::model::CallToolResult::structured(value),
        );
        if !self.result_type_supported {
            result.strip_result_type_for_legacy_peer();
        }
        let response = rmcp::model::ServerJsonRpcMessage::response(result, self.request_id.clone());
        let mut bytes = ByteCounter::default();
        serde_json::to_writer(&mut bytes, &response)
            .map_or(usize::MAX, |()| bytes.0.saturating_add(1))
    }
}

struct ReadBatchAccumulator {
    results: Vec<BatchItem>,
    truncated: bool,
    truncated_bytes: usize,
    stopped_at: Option<usize>,
    on_error: OnError,
    wire: ReadBatchWire,
}

impl Default for ReadBatchAccumulator {
    fn default() -> Self {
        Self::new(OnError::Stop)
    }
}

impl ReadBatchAccumulator {
    fn new(on_error: OnError) -> Self {
        Self::for_wire(on_error, ReadBatchWire::default())
    }

    fn for_request(on_error: OnError, context: &RequestContext<rmcp::RoleServer>) -> Self {
        Self::for_wire(on_error, ReadBatchWire::from_context(context))
    }

    const fn for_wire(on_error: OnError, wire: ReadBatchWire) -> Self {
        Self {
            results: Vec::new(),
            truncated: false,
            truncated_bytes: 0,
            stopped_at: None,
            on_error,
            wire,
        }
    }

    fn push(&mut self, item: BatchItem) -> bool {
        self.results.push(item);
        self.fit()
    }

    fn fit(&mut self) -> bool {
        while self.response_bytes() > READ_BATCH_MAX_BYTES {
            if let Some(item) = self.results.iter_mut().find(|item| item.result.is_some()) {
                let removed = item
                    .result
                    .as_ref()
                    .and_then(|result| serde_json::to_vec(result).ok())
                    .map_or(0, |encoded| encoded.len());
                item.result = None;
                item.result_truncated = true;
                self.truncated_bytes = self.truncated_bytes.saturating_add(removed);
                self.truncated = true;
                continue;
            }
            if let Some(item) = self.results.iter_mut().find(|item| {
                item.error
                    .as_ref()
                    .is_some_and(|error| error.message != READ_BATCH_TRUNCATED_ERROR)
            }) {
                let Some(error) = item.error.as_mut() else {
                    return false;
                };
                let before = serde_json::to_vec(error).map_or(0, |encoded| encoded.len());
                *error = ErrorData::new(error.code, READ_BATCH_TRUNCATED_ERROR, None);
                let after = serde_json::to_vec(error).map_or(0, |encoded| encoded.len());
                item.result_truncated = true;
                self.truncated_bytes = self
                    .truncated_bytes
                    .saturating_add(before.saturating_sub(after));
                self.truncated = true;
                continue;
            }
            return false;
        }
        true
    }

    fn response_bytes(&self) -> usize {
        let succeeded = self.results.iter().filter(|item| item.success).count();
        let view = BatchResultRef {
            failed: self.results.len() - succeeded,
            succeeded,
            results: &self.results,
            stopped_at: self.stopped_at,
            truncated: self.truncated,
            truncated_bytes: self.truncated_bytes,
            on_error: self.on_error,
        };
        self.wire.response_bytes(&view)
    }

    fn stop_at(&mut self, index: usize) {
        self.stopped_at = Some(index);
        let _ = self.fit();
    }

    fn finish(self) -> BatchResult {
        BatchResult::from_results(
            self.results,
            self.on_error,
            self.stopped_at,
            self.truncated,
            self.truncated_bytes,
        )
    }
}

#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OnError {
    #[default]
    Stop,
    Continue,
}

impl OnError {
    const fn stops(self) -> bool {
        matches!(self, Self::Stop)
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadOperation {
    pub(crate) tool: String,
    #[serde(default)]
    pub(crate) arguments: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadBatchArgs {
    /// The inspect calls to make, in order.
    #[schemars(length(min = 1, max = 16))]
    pub(crate) operations: Vec<ReadOperation>,
    /// `stop`, the default, ends at the first failed call; `continue` makes
    /// the rest.
    #[serde(default)]
    pub(crate) on_error: OnError,
}

fn is_variable_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Separates `#{session_id}` from the variable in one `get_tmux_variables`
/// expansion. U+241E, as `snapshot_pane` uses, because a `%` would be read
/// as a time conversion.
const VARIABLE_SEPARATOR: &str = "\u{241e}";

fn decode_error(message: String) -> ToolError {
    ErrorData::internal_error(
        message,
        Some(serde_json::json!({
            "kind": "decode",
            "retryable": false,
            "stale": false,
        })),
    )
    .into()
}

impl TmuxTools {
    /// Refuse a variable name the environment holds, unless the operator
    /// allowed it.
    ///
    /// tmux expands a name that is neither an option nor a format from the
    /// target session's environment and then the server's, so `#{NAME}` reads
    /// every value `show_environment` withholds.
    async fn withhold_environment_values(
        &self,
        names: impl Iterator<Item = &String>,
        sessions: &BTreeSet<String>,
    ) -> Result<(), ToolError> {
        let guarded: Vec<&String> = names
            .filter(|name| !self.environment_values.contains(*name))
            .collect();
        if guarded.is_empty() {
            return Ok(());
        }
        let mut held: BTreeSet<String> = self
            .server
            .environment_all()
            .await
            .map_err(|error| tmux_error(&error))?
            .into_keys()
            .collect();
        for session in sessions.iter().filter(|session| !session.is_empty()) {
            let id: libtmux::tokio::SessionId = session
                .parse()
                .map_err(|_| decode_error(format!("tmux expanded session_id as {session:?}")))?;
            let Some(session) = self
                .server
                .session_by_id(&id)
                .await
                .map_err(|error| tmux_error(&error))?
            else {
                return Err(object_gone("session", session));
            };
            held.extend(
                session
                    .environment_all()
                    .await
                    .map_err(|error| tmux_error(&error))?
                    .into_keys(),
            );
        }
        match guarded.into_iter().find(|name| held.contains(*name)) {
            Some(name) => Err(bad_input(format!(
                "{name} is a tmux environment variable, and its value is withheld; the \
                 operator can allow it with LIBTMUX_ENVIRONMENT_VALUES at startup"
            ))),
            None => Ok(()),
        }
    }
}

#[tool_router(router = contract_router, vis = "pub(super)")]
impl TmuxTools {
    #[tool(
        description = "Return metadata for one session.",
        title = "Get Session Info",
        meta = crate::capability_meta!(Inspect, None, [Observe], [TmuxMetadata], true, true, {
            "session" => [TmuxLookup]
        })
    )]
    pub async fn get_session_info(
        &self,
        Parameters(crate::SessionArgs { session }): Parameters<crate::SessionArgs>,
    ) -> Result<Json<SessionView>, ToolError> {
        let session = self.find_session(&session).await?;
        let foreign_attached = self.foreign_attached_sessions().await;
        Ok(Json(SessionView {
            id: session.id().to_string(),
            name: lossy(session.name()),
            windows: session.window_count(),
            attached: foreign_attached.as_ref().map_or_else(
                || session.is_attached(),
                |set| set.contains(&session.id().to_string()),
            ),
        }))
    }

    #[tool(
        description = "Return metadata for one window.",
        title = "Get Window Info",
        meta = crate::capability_meta!(Inspect, None, [Observe], [TmuxMetadata], true, true, {
            "window" => [TmuxLookup]
        })
    )]
    pub async fn get_window_info(
        &self,
        Parameters(crate::WindowArgs { window }): Parameters<crate::WindowArgs>,
    ) -> Result<Json<WindowView>, ToolError> {
        Ok(Json(Self::one_window(&self.find_window(&window).await?)))
    }

    #[tool(
        description = "Return metadata for one pane.",
        title = "Get Pane Info",
        meta = crate::capability_meta!(Inspect, None, [Observe], [TmuxMetadata], true, true, {
            "pane" => [TmuxLookup]
        })
    )]
    pub async fn get_pane_info(
        &self,
        Parameters(crate::PaneArgs { pane }): Parameters<crate::PaneArgs>,
    ) -> Result<Json<PaneView>, ToolError> {
        let pane = self.find_pane(&pane).await?;
        let socket = self.socket();
        Ok(Json(self.pane_view(&pane, socket)))
    }

    #[tool(
        description = "Find the pane touching a named window corner.",
        title = "Find Pane By Position",
        meta = crate::capability_meta!(Inspect, None, [Observe], [TmuxMetadata], true, true, {
            "window" => [TmuxLookup],
            "corner" => [TmuxLookup]
        })
    )]
    pub async fn find_pane_by_position(
        &self,
        Parameters(PositionArgs { window, corner }): Parameters<PositionArgs>,
    ) -> Result<Json<PaneView>, ToolError> {
        let panes = self
            .find_window(&window)
            .await?
            .panes()
            .await
            .map_err(|error| tmux_error(&error))?;
        let pane = panes
            .into_iter()
            .find(|pane| match corner.as_str() {
                "top-left" => pane.is_at_top() && pane.is_at_left(),
                "top-right" => pane.is_at_top() && pane.is_at_right(),
                "bottom-left" => pane.is_at_bottom() && pane.is_at_left(),
                "bottom-right" => pane.is_at_bottom() && pane.is_at_right(),
                _ => false,
            })
            .ok_or_else(|| {
                if matches!(
                    corner.as_str(),
                    "top-left" | "top-right" | "bottom-left" | "bottom-right"
                ) {
                    object_gone("pane at corner", &corner)
                } else {
                    bad_input(format!(
                        "corner must be top-left, top-right, bottom-left, or bottom-right, not {corner}"
                    ))
                }
            })?;
        let socket = self.socket();
        Ok(Json(self.pane_view(&pane, socket)))
    }

    #[tool(
        description = "Read a bounded set of tmux variables against one pane. tmux reads a \
                       name it does not know as a format from its environment, so a name the \
                       server or session environment holds is refused unless the operator \
                       listed it in LIBTMUX_ENVIRONMENT_VALUES at startup.",
        title = "Get tmux Variables",
        meta = crate::capability_meta!(
            Inspect, None,
            effects = [Observe],
            outputs = [TmuxMetadata, ConfiguredCommand],
            secrets = true,
            untrusted = true,
            sinks = {"names" => [TmuxFormat], "pane" => [TmuxLookup]},
            literalized = [],
            format_validated = ["names"],
            nested = [],
            self_bounded = false,
            always_load = false,
        )
    )]
    pub async fn get_tmux_variables(
        &self,
        Parameters(VariablesArgs { names, pane }): Parameters<VariablesArgs>,
    ) -> Result<Json<VariablesValue>, ToolError> {
        if !(1..=32).contains(&names.len()) {
            return Err(bad_input(
                "names must contain between one and 32 tmux variables".to_owned(),
            ));
        }
        let pane = match pane {
            Some(target) => Some(self.find_pane(&target).await?),
            None => None,
        };
        let mut values = BTreeMap::new();
        let mut sessions = BTreeSet::new();
        for name in names {
            if !is_variable_name(&name) {
                return Err(bad_input(format!(
                    "{name:?} is not a tmux variable name; use letters, digits, and underscores"
                )));
            }
            // The session rides along so the environment tmux consulted for
            // this very expansion is known.
            let format = format!("#{{session_id}}{VARIABLE_SEPARATOR}#{{{name}}}");
            let value = self
                .server
                .format(pane.as_ref(), &format)
                .await
                .map_err(|error| tmux_error(&error))?;
            let value = lossy(&value);
            let (session, value) = value.split_once(VARIABLE_SEPARATOR).ok_or_else(|| {
                decode_error(format!("tmux did not expand {name} with its session"))
            })?;
            sessions.insert(session.to_owned());
            values.insert(name, value.to_owned());
        }
        self.withhold_environment_values(values.keys(), &sessions)
            .await?;
        Ok(Json(VariablesValue { values }))
    }

    #[tool(
        description = "Rename one session.",
        title = "Rename Session",
        meta = crate::capability_meta!(
            Manage, None,
            effects = [Change], outputs = [TmuxMetadata], secrets = true, untrusted = true,
            sinks = {"session" => [TmuxLookup], "name" => [TmuxState, TmuxFormat]},
            literalized = ["name"], nested = [], idempotent = true, self_bounded = false,
            always_load = false,
        )
    )]
    pub async fn rename_session(
        &self,
        Parameters(RenameSessionArgs { session, name }): Parameters<RenameSessionArgs>,
    ) -> Result<Json<SessionView>, ToolError> {
        let mut session = self.find_session(&session).await?;
        session
            .rename(name)
            .await
            .map_err(|error| tmux_error(&error))?;
        let foreign_attached = self.foreign_attached_sessions().await;
        Ok(Json(SessionView {
            id: session.id().to_string(),
            name: lossy(session.name()),
            windows: session.window_count(),
            attached: foreign_attached.as_ref().map_or_else(
                || session.is_attached(),
                |set| set.contains(&session.id().to_string()),
            ),
        }))
    }

    #[tool(
        description = "Rename one window.",
        title = "Rename Window",
        meta = crate::capability_meta!(
            Manage, None,
            effects = [Change], outputs = [TmuxMetadata], secrets = true, untrusted = true,
            sinks = {"window" => [TmuxLookup], "name" => [TmuxState, TmuxFormat]},
            literalized = ["name"], nested = [], idempotent = true, self_bounded = false,
            always_load = false,
        )
    )]
    pub async fn rename_window(
        &self,
        Parameters(RenameWindowArgs { window, name }): Parameters<RenameWindowArgs>,
    ) -> Result<Json<WindowView>, ToolError> {
        let mut window = self.find_window(&window).await?;
        window
            .rename(name)
            .await
            .map_err(|error| tmux_error(&error))?;
        Ok(Json(Self::one_window(&window)))
    }

    #[tool(
        description = "Resize one window to exact cell dimensions.",
        title = "Resize Window",
        meta = crate::capability_meta!(Manage, None, [Change], [TmuxMetadata], true, true, {
            "window" => [TmuxLookup], "width" => [TmuxState], "height" => [TmuxState]
        }; idempotent)
    )]
    pub async fn resize_window(
        &self,
        Parameters(WindowSizeArgs {
            window,
            width,
            height,
        }): Parameters<WindowSizeArgs>,
    ) -> Result<Json<WindowView>, ToolError> {
        let mut window = self.find_window(&window).await?;
        window
            .resize(width, height)
            .await
            .map_err(|error| tmux_error(&error))?;
        Ok(Json(Self::one_window(&window)))
    }

    #[tool(
        description = "Move the exact listed window link to a session and index. Copy its link \
                       object from list_windows; a withdrawn or reindexed link is refused.",
        title = "Move Window",
        meta = crate::capability_meta!(Manage, None, [Change], [TmuxMetadata], true, true, {
            "link" => [TmuxLookup],
            "destination_session" => [TmuxLookup],
            "destination_index" => [TmuxState]
        })
    )]
    pub async fn move_window(
        &self,
        Parameters(MoveWindowArgs {
            link,
            destination_session,
            destination_index,
        }): Parameters<MoveWindowArgs>,
    ) -> Result<Json<WindowView>, ToolError> {
        let mut placement = self.find_window_link(&link).await?;
        let session = self.find_session(&destination_session).await?;
        placement
            .move_to(&session, destination_index)
            .await
            .map_err(|error| tmux_error(&error))?;
        Ok(Json(Self::one_window(placement.window())))
    }

    #[tool(
        description = "Swap the positions of two panes.",
        title = "Swap Panes",
        meta = crate::capability_meta!(Manage, None, [Change], [TmuxMetadata], true, true, {
            "source_pane" => [TmuxLookup], "target_pane" => [TmuxLookup]
        })
    )]
    pub async fn swap_pane(
        &self,
        Parameters(SwapPaneArgs {
            source_pane,
            target_pane,
        }): Parameters<SwapPaneArgs>,
    ) -> Result<Json<PaneView>, ToolError> {
        let target = self.find_pane(&target_pane).await?;
        let mut source = self.find_pane(&source_pane).await?;
        source
            .swap_with(&target)
            .await
            .map_err(|error| tmux_error(&error))?;
        let socket = self.socket();
        Ok(Json(self.pane_view(&source, socket)))
    }

    #[tool(
        description = "Set one pane's title.",
        title = "Set Pane Title",
        meta = crate::capability_meta!(
            Manage, None,
            effects = [Change], outputs = [TmuxMetadata], secrets = true, untrusted = true,
            sinks = {"pane" => [TmuxLookup], "title" => [TmuxState, TmuxFormat]},
            literalized = ["title"], nested = [], idempotent = true, self_bounded = false,
            always_load = false,
        )
    )]
    pub async fn set_pane_title(
        &self,
        Parameters(PaneTitleArgs { pane, title }): Parameters<PaneTitleArgs>,
    ) -> Result<Json<PaneView>, ToolError> {
        let mut pane = self.find_pane(&pane).await?;
        pane.set_title(title)
            .await
            .map_err(|error| tmux_error(&error))?;
        let socket = self.socket();
        Ok(Json(self.pane_view(&pane, socket)))
    }

    #[tool(
        description = "Set mouse handling for a session or the global session default.",
        title = "Set Mouse Enabled",
        meta = crate::capability_meta!(Manage, None, [Change], [TmuxMetadata], true, true, {
            "session" => [TmuxLookup], "enabled" => [TmuxState]
        }; idempotent)
    )]
    pub async fn set_mouse_enabled(
        &self,
        Parameters(SessionFlagArgs { session, enabled }): Parameters<SessionFlagArgs>,
    ) -> Result<Json<SettingChanged>, ToolError> {
        let value = if enabled { "on" } else { "off" };
        if let Some(name) = session.as_deref() {
            self.find_session(name)
                .await?
                .set_typed_option("mouse", enabled)
                .await
                .map_err(|error| tmux_error(&error))?;
        } else {
            self.server
                .set_typed_global_option("mouse", enabled)
                .await
                .map_err(|error| tmux_error(&error))?;
        }
        Ok(Json(SettingChanged {
            name: "mouse".to_owned(),
            target: session,
            value: value.to_owned(),
        }))
    }

    #[tool(
        description = "Set the scrollback history limit for a session or its global default. \
                       From tmux 3.7 existing panes take it too, and lowering it discards \
                       their scrollback past the new limit.",
        title = "Set History Limit",
        meta = crate::capability_meta!(Teardown, None, [Change, Delete], [TmuxMetadata], true, true, {
            "session" => [TmuxLookup], "limit" => [TmuxState]
        }; idempotent)
    )]
    pub async fn set_history_limit(
        &self,
        Parameters(HistoryLimitArgs { session, limit }): Parameters<HistoryLimitArgs>,
    ) -> Result<Json<SettingChanged>, ToolError> {
        if let Some(name) = session.as_deref() {
            self.find_session(name)
                .await?
                .set_typed_option("history-limit", limit)
                .await
                .map_err(|error| tmux_error(&error))?;
        } else {
            self.server
                .set_typed_global_option("history-limit", limit)
                .await
                .map_err(|error| tmux_error(&error))?;
        }
        Ok(Json(SettingChanged {
            name: "history-limit".to_owned(),
            target: session,
            value: limit.to_string(),
        }))
    }

    #[tool(
        description = "Create a window running its configured process.",
        title = "Create Window",
        meta = crate::capability_meta!(
            Execute, ConfiguredProcess,
            effects = [Change], outputs = [TmuxMetadata], secrets = true, untrusted = true,
            sinks = {
                "session" => [TmuxLookup], "name" => [TmuxState, TmuxFormat],
                "start_directory" => [TmuxState, TmuxFormat]
            },
            literalized = ["name", "start_directory"], nested = [],
            self_bounded = false, always_load = false,
        )
    )]
    pub async fn create_window(
        &self,
        Parameters(CreateWindowArgs {
            session,
            name,
            start_directory,
        }): Parameters<CreateWindowArgs>,
    ) -> Result<Json<WindowView>, ToolError> {
        let session = self.find_session(&session).await?;
        let mut options = name.map(libtmux::tokio::TmuxArg::from).map_or_else(
            libtmux::tokio::NewWindowOptions::unnamed,
            libtmux::tokio::NewWindowOptions::new,
        );
        if let Some(directory) = start_directory {
            options = options.start_directory(directory);
        }
        let window = session
            .new_window(options)
            .await
            .map_err(|error| tmux_error(&error))?;
        Ok(Json(Self::one_window(&window)))
    }

    #[tool(
        description = "Split a window and start the configured process with no command payload.",
        title = "Split Window",
        meta = crate::capability_meta!(
            Execute, ConfiguredProcess,
            effects = [Change], outputs = [TmuxMetadata], secrets = true, untrusted = true,
            sinks = {
                "pane" => [TmuxLookup], "direction" => [TmuxState], "percent" => [TmuxState],
                "start_directory" => [TmuxState, TmuxFormat]
            },
            literalized = ["start_directory"], nested = [],
            self_bounded = false, always_load = false,
        )
    )]
    pub async fn split_window(
        &self,
        Parameters(SplitWindowArgs {
            pane,
            direction,
            percent,
            start_directory,
        }): Parameters<SplitWindowArgs>,
    ) -> Result<Json<PaneView>, ToolError> {
        // Parsed from the same table the advertised schema is checked against,
        // so a word a client is offered is a word this accepts.
        let direction = match direction.as_deref() {
            None => SplitDirection::Below,
            Some(word) => crate::schema::split_direction(word).ok_or_else(|| {
                bad_input(format!(
                    "direction must be {}, not {word}",
                    crate::schema::words_or(&crate::schema::split_direction_words())
                ))
            })?,
        };
        let mut options = SplitOptions::new(direction);
        if let Some(percent) = percent {
            if !(1..=100).contains(&percent) {
                return Err(bad_input(format!(
                    "percent must be 1 through 100, not {percent}"
                )));
            }
            options = options.size(PaneSize::Percent(percent));
        }
        if let Some(directory) = start_directory {
            options = options.start_directory(directory);
        }
        let created = self
            .find_pane(&pane)
            .await?
            .split(options)
            .await
            .map_err(|error| tmux_error(&error))?;
        let socket = self.socket();
        Ok(Json(self.pane_view(&created, socket)))
    }

    #[tool(
        name = "respawn_pane",
        description = "Restart a pane's configured process with no command payload.",
        title = "Respawn Pane",
        meta = crate::capability_meta!(Execute, ConfiguredProcess, [Change, Delete], [TmuxMetadata], true, true, {
            "pane" => [TmuxLookup], "kill_first" => [None]
        })
    )]
    pub async fn respawn_pane_configured(
        &self,
        Parameters(RespawnArgs { pane, kill_first }): Parameters<RespawnArgs>,
    ) -> Result<Json<PaneView>, ToolError> {
        let mut pane = self.find_pane(&pane).await?;
        let mode = if kill_first {
            libtmux::tokio::Respawn::Replacing
        } else {
            libtmux::tokio::Respawn::OnlyIfDead
        };
        pane.respawn(None::<String>, mode)
            .await
            .map_err(|error| tmux_error(&error))?;
        let socket = self.socket();
        Ok(Json(self.pane_view(&pane, socket)))
    }

    #[tool(
        name = "set_synchronize_panes",
        description = "Set the window default for synchronized pane input. Individual pane \
                       overrides still determine the effective configured cohort, so enabling \
                       this can amplify what one send_keys call reaches.",
        title = "Set Synchronize Panes",
        meta = crate::capability_meta!(
            Execute, None,
            effects = [Change], outputs = [TmuxMetadata], secrets = true, untrusted = true,
            sinks = {"window" => [TmuxLookup], "enabled" => [TmuxState]},
            literalized = [], nested = [],
            amplifies_future_input = true,
            idempotent = true,
            self_bounded = false, always_load = false,
        )
    )]
    pub async fn set_synchronize_panes(
        &self,
        Parameters(WindowFlagArgs { window, enabled }): Parameters<WindowFlagArgs>,
    ) -> Result<Json<SettingChanged>, ToolError> {
        let value = if enabled { "on" } else { "off" };
        self.find_window(&window)
            .await?
            .set_typed_option("synchronize-panes", enabled)
            .await
            .map_err(|error| tmux_error(&error))?;
        Ok(Json(SettingChanged {
            name: "synchronize-panes".to_owned(),
            target: Some(window),
            value: value.to_owned(),
        }))
    }

    #[tool(
        description = "Send an ordered batch of input operations to panes. Each executed row \
                       repeats send_keys' effective synchronized-cohort, dead-pane, input-off, \
                       pane-mode, attended-client, and inherited-caller preflight, then crosses \
                       one tmux dispatch. These observations can race with tmux processing the \
                       input.",
        title = "Send Keys Batch",
        meta = crate::capability_meta!(Execute, PaneInput, [Change], [TmuxMetadata], true, true, {
            "operations" => [TmuxLookup, PaneInput], "on_error" => [None]
        })
    )]
    pub async fn send_keys_batch(
        &self,
        Parameters(SendBatchArgs {
            operations,
            on_error,
        }): Parameters<SendBatchArgs>,
    ) -> Result<Json<BatchResult>, ToolError> {
        if operations.is_empty() || operations.len() > 64 {
            return Err(bad_input(
                "operations must contain 1 through 64 items".to_owned(),
            ));
        }
        let mut results = Vec::with_capacity(operations.len());
        for (index, operation) in operations.into_iter().enumerate() {
            let tool = "send_keys".to_owned();
            let outcome = self
                .send_keys_one(crate::SendKeysArgs {
                    pane: operation.pane,
                    text: operation.text,
                    keys: operation.keys,
                    enter: operation.enter,
                })
                .await;
            match outcome {
                Ok(value) => results.push(BatchItem {
                    index,
                    tool,
                    success: true,
                    result: serde_json::to_value(value.0).ok(),
                    result_truncated: false,
                    error: None,
                }),
                Err(error) => {
                    results.push(BatchItem {
                        index,
                        tool,
                        success: false,
                        result: None,
                        result_truncated: false,
                        error: Some(error.into_error_data()),
                    });
                    if on_error.stops() {
                        break;
                    }
                }
            }
        }
        let stopped_at = on_error
            .stops()
            .then(|| results.last())
            .flatten()
            .filter(|item| !item.success)
            .map(|item| item.index);
        Ok(Json(BatchResult::complete(results, on_error, stopped_at)))
    }

    #[tool(
        description = "Call a serial batch of at most sixteen enabled inspect tools. One \
                       approval for this batch covers every enabled nested name; inner tools do \
                       not receive separate client approval. The complete JSON-RPC response \
                       line, including its request ID and newline, is capped at 1,000,000 bytes; \
                       truncated payloads and omitted bytes are explicit.",
        title = "Call Read Tools Batch",
        meta = crate::capability_meta!(
            Inspect, None,
            effects = [Observe, Change],
            outputs = [TmuxMetadata, TerminalContent, ProcessEnvironment, ConfiguredCommand],
            secrets = true,
            untrusted = true,
            sinks = {"operations" => [NestedTool], "on_error" => [None]},
            literalized = [],
            nested = [
                "list_sessions", "list_windows", "list_panes", "get_server_info",
                "get_tmux_capabilities",
                "get_session_info", "get_window_info", "get_pane_info", "capture_pane",
                "capture_since", "snapshot_pane", "search_panes", "find_pane_by_position",
                "get_tmux_variables", "show_option", "show_environment", "show_hooks"
            ],
            self_bounded = true,
            always_load = false,
        )
    )]
    pub async fn call_read_tools_batch(
        &self,
        Parameters(ReadBatchArgs {
            operations,
            on_error,
        }): Parameters<ReadBatchArgs>,
        context: RequestContext<rmcp::RoleServer>,
    ) -> Result<Json<BatchResult>, ToolError> {
        if operations.is_empty() || operations.len() > READ_BATCH_MAX_OPERATIONS {
            return Err(bad_input(format!(
                "operations must contain 1 through {READ_BATCH_MAX_OPERATIONS} items"
            )));
        }
        let allowed: BTreeSet<_> = self
            .capability_report
            .tools
            .iter()
            .find(|row| row.name == "call_read_tools_batch")
            .into_iter()
            .flat_map(|row| row.capability.nested_authority.iter().map(String::as_str))
            .collect();
        let mut batch = ReadBatchAccumulator::for_request(on_error, &context);
        batch.results.reserve(operations.len());
        for (index, operation) in operations.into_iter().enumerate() {
            let tool = operation.tool;
            if !allowed.contains(tool.as_str()) {
                if !batch.push(BatchItem {
                    index,
                    error: Some(
                        bad_input(format!("{tool} is not an enabled inspect tool"))
                            .into_error_data(),
                    ),
                    tool,
                    success: false,
                    result: None,
                    result_truncated: false,
                }) {
                    break;
                }
                if on_error.stops() {
                    batch.stop_at(index);
                    break;
                }
                continue;
            }
            let request =
                CallToolRequestParams::new(tool.clone()).with_arguments(operation.arguments);
            match self
                .nested_tool_router
                .call(ToolCallContext::new(self, request, context.clone()))
                .await
            {
                Ok(rmcp::model::CallToolResponse::Complete(result)) => {
                    let result = super::error::typed_result(result);
                    let failed = result.is_error == Some(true);
                    if !batch.push(BatchItem {
                        index,
                        tool,
                        success: !failed,
                        result: serde_json::to_value(result).ok(),
                        result_truncated: false,
                        error: None,
                    }) {
                        break;
                    }
                    if failed && on_error.stops() {
                        batch.stop_at(index);
                        break;
                    }
                }
                Ok(_) => {
                    if !batch.push(BatchItem {
                        index,
                        tool,
                        success: false,
                        result: None,
                        result_truncated: false,
                        error: Some(ErrorData::internal_error(
                            "nested tool did not complete synchronously",
                            Some(serde_json::json!({
                                "kind": "internal",
                                "retryable": false,
                                "stale": false,
                            })),
                        )),
                    }) {
                        break;
                    }
                    if on_error.stops() {
                        batch.stop_at(index);
                        break;
                    }
                }
                Err(error) => {
                    if !batch.push(BatchItem {
                        index,
                        error: Some(super::error::typed_protocol_error(error)),
                        tool,
                        success: false,
                        result: None,
                        result_truncated: false,
                    }) {
                        break;
                    }
                    if on_error.stops() {
                        batch.stop_at(index);
                        break;
                    }
                }
            }
        }
        Ok(Json(batch.finish()))
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    #[test]
    fn read_batch_caps_the_complete_json_rpc_line_for_the_request_id() {
        let request_id_text = "batch-wire-91";
        let request_id = rmcp::model::RequestId::String(request_id_text.into());
        let mut batch = ReadBatchAccumulator::for_wire(
            OnError::Stop,
            ReadBatchWire {
                request_id: request_id.clone(),
                result_type_supported: true,
            },
        );

        assert!(batch.push(BatchItem {
            index: 0,
            tool: "capture_pane".to_owned(),
            success: true,
            result: Some(serde_json::json!({
                "structuredContent": {"text": "x".repeat(499_540)}
            })),
            result_truncated: false,
            error: None,
        }));
        assert!(batch.push(BatchItem {
            index: 1,
            tool: "list_sessions".to_owned(),
            success: true,
            result: Some(serde_json::json!({
                "structuredContent": {"sessions": []}
            })),
            result_truncated: false,
            error: None,
        }));

        let result = batch.finish();
        let response = rmcp::model::CallToolResult::structured(
            serde_json::to_value(&result).expect("batch result converts to JSON"),
        );
        let envelope = rmcp::model::ServerJsonRpcMessage::response(
            rmcp::model::ServerResult::CallToolResult(response),
            request_id,
        );
        let mut line = serde_json::to_vec(&envelope).expect("JSON-RPC response serializes");
        line.push(b'\n');
        let message: serde_json::Value =
            serde_json::from_slice(&line).expect("JSON-RPC response parses");
        let report = &message["result"]["structuredContent"];

        assert_eq!(line.last(), Some(&b'\n'));
        assert_eq!(message["jsonrpc"], "2.0");
        assert_eq!(message["id"], request_id_text);
        assert!(
            line.len() <= READ_BATCH_MAX_BYTES,
            "complete JSON-RPC line is {} bytes",
            line.len()
        );
        assert_eq!(report["results"].as_array().map(Vec::len), Some(2));
        assert_eq!(report["results"][0]["index"], 0);
        assert_eq!(report["results"][1]["index"], 1);
        assert_eq!(report["truncated"], true);
        assert!(
            report["truncatedBytes"]
                .as_u64()
                .is_some_and(|bytes| bytes > 0)
        );
        assert!(
            report["results"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["resultTruncated"] == true))
        );
    }

    #[test]
    fn read_batch_caps_the_full_outer_response_at_one_million_bytes() {
        let item = |index, text: String| BatchItem {
            index,
            tool: "capture_pane".to_owned(),
            success: true,
            result: Some(serde_json::json!({
                "structuredContent": {"text": text}
            })),
            result_truncated: false,
            error: None,
        };
        let mut batch = ReadBatchAccumulator::default();

        assert!(batch.push(item(0, "x".repeat(510_000))));
        let result = batch.finish();
        let encoded = ReadBatchWire::default().response_bytes(&result);
        let report = serde_json::to_value(&result).expect("batch result converts to JSON");

        assert_eq!(report["truncated"], true);
        assert!(
            report["truncatedBytes"]
                .as_u64()
                .is_some_and(|bytes| bytes > 0)
        );
        assert_eq!(report["results"][0]["resultTruncated"], true);
        assert_eq!(report["onError"], "stop");
        assert!(report.get("truncated_bytes").is_none());
        assert!(report["results"][0].get("result_truncated").is_none());
        assert_eq!(result.results.len(), 1);
        assert!(encoded <= 1_000_000, "{encoded} bytes");
    }

    #[test]
    fn read_batch_preserves_every_executed_error_row_when_it_truncates() {
        let mut batch = ReadBatchAccumulator::new(OnError::Continue);

        for index in 0..READ_BATCH_MAX_OPERATIONS {
            assert!(batch.push(BatchItem {
                index,
                tool: "get_pane_info".to_owned(),
                success: false,
                result: None,
                result_truncated: false,
                error: Some(ErrorData::invalid_params("x".repeat(70_000), None)),
            }));
        }

        let result = batch.finish();
        let encoded = ReadBatchWire::default().response_bytes(&result);

        assert_eq!(result.results.len(), READ_BATCH_MAX_OPERATIONS);
        assert_eq!(result.failed, READ_BATCH_MAX_OPERATIONS);
        assert_eq!(result.succeeded, 0);
        assert!(result.truncated);
        assert!(result.truncated_bytes > 0);
        assert!(result.results.iter().all(|item| item.error.is_some()));
        assert_eq!(
            result
                .results
                .iter()
                .map(|item| item.index)
                .collect::<Vec<_>>(),
            (0..READ_BATCH_MAX_OPERATIONS).collect::<Vec<_>>()
        );
        assert!(encoded <= 1_000_000, "{encoded} bytes");
    }
}
