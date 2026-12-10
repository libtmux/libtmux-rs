//! What the tools answer with.
//!
//! Every tool returns one of these rather than a string, so the shape it
//! promises is published as an output schema and the value arrives as
//! structured content. An agent reads fields instead of parsing prose, and the
//! doc comments here become the descriptions it reads while doing it.
//!
//! Lists are wrapped in a named object rather than returned bare. The protocol
//! says structured content is an object, and a wrapper leaves somewhere to put
//! a count or a cursor later without changing a shape callers already read.

use serde::Serialize;

use crate::caller::Relation;
use crate::schema::ChannelWaitOutcomeSchema;

/// Fresh release decisions for the existing tmux daemon.
///
/// # Examples
///
/// An endpoint without a daemon has a null version and empty decision lists.
///
/// ```
/// use serde_json::{json, to_value};
/// use tmux_mcp::TmuxCapabilities;
///
/// let reply = to_value(TmuxCapabilities::from(None))?;
/// assert_eq!(reply, json!({
///     "daemon_version": null, "capabilities": [], "workarounds": [],
/// }));
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "Fresh release decisions for the existing tmux daemon.")]
pub struct TmuxCapabilities {
    /// Observed daemon version, or null when the endpoint has no daemon.
    pub daemon_version: Option<String>,
    /// Named feature decisions; empty when no daemon exists.
    pub capabilities: Vec<TmuxCapability>,
    /// Exact-release workaround decisions; empty when no daemon exists.
    pub workarounds: Vec<TmuxWorkaround>,
}

/// One canonical core feature projected for the observed daemon.
///
/// # Examples
///
/// Inspect the fallback decision for muting a pane on tmux 3.6.
///
/// ```
/// use libtmux::tokio::{CapabilitySupport, DaemonCapabilities, TmuxVersion};
/// use tmux_mcp::{TmuxCapabilities, TmuxCapability};
///
/// let version = TmuxVersion::parse_output(b"tmux 3.6\n")?;
/// let capabilities = DaemonCapabilities::from_tmux_version(version);
/// let report = TmuxCapabilities::from(Some(capabilities));
/// let decision: &TmuxCapability = report.capabilities.iter()
///     .find(|feature| feature.id == "control-pane-off")
///     .ok_or("control pane decision")?;
/// assert_eq!(decision.since, "3.7");
/// assert_eq!(decision.support, CapabilitySupport::Fallback);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One canonical core feature projected for the observed daemon.")]
pub struct TmuxCapability {
    /// Stable kebab-case feature identity.
    pub id: &'static str,
    /// Human-readable name.
    pub name: &'static str,
    /// Behaviour and any fallback or refusal limits.
    pub summary: &'static str,
    /// First release whose behaviour libtmux accepts for this feature.
    pub since: String,
    /// What libtmux does below the required release.
    pub handling: libtmux::tokio::CapabilityHandling,
    /// Availability or fallback for the observed daemon.
    pub support: libtmux::tokio::CapabilitySupport,
}

/// One canonical core workaround projected for the observed daemon.
///
/// # Examples
///
/// The `break-pane` workaround is active on 3.7 and ends at 3.7a.
///
/// ```
/// use libtmux::tokio::{DaemonCapabilities, TmuxVersion};
/// use tmux_mcp::{TmuxCapabilities, TmuxWorkaround};
///
/// for (output, active) in [("tmux 3.7\n", true), ("tmux 3.7a\n", false)] {
///     let version = TmuxVersion::parse_output(output.as_bytes())?;
///     let capabilities = DaemonCapabilities::from_tmux_version(version);
///     let report = TmuxCapabilities::from(Some(capabilities));
///     let decision: &TmuxWorkaround = report.workarounds.iter()
///         .find(|workaround| workaround.id == "break-pane-misnames-windows")
///         .ok_or("break-pane workaround decision")?;
///     assert_eq!(decision.broken_in, "3.7");
///     assert_eq!(decision.fixed_in, "3.7a");
///     assert_eq!(decision.active, active);
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One canonical core workaround projected for the observed daemon.")]
pub struct TmuxWorkaround {
    /// Stable kebab-case workaround identity.
    pub id: &'static str,
    /// Human-readable name.
    pub name: &'static str,
    /// Defect and libtmux's handling of it.
    pub summary: &'static str,
    /// First affected release, inclusive.
    pub broken_in: String,
    /// First fixed release, exclusive.
    pub fixed_in: String,
    /// Whether the observed daemon falls in the affected interval.
    pub active: bool,
}

