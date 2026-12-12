use rmcp::schemars;
use serde::Deserialize;

use crate::schema::{
    OptionScopeSchema, ResizeDirectionSchema, SelectPaneDirectionSchema,
    SelectWindowDirectionSchema,
};

/// Arguments naming one session.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments naming one session.")]
pub struct SessionArgs {
    /// The session, by `$`-prefixed id as `list_sessions` reports it, or by
    /// name.
    pub session: String,
}

/// Arguments for creating a session.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for creating a session.")]
pub struct CreateSessionArgs {
    /// The name for the new session. It must not already exist.
    pub name: String,
    /// The first window's working directory. Omit for the directory this MCP
    /// server started in.
    pub start_directory: Option<String>,
}

/// Arguments naming one pane.
#[doc = concat!("\n\n# Examples\n\nDecode capture arguments and encode sample capture and snapshot replies in memory. No tmux connection is opened.\n\n```rust\n", include_str!("../examples/wire_capture.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments naming one pane.")]
pub struct PaneArgs {
    /// The `%`-prefixed pane id, as `list_panes` reports it.
    pub pane: String,
}

/// Arguments naming one window.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments naming one window.")]
pub struct WindowArgs {
    /// The `@`-prefixed window id, as `list_windows` reports it.
    pub window: String,
}

/// Arguments for moving focus between panes.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for moving focus between panes.")]
pub struct SelectPaneArgs {
    /// The `%`-prefixed pane to select, or to move relative to.
    pub pane: String,
    /// Move relative to that pane instead of selecting it.
    ///
    /// `up`, `down`, `left`, and `right` follow the layout, so `up` selects
    /// whatever pane is drawn above. `last` returns to the previously active
    /// pane, and `next` and `previous` step through the window's panes in
    /// order. Omit to select the named pane itself.
    #[schemars(with = "Option<SelectPaneDirectionSchema>")]
    pub direction: Option<String>,
}

/// Arguments for running a command and waiting for it.
#[doc = concat!("\n\n# Examples\n\nThis complete program runs and waits in its own scoped session on the configured server. It requires tmux 3.7 or newer. This type-page copy is compiled; run the standalone program against a tmux endpoint you select.\n\n```no_run\n", include_str!("../examples/run_and_wait.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for running a command and waiting for it.")]
pub struct RunCommandArgs {
    /// The `%`-prefixed pane to run in.
    pub pane: String,
    /// The command for the pane's trusted POSIX-compatible shell.
    ///
    /// Shell reserved words and special builtins must retain their standard
    /// meanings. The command runs inside a subshell, so several lines are fine
    /// and a bare `exit` does not end the pane's own shell. Invalid syntax is
    /// contained and completes with the shell's nonzero status. Valid inherited
    /// Bash and zsh `ERR` and `DEBUG` traps remain visible to the command while
    /// the pane's parent-shell traps and options remain unchanged.
    pub command: String,
    /// How long to allow, in seconds. Defaults to 30, capped at 600.
    pub seconds: Option<u64>,
    /// Whether to keep the command out of the shell's history.
    #[serde(default)]
    pub suppress_history: bool,
}

/// Arguments for reading a tmux environment.
#[doc = concat!("\n\n# Examples\n\nDecode scope arguments and encode sample environment, hook and option replies. Withheld and removed values remain distinct.\n\n```rust\n", include_str!("../examples/wire_environment.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for reading a tmux environment.")]
pub struct ShowEnvironmentArgs {
    /// The session whose environment to read, by `$`-prefixed id or name.
    ///
    /// Omit for the server's own.
    pub session: Option<String>,
}

/// Arguments for reading the hooks set at a scope.
#[doc = concat!("\n\n# Examples\n\nDecode scope arguments and encode sample environment, hook and option replies. Withheld and removed values remain distinct.\n\n```rust\n", include_str!("../examples/wire_environment.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for reading the hooks set at a scope.")]
pub struct ShowHooksArgs {
    /// The session whose hooks to read, by `$`-prefixed id or name. Omit for
    /// the server's own.
    pub session: Option<String>,
}

/// Arguments for arranging a window's panes.
///
/// # Examples
///
/// ```
/// use tmux_mcp::SelectLayoutArgs;
///
/// let request: SelectLayoutArgs = serde_json::from_value(serde_json::json!({
///     "window": "@4", "layout": "even-horizontal",
/// }))?;
/// assert_eq!(request.window, "@4");
/// assert_eq!(request.layout, "even-horizontal");
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for arranging a window's panes.")]
pub struct SelectLayoutArgs {
    /// The `@`-prefixed window to arrange.
    pub window: String,
    /// A saved tmux layout, or a named layout and its unique abbreviation.
    ///
    /// The names are `even-horizontal`, `even-vertical`, `main-horizontal`,
    /// `main-vertical` and `tiled`. The running daemon determines which names
    /// and abbreviations are supported; mirrored main layouts require tmux 3.5.
    pub layout: String,
}

