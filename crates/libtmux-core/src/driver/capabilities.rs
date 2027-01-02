//! What a supported tmux daemon can do, release by release.
//!
//! One table names each optional capability, the first release that has it,
//! what libtmux does below it, and the public API that needs it. Operations
//! checked from a command's arguments read their floors and intervals from
//! this table, and the rest name the [`crate::since`] constant the entry
//! reuses, so the table and the refusals cannot disagree. A capability every
//! supported release has names [`TmuxVersion::MIN_SUPPORTED`], the release the
//! version check refuses below. The docs site reads the same table through
//! `capabilities.json` at the workspace root, which a test keeps equal to it.
//!
//! A quirk is not a capability. A release-specific defect libtmux works
//! around is listed apart, as a workaround with the exact releases it covers.

use crate::since;
use crate::{ReleaseSuffix, ReleaseVersion, TmuxVersion};

pub use crate::WorkaroundDefinition as Workaround;
use crate::{CapabilityDefinition as Capability, CapabilityHandling as Handling};

#[cfg(test)]
type Command = (&'static str, &'static [&'static str]);

/// Exactly tmux 3.7 gets `break-pane` and the characters in names wrong; 3.7a
/// fixes both.
const BREAK_BROKEN: ReleaseVersion = ReleaseVersion::new(3, 7, ReleaseSuffix::FINAL);
const BREAK_FIXED: ReleaseVersion = ReleaseVersion::new(3, 7, ReleaseSuffix::PATCH_A);

const UNSUPPORTED: &str = "libtmux_core.driver.Error.UnsupportedCapability";

/// What a daemon older than the floor is refused with, before any command
/// reaches it. A capability that starts at the floor has no later release to
/// refuse on, so this is the only refusal it has.
const BELOW_FLOOR: &str = "libtmux_core.driver.Error.UnsupportedTmuxVersion";

/// Dispatch of an arbitrary command: the checks run on every command a
/// caller builds, not on one named method.
const COMMAND_PATHS: &[&str] = &[
    "libtmux_core.Command",
    "libtmux.blocking.Server.run_plan",
    "libtmux.tokio.Server.run_plan",
];

pub(crate) const CONTROL_MODE: Capability = Capability {
    id: "control-mode",
    name: "Control mode",
    summary: "Attach a library-managed control client and stream events.",
    since: since::CONTROL_ACQUISITION,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &[
        "libtmux.blocking.control.ControlMode.attach",
        "libtmux.tokio.control.ControlMode.attach",
        "libtmux.blocking.control.ControlMode.attach_with_limits",
        "libtmux.tokio.control.ControlMode.attach_with_limits",
        "libtmux.blocking.Server.over_control_mode",
        "libtmux.tokio.Server.over_control_mode",
        "libtmux.blocking.control.ControlSender.run_plan",
        "libtmux.tokio.control.ControlSender.run_plan",
    ],
    commands: &[("attach-session", &[])],
};

pub(crate) const CONTROL_PANE_OFF: Capability = Capability {
    id: "control-pane-off",
    name: "Silence a pane in a control client",
    summary: "mute_pane uses refresh-client -A off; earlier releases pause the pane instead.",
    since: since::CONTROL_PANE_OFF,
    handling: Handling::Fallback,
    error: UNSUPPORTED,
    apis: &[
        "libtmux.blocking.control.ControlSender.mute_pane",
        "libtmux.tokio.control.ControlSender.mute_pane",
    ],
    commands: &[("refresh-client", &["-A"])],
};

pub(crate) const BUFFER_DELETE_NAMED: Capability = Capability {
    id: "buffer-delete-named",
    name: "Named buffer deletion",
    summary: "Delete one paste buffer by name. Before 3.4, a missing name deletes the most recent buffer.",
    since: since::NAMED_BUFFER_IDENTITY,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &[
        "libtmux.blocking.Server.delete_buffer",
        "libtmux.tokio.Server.delete_buffer",
    ],
    commands: &[("delete-buffer", &["-b"])],
};

pub(crate) const BUFFER_RENAME: Capability = Capability {
    id: "buffer-rename",
    name: "Buffer rename",
    summary: "Rename a paste buffer. Before 3.4, a missing name renames the most recent buffer.",
    since: since::NAMED_BUFFER_IDENTITY,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &[
        "libtmux.blocking.Server.set_buffer",
        "libtmux.tokio.Server.set_buffer",
    ],
    commands: &[("set-buffer", &["-b", "-n"])],
};

pub(crate) const LAYOUT_WITHOUT_CHECKSUM: Capability = Capability {
    id: "layout-without-checksum",
    name: "Layouts without a checksum",
    summary: "Apply a layout string or a named layout that tmux validates before use. An invalid string without a checksum ends the server on tmux 3.3 and 3.3a.",
    since: ReleaseVersion::new(3, 4, ReleaseSuffix::FINAL),
    handling: Handling::Refuse,
    error: "libtmux_core.driver.Error.InvalidLayout",
    apis: &[
        "libtmux.blocking.Window.select_layout",
        "libtmux.tokio.Window.select_layout",
    ],
    commands: &[("select-layout", &[])],
};

pub(crate) const LAYOUT_MIRRORED_MAIN: Capability = Capability {
    id: "layout-mirrored-main",
    name: "Mirrored main layouts",
    summary: "Apply main-horizontal-mirrored and main-vertical-mirrored.",
    since: since::MIRRORED_LAYOUTS,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &[
        "libtmux.blocking.Window.select_layout",
        "libtmux.tokio.Window.select_layout",
        "libtmux_core.Layout.MainHorizontalMirrored",
        "libtmux_core.Layout.MainVerticalMirrored",
    ],
    commands: &[("select-layout", &[])],
};

pub(crate) const LAYOUT_JSON: Capability = Capability {
    id: "layout-json",
    name: "JSON layout strings",
    summary: "Apply a layout saved in the JSON form tmux reports.",
    since: since::JSON_LAYOUTS,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &[
        "libtmux.blocking.Window.select_layout",
        "libtmux.tokio.Window.select_layout",
        "libtmux_core.LayoutSpec.Saved",
    ],
    commands: &[("select-layout", &[])],
};

pub(crate) const CAPTURE_TRIM_BLANK_CELLS: Capability = Capability {
    id: "capture-trim-blank-cells",
    name: "Capture without trailing blank cells",
    summary: "Stop a capture at the last used cell instead of the pane width.",
    since: since::CAPTURE_TRIM_BLANK_CELLS,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &[
        "libtmux_core.CaptureOptions.trim_blank_cells",
        "libtmux.blocking.Pane.capture_with",
        "libtmux.tokio.Pane.capture_with",
    ],
    commands: &[("capture-pane", &["-T"])],
};

pub(crate) const CAPTURE_LINE_FLAGS: Capability = Capability {
    id: "capture-line-flags",
    name: "Capture with line flags",
    summary: "Read each captured row with its wrapped and cursor flags.",
    since: since::CAPTURE_LINE_FLAGS,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &[
        "libtmux.blocking.Pane.capture_lines",
        "libtmux.tokio.Pane.capture_lines",
    ],
    commands: &[("capture-pane", &["-F"])],
};

pub(crate) const LIST_KEYS_FORMAT: Capability = Capability {
    id: "list-keys-format",
    name: "Typed key bindings",
    summary: "Read key bindings through list-keys -F.",
    since: since::LIST_KEYS_FORMAT,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &[
        "libtmux.blocking.Server.typed_key_bindings",
        "libtmux.tokio.Server.typed_key_bindings",
    ],
    commands: &[("list-keys", &["-F"])],
};

pub(crate) const PANE_BORDER_STYLE_PER_PANE: Capability = Capability {
    id: "pane-border-style-per-pane",
    name: "Per-pane border styles",
    summary: "Set pane-border-style and pane-active-border-style on one pane.",
    since: since::PANE_BORDER_STYLE_PER_PANE,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &["libtmux_core.options.OptionSchema.required_version"],
    commands: &[("set-option", &["-p"])],
};

pub(crate) const CLIPBOARD_QUERY: Capability = Capability {
    id: "clipboard-query",
    name: "Clipboard query",
    summary: "Ask an attached client's terminal for its clipboard with refresh-client -l. Before 3.6a, the server exits when the client leaves or does not answer.",
    since: since::CLIPBOARD_QUERY,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: COMMAND_PATHS,
    commands: &[("refresh-client", &["-l"])],
};

pub(crate) const PROGRAM_ARGV: Capability = Capability {
    id: "program-argv",
    name: "Programs with literal arguments",
    summary: "Start a pane's program from an executable and its arguments, with no shell reading them.",
    since: TmuxVersion::MIN_SUPPORTED,
    handling: Handling::Refuse,
    error: BELOW_FLOOR,
    apis: &[
        "libtmux_core.PaneProgram",
        "libtmux_core.NewSession.program",
        "libtmux_core.NewWindow.program",
        "libtmux_core.SplitPane.program",
        "libtmux.blocking.Pane.respawn_program",
        "libtmux.tokio.Pane.respawn_program",
        "libtmux.blocking.Window.respawn_program",
        "libtmux.tokio.Window.respawn_program",
    ],
    commands: &[
        ("new-session", &[]),
        ("new-window", &[]),
        ("split-window", &[]),
        ("respawn-pane", &[]),
        ("respawn-window", &[]),
    ],
};

/// The native clients refuse the program run from this entry.
pub const PROGRAM_OWNED: Capability = Capability {
    id: "program-owned",
    name: "Owned programs",
    summary: "Run a program in a window the call creates, wait for its exit status or signal, read a bounded amount of its output, ask it to stop, and remove its pane afterwards. Before 3.6, a tmux built with libutempter can leave a program that has ended without an exit status.",
    since: since::PROGRAM_OWNED,
    handling: Handling::Refuse,
    error: UNSUPPORTED,
    apis: &[
        "libtmux.blocking.Session.run_program",
        "libtmux.tokio.Session.run_program",
        "libtmux.blocking.Session.with_program",
        "libtmux.tokio.Session.with_program",
        "libtmux.blocking.Session.try_with_program",
        "libtmux.tokio.Session.try_with_program",
        "libtmux.blocking.Program.wait",
        "libtmux.tokio.Program.wait",
        "libtmux.blocking.Program.output",
        "libtmux.tokio.Program.output",
        "libtmux.blocking.Program.terminate",
        "libtmux.tokio.Program.terminate",
    ],
    commands: &[
        ("new-window", &["-d"]),
        ("set-option", &["-p", "-q", "-F", "-t"]),
        ("pipe-pane", &["-t"]),
        ("respawn-pane", &["-k", "-t"]),
        ("list-panes", &["-a", "-t", "-F"]),
        ("run-shell", &["-C", "-t"]),
        ("if-shell", &["-F", "-t"]),
        ("capture-pane", &["-p", "-e", "-S", "-E", "-t"]),
        ("kill-pane", &["-t"]),
    ],
};

pub(crate) const CAPABILITIES: &[&Capability] = &[
    &CONTROL_MODE,
    &CONTROL_PANE_OFF,
    &BUFFER_DELETE_NAMED,
    &BUFFER_RENAME,
    &LAYOUT_WITHOUT_CHECKSUM,
    &LAYOUT_MIRRORED_MAIN,
    &LAYOUT_JSON,
    &CAPTURE_TRIM_BLANK_CELLS,
    &CAPTURE_LINE_FLAGS,
    &LIST_KEYS_FORMAT,
    &PANE_BORDER_STYLE_PER_PANE,
    &CLIPBOARD_QUERY,
    &PROGRAM_ARGV,
    &PROGRAM_OWNED,
];

pub(crate) const BREAK_PANE_MISNAMES_WINDOWS: Workaround = Workaround {
    id: "break-pane-misnames-windows",
    name: "break-pane window naming",
    summary: "On tmux 3.7, break-pane can misname the new window or end the server without -n. libtmux refuses break-pane on that release.",
    broken_in: BREAK_BROKEN,
    fixed_in: BREAK_FIXED,
    apis: &[
        "libtmux.blocking.Pane.break_out",
        "libtmux.tokio.Pane.break_out",
    ],
    commands: &[("break-pane", &[])],
};

pub(crate) const SPLIT_WINDOW_PERCENT_SIZE: Workaround = Workaround {
    id: "split-window-percent-size",
    name: "split-window -p",
    summary: "On tmux 3.4, split-window -p reports an error without splitting the pane. Use -l N%.",
    broken_in: ReleaseVersion::new(3, 4, ReleaseSuffix::FINAL),
    fixed_in: ReleaseVersion::new(3, 5, ReleaseSuffix::FINAL),
    apis: COMMAND_PATHS,
    commands: &[("split-window", &["-p"])],
};

pub(crate) const NAME_SEPARATORS_REJECTED: Workaround = Workaround {
    id: "name-separators-rejected",
    name: "Colon and dot in names",
    summary: "Names containing ':' or '.' cause tmux 3.7 to refuse session or window creation.",
    broken_in: BREAK_BROKEN,
    fixed_in: BREAK_FIXED,
    apis: &[
        "libtmux.blocking.Server.new_session",
        "libtmux.tokio.Server.new_session",
        "libtmux.blocking.Session.new_window",
        "libtmux.tokio.Session.new_window",
        "libtmux.blocking.Session.rename",
        "libtmux.tokio.Session.rename",
        "libtmux.blocking.Window.rename",
        "libtmux.tokio.Window.rename",
    ],
    commands: &[
        ("new-session", &["-s"]),
        ("new-window", &["-n"]),
        ("rename-session", &[]),
        ("rename-window", &[]),
    ],
};

pub const RUN_SHELL_OUTPUT_IN_COPY_MODE: Workaround = Workaround {
    id: "run-shell-output-in-copy-mode",
    name: "run-shell output capture",
    summary: "tmux 3.3 through 3.4 send run-shell output to a pane's copy-mode buffer and exit zero; libtmux refuses it.",
    broken_in: ReleaseVersion::new(3, 3, ReleaseSuffix::FINAL),
    fixed_in: ReleaseVersion::new(3, 5, ReleaseSuffix::FINAL),
    apis: &[
        "libtmux.blocking.Server.run_shell",
        "libtmux.tokio.Server.run_shell",
    ],
    commands: &[("run-shell", &[])],
};

pub(crate) const WORKAROUNDS: &[&Workaround] = &[
    &RUN_SHELL_OUTPUT_IN_COPY_MODE,
    &BREAK_PANE_MISNAMES_WINDOWS,
    &SPLIT_WINDOW_PERCENT_SIZE,
    &NAME_SEPARATORS_REJECTED,
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::{CAPABILITIES, Command, PROGRAM_ARGV, PROGRAM_OWNED, WORKAROUNDS};
    use crate::ReleaseVersion;
    use crate::TmuxVersion;

    /// Releases tmux has shipped from the floor up. A workaround's exact
    /// releases are read off the interval its refusal uses.
    const SHIPPED: &[&str] = &[
        "3.3a", "3.4", "3.5", "3.5a", "3.6", "3.6a", "3.6b", "3.7", "3.7a", "3.7b", "3.7c", "3.7d",
    ];

    fn releases_between(broken_in: ReleaseVersion, fixed_in: ReleaseVersion) -> Vec<String> {
        SHIPPED
            .iter()
            .filter(|raw| {
                TmuxVersion::parse_output(format!("tmux {raw}\n").as_bytes())
                    .ok()
                    .and_then(|version| version.behavior_release())
                    .is_some_and(|release| release >= broken_in && release < fixed_in)
            })
            .map(|raw| (*raw).to_owned())
            .collect()
    }

    fn commands(list: &[Command]) -> Vec<Value> {
        list.iter()
            .map(|(command, flags)| {
                if flags.is_empty() {
                    json!({ "command": command })
                } else {
                    json!({ "command": command, "flags": flags })
                }
            })
            .collect()
    }

    /// The manifest the docs site reads, rendered from the tables alone.
    fn manifest() -> String {
        let capabilities: Vec<Value> = CAPABILITIES
            .iter()
            .map(|entry| {
                json!({
                    "id": entry.id,
                    "name": entry.name,
                    "summary": entry.summary,
                    "since": entry.since.to_string(),
                    "handling": entry.handling.as_str(),
                    "error": entry.error,
                    "apis": entry.apis,
                    "commands": commands(entry.commands),
                })
            })
            .collect();
        let workarounds: Vec<Value> = WORKAROUNDS
            .iter()
            .map(|entry| {
                json!({
                    "id": entry.id,
                    "name": entry.name,
                    "summary": entry.summary,
                    "releases": releases_between(entry.broken_in, entry.fixed_in),
                    "handling": "refuse",
                    "apis": entry.apis,
                    "commands": commands(entry.commands),
                })
            })
            .collect();
        let document = json!({
            "schema": "libtmux-capabilities/1",
            "port": "rs",
            "floor": { "minimum": TmuxVersion::MIN_SUPPORTED.to_string() },
            "capabilities": capabilities,
            "workarounds": workarounds,
        });
        format!("{document:#}\n")
    }

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// `LIBTMUX_EMIT_CAPABILITIES=1 cargo test -p libtmux-core --lib capabilities`
    /// rewrites the committed manifest from the tables.
    #[test]
    fn the_committed_manifest_is_the_registry() {
        let path = workspace_root().join("capabilities.json");
        let expected = manifest();
        if std::env::var_os("LIBTMUX_EMIT_CAPABILITIES").is_some() {
            std::fs::write(&path, &expected).expect("write capabilities.json");
            return;
        }
        let Ok(committed) = std::fs::read_to_string(&path) else {
            // A crate unpacked from its published archive has no workspace
            // root to hold the manifest; a checkout always does.
            assert!(
                !workspace_root().join("Cargo.lock").exists(),
                "capabilities.json is missing; run with LIBTMUX_EMIT_CAPABILITIES=1"
            );
            return;
        };
        assert_eq!(
            committed, expected,
            "capabilities.json drifted from the registry; run with LIBTMUX_EMIT_CAPABILITIES=1"
        );
    }

    /// `program-argv` holds from the floor, so it lists no API that
    /// `program-owned` refuses on an older release.
    #[test]
    fn floor_program_apis_are_not_owned_program_apis() {
        assert!(PROGRAM_ARGV.since < PROGRAM_OWNED.since);
        for api in PROGRAM_ARGV.apis {
            assert!(!PROGRAM_OWNED.apis.contains(api), "{api}");
        }
    }

    #[test]
    fn ids_are_unique_and_workaround_releases_exist() {
        let mut seen = BTreeSet::new();
        for id in CAPABILITIES
            .iter()
            .map(|entry| entry.id)
            .chain(WORKAROUNDS.iter().map(|entry| entry.id))
        {
            assert!(seen.insert(id), "{id} appears twice");
        }
        for entry in WORKAROUNDS {
            assert!(
                !releases_between(entry.broken_in, entry.fixed_in).is_empty(),
                "{} covers no release",
                entry.id
            );
        }
    }
}