impl From<Option<libtmux::tokio::DaemonCapabilities>> for TmuxCapabilities {
    fn from(report: Option<libtmux::tokio::DaemonCapabilities>) -> Self {
        let Some(report) = report else {
            return Self {
                daemon_version: None,
                capabilities: Vec::new(),
                workarounds: Vec::new(),
            };
        };
        Self {
            daemon_version: Some(report.tmux_version().raw().to_owned()),
            capabilities: report
                .features()
                .map(|entry| {
                    let definition = entry.definition();
                    TmuxCapability {
                        id: definition.id(),
                        name: definition.name(),
                        summary: definition.summary(),
                        since: definition.since().to_string(),
                        handling: definition.handling(),
                        support: entry.support(),
                    }
                })
                .collect(),
            workarounds: report
                .workarounds()
                .map(|entry| {
                    let definition = entry.definition();
                    TmuxWorkaround {
                        id: definition.id(),
                        name: definition.name(),
                        summary: definition.summary(),
                        broken_in: definition.broken_in().to_string(),
                        fixed_in: definition.fixed_in().to_string(),
                        active: entry.active(),
                    }
                })
                .collect(),
        }
    }
}

/// One session, as the protocol sees it.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One session, as the protocol sees it.")]
pub struct SessionView {
    /// The `$`-prefixed tmux identity.
    pub id: String,
    /// The session name, absent when tmux reported none.
    pub name: String,
    /// How many windows the session holds.
    pub windows: u32,
    /// Whether any client is attached.
    pub attached: bool,
}

/// One window, as the protocol sees it.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One window, as the protocol sees it.")]
pub struct WindowView {
    /// The `@`-prefixed tmux identity.
    pub id: String,
    /// The session this window was reached through.
    pub session_id: String,
    /// The window's index within that session.
    pub index: i32,
    /// Copy this exact observed placement into `select_window` or `move_window`.
    pub link: crate::WindowLinkRef,
    /// The window name.
    pub name: String,
    /// How many panes the window holds.
    pub panes: u32,
    /// Whether this is the session's active window.
    pub active: bool,
    /// Whether more than one session links this window.
    pub linked: bool,
}

/// One pane, as the protocol sees it.
#[doc = concat!("\n\n# Examples\n\nDecode capture arguments and encode sample capture and snapshot replies in memory. No tmux connection is opened.\n\n```rust\n", include_str!("../examples/wire_capture.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One pane, as the protocol sees it.")]
pub struct PaneView {
    /// The `%`-prefixed tmux identity.
    pub id: String,
    /// The window that contains the pane.
    pub window_id: String,
    /// The command currently running.
    pub command: Option<String>,
    /// The pane's working directory.
    pub path: Option<String>,
    /// Whether this is the window's active pane.
    pub active: bool,
    /// Whether this is the pane the MCP server itself runs in.
    ///
    /// `self` only on a confirmed match of both socket and pane id; `other`
    /// for every pane that is not, including one this crate cannot prove
    /// either way; `unknown` when the server is not running inside tmux, so
    /// the question has no answer.
    pub caller: Relation,
}

/// Every session on the server.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "Every session on the server.")]
pub struct Sessions {
    /// The sessions, in tmux's own order.
    pub sessions: Vec<SessionView>,
}

/// Every window asked for.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "Every window asked for.")]
pub struct Windows {
    /// The windows, in tmux's own order.
    pub windows: Vec<WindowView>,
}

/// Every pane asked for.
#[doc = concat!("\n\n# Examples\n\nDecode capture arguments and encode sample capture and snapshot replies in memory. No tmux connection is opened.\n\n```rust\n", include_str!("../examples/wire_capture.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "Every pane asked for.")]
pub struct Panes {
    /// The panes, in tmux's own order.
    pub panes: Vec<PaneView>,
}

/// One pane inside a described window.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One pane inside a described window.")]
pub struct BranchPane {
    /// The `%`-prefixed tmux identity.
    pub id: String,
    /// The command currently running.
    pub command: Option<String>,
    /// Whether this is the window's active pane.
    pub active: bool,
}