/// Arguments for putting text into a pane without typing it.
#[doc = concat!("\n\n# Examples\n\nDecode pane input arguments and encode sample acknowledgements. This example sends no input and changes no tmux state.\n\n```rust\n", include_str!("../examples/wire_input.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for putting text into a pane without typing it.")]
pub struct PasteTextArgs {
    /// The `%`-prefixed pane to paste into.
    pub pane: String,
    /// The text to deliver.
    pub text: String,
    /// Whether to append Enter to the same paste block.
    #[serde(default)]
    pub enter: bool,
}

/// Arguments for waiting until a pane says something.
#[doc = concat!("\n\n# Examples\n\nThis complete program runs and waits in its own scoped session on the configured server. It requires tmux 3.7 or newer. This type-page copy is compiled; run the standalone program against a tmux endpoint you select.\n\n```no_run\n", include_str!("../examples/run_and_wait.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for waiting until a pane says something.")]
pub struct WaitForTextArgs {
    /// The `%`-prefixed pane to watch.
    pub pane: String,
    /// Text that ends the wait successfully. Omit to wait for any output.
    #[schemars(length(max = 32))]
    pub patterns: Option<Vec<String>>,
    /// Text that ends the wait as a failure, reported as `stopped`. Omit for
    /// none.
    ///
    /// Give the failure markers you already know — `error:`, `Traceback` — and
    /// a failed run returns at once instead of at the deadline.
    #[schemars(length(max = 32))]
    pub stop: Option<Vec<String>>,
    /// Read both lists as regular expressions rather than literal text.
    #[serde(default)]
    pub regex: bool,
    /// Match case. Off by default.
    #[serde(default)]
    pub match_case: bool,
    /// How long to wait, in seconds. Defaults to 30, capped at 600.
    pub seconds: Option<u64>,
}

/// Arguments for reading what a pane wrote since last time.
#[doc = concat!("\n\n# Examples\n\nThis complete program follows pane output on the configured server. It requires tmux 3.7 or newer. This type-page copy is compiled; run the standalone program against a tmux endpoint you select.\n\n```no_run\n", include_str!("../examples/follow.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for reading what a pane wrote since last time.")]
pub struct CaptureSinceArgs {
    /// The `%`-prefixed pane to read.
    pub pane: String,
    /// The cursor from the previous call. Omit to start watching.
    pub cursor: Option<String>,
}

/// Arguments for moving focus between windows.
#[doc = concat!("\n\n# Examples\n\nCopy the observed window placement into a focus request, and encode a sample hierarchy. This example performs no I/O.\n\n```rust\n", include_str!("../examples/wire_navigation.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for moving focus between windows.")]
pub struct SelectWindowArgs {
    /// The exact `link` returned by `list_windows` for the intended placement.
    pub link: crate::WindowLinkRef,
    /// Move relative to that window instead of selecting it.
    ///
    /// `next` and `previous` step through the session in index order, and
    /// `last` returns to the previously active window. Omit to select the
    /// named window itself.
    #[schemars(with = "Option<SelectWindowDirectionSchema>")]
    pub direction: Option<String>,
}

/// Arguments for searching what panes are showing.
#[doc = concat!("\n\n# Examples\n\nDecode observation arguments and inspect sample deadline and capped-search replies without contacting tmux.\n\n```rust\n", include_str!("../examples/wire_observation.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for searching what panes are showing.")]
pub struct SearchPanesArgs {
    /// The text to look for.
    #[schemars(length(max = 4096))]
    pub pattern: String,
    /// Read the pattern as a regular expression rather than literal text.
    #[serde(default)]
    pub regex: bool,
    /// Match case. Off by default.
    #[serde(default)]
    pub match_case: bool,
    /// Search scrollback as well as the visible screen.
    #[serde(default)]
    pub history: bool,
    /// Only search panes in this session, by `$`-prefixed id or name. Omit
    /// for every session.
    pub session: Option<String>,
    /// Only search panes in this window, by `@`-prefixed id. Omit for every
    /// window.
    pub window: Option<String>,
}