/// One window inside a described session.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One window inside a described session.")]
pub struct BranchWindow {
    /// The `@`-prefixed tmux identity.
    pub id: String,
    /// The window's index within its session.
    pub index: i32,
    /// The window name.
    pub name: String,
    /// Whether this is the session's active window.
    pub active: bool,
    /// Whether more than one session links this window.
    pub linked: bool,
    /// The panes it holds.
    pub panes: Vec<BranchPane>,
}

/// One session with everything under it.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One session with everything under it.")]
pub struct Branch {
    /// The `$`-prefixed tmux identity.
    pub id: String,
    /// The session name.
    pub name: String,
    /// Whether any client is attached.
    pub attached: bool,
    /// The windows it holds.
    pub windows: Vec<BranchWindow>,
}

/// The whole hierarchy, in one answer.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "The whole hierarchy, in one answer.")]
pub struct Tree {
    /// Every session, with its windows and their panes.
    pub sessions: Vec<Branch>,
}

/// Whether tmux knew where the last command's output began.
///
/// Reported rather than inferred: an answer that fell back to the whole
/// screen looks exactly like a command that printed a great deal.
#[doc = concat!("\n\n# Examples\n\nDecode capture arguments and encode sample capture and snapshot replies in memory. No tmux connection is opened.\n\n```rust\n", include_str!("../examples/wire_capture.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(
    description = "Whether tmux knew where the last command's output began.\n\nReported rather than inferred: an answer that fell back to the whole\nscreen looks exactly like a command that printed a great deal."
)]
pub enum Marks {
    /// The prompt marks were there, so the text is one command's output.
    Present,
    /// tmux has the marks but this pane has none, because its shell does not
    /// emit OSC 133. fish does; bash and zsh need shell integration. The
    /// visible screen came back instead -- not the history, which would
    /// answer a request for one command with everything the pane ever wrote.
    Absent,
    /// This tmux predates `capture-pane -F`, which arrived in 3.7. The
    /// visible screen came back instead.
    Unsupported,
    /// The caller did not ask for the last command, so nothing was looked up.
    NotAsked,
}

/// What a pane is showing.
#[doc = concat!("\n\n# Examples\n\nDecode capture arguments and encode sample capture and snapshot replies in memory. No tmux connection is opened.\n\n```rust\n", include_str!("../examples/wire_capture.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "What a pane is showing.")]
pub struct Capture {
    /// The pane that was read.
    pub pane: String,
    /// The text, with lines separated by newlines.
    pub text: String,
    /// How many lines that is.
    pub lines: usize,
    /// Whether the text is one command's output, and why it is not.
    pub marks: Marks,
}

/// A pane's contents and the state a capture leaves out.
#[doc = concat!("\n\n# Examples\n\nDecode capture arguments and encode sample capture and snapshot replies in memory. No tmux connection is opened.\n\n```rust\n", include_str!("../examples/wire_capture.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "A pane's contents and the state a capture leaves out.")]
pub struct Snapshot {
    /// The pane itself.
    pub pane: PaneView,
    /// How wide it is, in columns.
    pub width: u32,
    /// How tall it is, in rows.
    pub height: u32,
    /// Where the cursor sits, counting from the left.
    pub cursor_x: Option<u32>,
    /// Where the cursor sits, counting from the top.
    pub cursor_y: Option<u32>,
    /// Whether the pane is in a mode, where keys navigate rather than type.
    pub in_mode: bool,
    /// Which mode, when it is in one.
    pub mode: Option<String>,
    /// How far it is scrolled back, when it is in copy mode.
    pub scroll_position: Option<i32>,
    /// Whether the process in it has ended.
    pub dead: bool,
    /// What the pane is showing.
    pub content: String,
    /// How many lines of it are reported.
    pub lines: usize,
    /// How many older lines were dropped to honour `max_lines`.
    pub dropped: usize,
}

/// One line of one pane that matched a search.
#[doc = concat!("\n\n# Examples\n\nDecode observation arguments and inspect sample deadline and capped-search replies without contacting tmux.\n\n```rust\n", include_str!("../examples/wire_observation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One line of one pane that matched a search.")]
pub struct MatchView {
    /// The pane the line was found in.
    pub pane: String,
    /// The window that pane belongs to.
    pub window_id: String,
    /// Which line of the capture matched, counting from the top.
    pub line: usize,
    /// The line itself.
    pub text: String,
}

/// Where a pattern was found.
#[doc = concat!("\n\n# Examples\n\nDecode observation arguments and inspect sample deadline and capped-search replies without contacting tmux.\n\n```rust\n", include_str!("../examples/wire_observation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "Where a pattern was found.")]
pub struct Matches {
    /// Every matching line, in the order the panes were read.
    pub matches: Vec<MatchView>,
    /// How many panes were read to answer this.
    pub panes_searched: usize,
    /// Whether the match ceiling was reached, so there may be more.
    pub capped: bool,
}

/// What a pane wrote since a cursor.
#[doc = concat!("\n\n# Examples\n\nThis complete program follows pane output on the configured server. It requires tmux 3.7 or newer. This type-page copy is compiled; run the standalone program against a tmux endpoint you select.\n\n```no_run\n", include_str!("../examples/follow.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "What a pane wrote since a cursor.")]
pub struct Since {
    /// The pane that was read.
    pub pane: String,
    /// The text, with escape sequences removed.
    ///
    /// After the first answer this is the raw output stream, not the rendered
    /// screen: a line redrawn in place repeats. `capture_pane` shows the
    /// screen.
    pub text: String,
    /// The cursor to pass back next time.
    pub cursor: String,
    /// Whether output between the previous cursor and this text was lost.
    pub missed: bool,
    /// Whether the pane has stopped writing for good.
    pub closed: bool,
    /// Whether this is the first answer, which reports the visible screen
    /// rather than what is new.
    pub first: bool,
}

/// The value of one tmux option.
#[doc = concat!("\n\n# Examples\n\nDecode scope arguments and encode sample environment, hook and option replies. Withheld and removed values remain distinct.\n\n```rust\n", include_str!("../examples/wire_environment.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "The value of one tmux option.")]
pub struct OptionValue {
    /// The option name.
    pub name: String,
    /// Its value, absent when it has never been set at that scope.
    pub value: Option<String>,
}

/// How a wait on a channel finished.
#[doc = concat!("\n\n# Examples\n\nDecode observation arguments and inspect sample deadline and capped-search replies without contacting tmux.\n\n```rust\n", include_str!("../examples/wire_observation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "How a wait on a channel finished.")]
pub struct ChannelWait {
    /// The channel that was waited on.
    pub channel: String,
    /// `signalled` or `deadline`.
    #[schemars(with = "ChannelWaitOutcomeSchema")]
    pub outcome: String,
}

/// A channel that was signalled.
#[doc = concat!("\n\n# Examples\n\nDecode observation arguments and inspect sample deadline and capped-search replies without contacting tmux.\n\n```rust\n", include_str!("../examples/wire_observation.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "A channel that was signalled.")]
pub struct ChannelSignal {
    /// The channel that was signalled.
    pub channel: String,
}

/// Keys that were sent.
#[doc = concat!("\n\n# Examples\n\nDecode pane input arguments and encode sample acknowledgements. This example sends no input and changes no tmux state.\n\n```rust\n", include_str!("../examples/wire_input.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "Keys that were sent.")]
pub struct Sent {
    /// The pane the caller targeted.
    pub pane: String,
    /// The effective configured recipient IDs observed before dispatch.
    ///
    /// Membership does not confirm delivery and may change after observation.
    pub panes: Vec<String>,
}

/// A pane's size after being resized.
#[doc = concat!("\n\n# Examples\n\nDecode pane input arguments and encode sample acknowledgements. This example sends no input and changes no tmux state.\n\n```rust\n", include_str!("../examples/wire_input.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "A pane's size after being resized.")]
pub struct Size {
    /// The pane that was resized.
    pub pane: String,
    /// How wide it is now, in columns.
    pub width: u32,
    /// How tall it is now, in rows.
    pub height: u32,
}

/// An object that was destroyed.
#[doc = concat!("\n\n# Examples\n\nDecode pane input arguments and encode sample acknowledgements. This example sends no input and changes no tmux state.\n\n```rust\n", include_str!("../examples/wire_input.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "An object that was destroyed.")]
pub struct Killed {
    /// The id of what was destroyed.
    pub id: String,
}