/// Arguments for reading a tmux option.
#[doc = concat!("\n\n# Examples\n\nDecode scope arguments and encode sample environment, hook and option replies. Withheld and removed values remain distinct.\n\n```rust\n", include_str!("../examples/wire_environment.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for reading a tmux option.")]
pub struct OptionArgs {
    /// The option name, such as `history-limit` or a user option like `@theme`.
    pub name: String,
    /// Which tmux object the option belongs to.
    ///
    /// One of `server`, `global-session`, `global-window`, `session`,
    /// `window`, or `pane`. Defaults to `global-session`, which is what
    /// setting an option without a target means in tmux.
    #[schemars(with = "Option<OptionScopeSchema>")]
    pub scope: Option<String>,
    /// The `$`, `@` or `%`-prefixed id, for the scopes that need one. Omit
    /// for the others.
    pub target: Option<String>,
}

/// Arguments for reading a pane's whole state.
#[doc = concat!("\n\n# Examples\n\nDecode capture arguments and encode sample capture and snapshot replies in memory. No tmux connection is opened.\n\n```rust\n", include_str!("../examples/wire_capture.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for reading a pane's whole state.")]
pub struct SnapshotArgs {
    /// The `%`-prefixed pane id.
    pub pane: String,
    /// The most content lines to return, oldest dropped first.
    ///
    /// Defaults to the whole visible screen. The end of a pane is what says
    /// what just happened, so a limit keeps the end.
    pub max_lines: Option<usize>,
    /// Include scrollback rather than only the visible screen.
    #[serde(default)]
    pub history: bool,
}

/// Arguments for waiting on a tmux channel.
#[doc = concat!("\n\n# Examples\n\nDecode observation arguments and inspect sample deadline and capped-search replies without contacting tmux.\n\n```rust\n", include_str!("../examples/wire_observation.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for waiting on a tmux channel.")]
pub struct WaitForChannelArgs {
    /// The channel name shared with the sender.
    pub channel: String,
    /// How long to wait, in seconds. Defaults to 30, capped at 600.
    pub seconds: Option<u64>,
}

/// Arguments for signaling a tmux channel.
#[doc = concat!("\n\n# Examples\n\nDecode a signal and a wait for the same channel without contacting tmux.\n\n```rust\n", include_str!("../examples/wire_observation.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for signaling a tmux channel.")]
pub struct SignalChannelArgs {
    /// The channel name shared with the waiters.
    pub channel: String,
}

/// Arguments for resizing a pane.
#[doc = concat!("\n\n# Examples\n\nDecode pane input arguments and encode sample acknowledgements. This example sends no input and changes no tmux state.\n\n```rust\n", include_str!("../examples/wire_input.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for resizing a pane.")]
pub struct ResizePaneArgs {
    /// The `%`-prefixed pane id.
    pub pane: String,
    /// Which edge to move: `up`, `down`, `left`, or `right`.
    #[schemars(with = "ResizeDirectionSchema")]
    pub direction: String,
    /// How many rows or columns to move it by.
    pub cells: u32,
}

/// Arguments for reading a pane.
#[doc = concat!("\n\n# Examples\n\nDecode capture arguments and encode sample capture and snapshot replies in memory. No tmux connection is opened.\n\n```rust\n", include_str!("../examples/wire_capture.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for reading a pane.")]
pub struct CapturePaneArgs {
    /// The `%`-prefixed pane id.
    pub pane: String,
    /// Read the whole history rather than the visible screen.
    #[serde(default)]
    pub history: bool,
    /// Return only the last command's output, when the shell marks its
    /// prompts.
    ///
    /// Answers far less than the history, because it starts where the last
    /// command's output began. When the pane's shell does not mark its
    /// prompts -- fish does, bash and zsh do not -- this reports
    /// `marks: "absent"` and returns the visible screen instead.
    #[serde(default)]
    pub last_command: bool,
    /// Start at this line. Zero is the top of the screen, negative is
    /// scrollback. Omit for the top of the screen, or of the scrollback with
    /// `history`.
    pub start: Option<i32>,
    /// End at this line. Omit for the bottom of the screen.
    pub end: Option<i32>,
}

/// Arguments for sending input to a pane.
#[doc = concat!("\n\n# Examples\n\nDecode pane input arguments and encode sample acknowledgements. This example sends no input and changes no tmux state.\n\n```rust\n", include_str!("../examples/wire_input.rs"), "\n```\n")]
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(description = "Arguments for sending input to a pane.")]
pub struct SendKeysArgs {
    /// The `%`-prefixed pane id.
    pub pane: String,
    /// Text typed literally into the pane. Key names are not interpreted. Omit
    /// to type none.
    pub text: Option<String>,
    /// tmux key names to press, in order, after any text.
    ///
    /// These are interpreted rather than typed, which is the only way to send
    /// a key that has no character: `C-c` to interrupt, `Escape`, `Up`,
    /// `C-d`. Sending `C-c` as `text` would type those three characters.
    /// Omit to press none.
    pub keys: Option<Vec<String>>,
    /// Whether to press Enter afterwards.
    #[serde(default)]
    pub enter: bool,
}