/// What tmux holds under one environment name.
#[doc = concat!("\n\n# Examples\n\nDecode scope arguments and encode sample environment, hook and option replies. Withheld and removed values remain distinct.\n\n```rust\n", include_str!("../examples/wire_environment.rs"), "\n```\n")]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(description = "What tmux holds under one environment name.")]
pub enum EnvironmentState {
    /// tmux holds a value and hands it to processes it starts.
    Set,
    /// tmux removes the name from the environment of processes it starts.
    Removed,
}

/// One tmux environment entry.
#[doc = concat!("\n\n# Examples\n\nDecode scope arguments and encode sample environment, hook and option replies. Withheld and removed values remain distinct.\n\n```rust\n", include_str!("../examples/wire_environment.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One tmux environment entry.")]
pub struct EnvironmentEntry {
    /// The variable name.
    pub name: String,
    /// Whether the name holds a value or is marked for removal.
    pub state: EnvironmentState,
    /// The value, only for a set variable whose name the operator allowed in
    /// `LIBTMUX_ENVIRONMENT_VALUES` at startup.
    pub value: Option<String>,
    /// True for a set variable whose value was not returned because the
    /// operator did not allow its name.
    pub withheld: bool,
}

/// A tmux environment, server-wide or for one session.
#[doc = concat!("\n\n# Examples\n\nDecode scope arguments and encode sample environment, hook and option replies. Withheld and removed values remain distinct.\n\n```rust\n", include_str!("../examples/wire_environment.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "A tmux environment, server-wide or for one session.")]
pub struct Environment {
    /// The entries, in tmux's own order.
    pub entries: Vec<EnvironmentEntry>,
    /// The session the environment belongs to, or absent for the server's.
    pub session: Option<String>,
}

/// One tmux hook.
#[doc = concat!("\n\n# Examples\n\nDecode scope arguments and encode sample environment, hook and option replies. Withheld and removed values remain distinct.\n\n```rust\n", include_str!("../examples/wire_environment.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "One tmux hook.")]
pub struct Hook {
    /// The hook name, such as `pane-exited`.
    pub name: String,
    /// Its index, when the hook is an array.
    pub index: Option<u32>,
    /// The command tmux runs.
    pub command: String,
}

/// The hooks set at one scope.
#[doc = concat!("\n\n# Examples\n\nDecode scope arguments and encode sample environment, hook and option replies. Withheld and removed values remain distinct.\n\n```rust\n", include_str!("../examples/wire_environment.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "The hooks set at one scope.")]
pub struct Hooks {
    /// The hooks, in tmux's own order.
    pub hooks: Vec<Hook>,
}

/// A window whose layout was set.
///
/// # Examples
///
/// The tool returns the applied native layout, which may differ from the name
/// or abbreviation in the request:
///
/// ```no_run
/// use rmcp::handler::server::wrapper::Parameters;
/// use tmux_mcp::{Layout, SelectLayoutArgs, TmuxTools, ToolError};
///
/// # async fn arrange(tools: &TmuxTools, window: String) -> Result<Layout, ToolError> {
/// let result: Layout = tools.select_layout(Parameters(SelectLayoutArgs {
///     window: window.clone(), layout: "even-horizontal".to_owned(),
/// })).await?.0;
/// assert_eq!(result.window, window);
/// Ok(result)
/// # }
/// ```
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "A window whose layout was set.")]
pub struct Layout {
    /// The window that was arranged.
    pub window: String,
    /// The layout it now has, in tmux's own syntax.
    pub layout: String,
}

/// A pane that was cleared, respawned, or retitled.
#[doc = concat!("\n\n# Examples\n\nDecode pane input arguments and encode sample acknowledgements. This example sends no input and changes no tmux state.\n\n```rust\n", include_str!("../examples/wire_input.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "A pane that was cleared, respawned, or retitled.")]
pub struct PaneChanged {
    /// The pane that changed.
    pub pane: String,
}

/// Text that was pasted into a pane.
#[doc = concat!("\n\n# Examples\n\nDecode pane input arguments and encode sample acknowledgements. This example sends no input and changes no tmux state.\n\n```rust\n", include_str!("../examples/wire_input.rs"), "\n```\n")]
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(description = "Text that was pasted into a pane.")]
pub struct Pasted {
    /// The pane it went into.
    pub pane: String,
    /// How many bytes came from `text`, excluding optional Enter.
    pub bytes: usize,
}
