use std::ffi::OsStr;

use crate::control::arguments::{flags, native, positionals};

use super::Error;
use crate::{ReleaseVersion, TmuxVersion};

use super::capabilities::{
    BREAK_PANE_MISNAMES_WINDOWS, BUFFER_DELETE_NAMED, BUFFER_RENAME, CAPTURE_LINE_FLAGS,
    CAPTURE_TRIM_BLANK_CELLS, CLIPBOARD_QUERY, CONTROL_PANE_OFF, LAYOUT_WITHOUT_CHECKSUM,
    NAME_SEPARATORS_REJECTED, SPLIT_WINDOW_PERCENT_SIZE,
};

/// A command refused locally for the version of the target daemon.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub enum RequirementError {
    Version(crate::VersionError),
    Defective {
        capability: &'static str,
        found: TmuxVersion,
        broken_in: ReleaseVersion,
        fixed_in: ReleaseVersion,
    },
    Layout(&'static str),
}

impl From<crate::VersionError> for RequirementError {
    fn from(error: crate::VersionError) -> Self {
        Self::Version(error)
    }
}

impl std::fmt::Display for RequirementError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Version(error) => std::fmt::Display::fmt(error, formatter),
            Self::Defective {
                capability,
                found,
                fixed_in,
                ..
            } => write!(
                formatter,
                "{capability} is defective on {found} (fixed in {fixed_in})"
            ),
            Self::Layout(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for RequirementError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Version(error) => error.source(),
            Self::Defective { .. } | Self::Layout(_) => None,
        }
    }
}

impl From<RequirementError> for Error {
    fn from(refusal: RequirementError) -> Self {
        match refusal {
            RequirementError::Version(error) => error.into(),
            RequirementError::Defective {
                capability,
                found,
                broken_in,
                fixed_in,
            } => Self::CapabilityDefective {
                capability,
                found,
                broken_in,
                fixed_in,
            },
            RequirementError::Layout(reason) => Self::from_invalid_layout(reason),
        }
    }
}

/// Check both builder metadata and requirements inferred from literal argv.
#[doc(hidden)]
pub fn require_command(
    command: &crate::Command,
    version: &TmuxVersion,
) -> Result<(), RequirementError> {
    if let Some((capability, floor)) = command.version_requirement() {
        version.require(capability, floor)?;
    }
    for &(name, broken, fixed) in command.refused_intervals() {
        refuse_interval(version, name, broken, fixed)?;
    }
    require(&command.logical_words().collect::<Vec<_>>(), version)
}

#[doc(hidden)]
pub fn require(
    command: &[impl AsRef<OsStr>],
    version: &TmuxVersion,
) -> Result<(), RequirementError> {
    let Some((name, arguments)) = command.split_first() else {
        return Ok(());
    };
    let name = name.as_ref().as_encoded_bytes();
    if native(name, b"delete-buffer", b"deleteb", 3) {
        if flags(arguments, b"b").iter().any(|(flag, _)| *flag == b'b') {
            version.require("exact named-buffer deletion", BUFFER_DELETE_NAMED.since)?;
        }
    } else if native(name, b"set-buffer", b"setb", 5) {
        let flags = flags(arguments, b"bnt");
        if flags.iter().any(|(flag, _)| *flag == b'b')
            && flags.iter().any(|(flag, _)| *flag == b'n')
        {
            version.require("exact named-buffer rename", BUFFER_RENAME.since)?;
        }
    } else if native(name, b"break-pane", b"breakp", 2) {
        refuse_interval(
            version,
            "break-pane",
            BREAK_PANE_MISNAMES_WINDOWS.broken_in,
            BREAK_PANE_MISNAMES_WINDOWS.fixed_in,
        )?;
    } else if native(name, b"split-window", b"splitw", 2) {
        if flags(arguments, b"ceFlpt")
            .iter()
            .any(|(flag, _)| *flag == b'p')
        {
            refuse_interval(
                version,
                "split-window -p",
                SPLIT_WINDOW_PERCENT_SIZE.broken_in,
                SPLIT_WINDOW_PERCENT_SIZE.fixed_in,
            )?;
        }
    } else if native(name, b"new-session", b"new", 3) {
        let found = flags(arguments, b"cefFnstxy");
        refuse_name_characters(version, &found, b"sn")?;
    } else if native(name, b"new-window", b"neww", 5) {
        let found = flags(arguments, b"cenFt");
        refuse_name_characters(version, &found, b"n")?;
    } else if native(name, b"rename-session", b"rename", 7)
        || native(name, b"rename-window", b"renamew", 8)
    {
        let positional = positionals(arguments, b"t");
        if let Some(new_name) = positional.first() {
            refuse_name_bytes(version, new_name.as_ref().as_encoded_bytes())?;
        }
    } else if native(name, b"select-layout", b"selectl", 8) {
        if version
            .behavior_release()
            .is_some_and(|release| release < LAYOUT_WITHOUT_CHECKSUM.since)
        {
            let flags = flags(arguments, b"t");
            let positional = positionals(arguments, b"t");
            if !flags.iter().any(|(flag, _)| b"Enp".contains(flag)) {
                if let Some(layout) = positional.first() {
                    let bytes = layout.as_ref().as_encoded_bytes();
                    let serialized = bytes.len() > 5
                        && bytes[4] == b','
                        && bytes[..4].iter().all(u8::is_ascii_hexdigit);
                    let preset = !flags.iter().any(|(flag, _)| *flag == b'o')
                        && crate::layout::accepts(bytes, 1, false);
                    if !serialized && !preset {
                        return Err(RequirementError::Layout(
                            "tmux 3.3a needs a unique preset or four-hex serialized layout header",
                        ));
                    }
                }
            }
        }
    } else if native(name, b"refresh-client", b"refresh", 3) {
        let found = flags(arguments, b"ABCFft");
        if found.iter().any(|(flag, value)| {
            *flag == b'A' && value.is_some_and(|value| value.ends_with(b":off"))
        }) {
            version.require("refresh-client pane off", CONTROL_PANE_OFF.since)?;
        }
        if found.iter().any(|(flag, _)| *flag == b'l') {
            version.require("refresh-client -l", CLIPBOARD_QUERY.since)?;
        }
    } else if native(name, b"capture-pane", b"capturep", 2) {
        for (flag, _) in flags(arguments, b"bESt") {
            match flag {
                b'T' => {
                    version.require("capture-pane -T", CAPTURE_TRIM_BLANK_CELLS.since)?;
                }
                b'F' => {
                    version.require("capture-pane line flags", CAPTURE_LINE_FLAGS.since)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Exactly tmux 3.7 rejects a session or window name holding `:` or `.` and
/// creates nothing; 3.7a and every other release accept or refuse it
/// cleanly. Refused before dispatch so the command never reaches tmux.
fn refuse_name_characters(
    version: &TmuxVersion,
    found: &[(u8, Option<&[u8]>)],
    naming: &[u8],
) -> Result<(), RequirementError> {
    for (flag, value) in found {
        if naming.contains(flag) {
            if let Some(value) = value {
                refuse_name_bytes(version, value)?;
            }
        }
    }
    Ok(())
}

fn refuse_name_bytes(version: &TmuxVersion, name: &[u8]) -> Result<(), RequirementError> {
    if name.iter().any(|byte| matches!(byte, b':' | b'.')) {
        refuse_interval(
            version,
            "session or window name containing ':' or '.'",
            NAME_SEPARATORS_REJECTED.broken_in,
            NAME_SEPARATORS_REJECTED.fixed_in,
        )?;
    }
    Ok(())
}

pub(crate) fn in_interval(
    version: &TmuxVersion,
    broken_in: ReleaseVersion,
    fixed_in: ReleaseVersion,
) -> bool {
    version
        .behavior_release()
        .is_some_and(|release| release >= broken_in && release < fixed_in)
}

#[doc(hidden)]
pub fn refuse_interval(
    version: &TmuxVersion,
    capability: &'static str,
    broken_in: ReleaseVersion,
    fixed_in: ReleaseVersion,
) -> Result<(), RequirementError> {
    if in_interval(version, broken_in, fixed_in) {
        return Err(RequirementError::Defective {
            capability,
            found: version.clone(),
            broken_in,
            fixed_in,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::require;
    use crate::TmuxVersion;

    fn version(raw: &str) -> TmuxVersion {
        TmuxVersion::parse_output(format!("tmux {raw}\n").as_bytes()).expect("version")
    }

    /// The guard checks the command it is given and nothing nested in it, as
    /// the documentation says. This pins that limit: a refused command
    /// reaches the daemon when it sits inside `if-shell` or `run-shell -C`.
    /// The nested forms are ones tmux accepts, and the direct spelling is
    /// the control that stays refused.
    #[test]
    fn commands_nested_in_another_command_are_not_inspected() {
        assert!(require(&["break-pane"], &version("3.7")).is_err());
        assert!(require(&["break-pane", "-d"], &version("3.7")).is_err());
        assert!(require(&["break-pane", "-d", "-n", "x"], &version("3.7")).is_err());
        for nested in [
            &["if-shell", "true", "break-pane"][..],
            &["run-shell", "-C", "break-pane"],
            &["if-shell", "-F", "1", "break-pane -d"],
        ] {
            assert!(require(nested, &version("3.7")).is_ok(), "{nested:?}");
        }
    }

    /// `-l` may lead the flags, follow a valued flag or share a cluster;
    /// every spelling tmux resolves to refresh-client is checked.
    #[test]
    fn clipboard_query_is_refused_below_3_6a() {
        let commands: [&[&str]; 5] = [
            &["refresh-client", "-l"],
            &["refresh", "-l"],
            &["refresh-c", "-t", "/dev/pts/1", "-l"],
            &["refresh-client", "-Sl"],
            &["refresh-client", "-l%1"],
        ];
        for command in commands {
            for raw in ["3.3a", "3.4", "3.5", "3.5a", "3.6"] {
                assert!(
                    require(command, &version(raw)).is_err(),
                    "{command:?} on {raw}"
                );
            }
            for raw in ["3.6a", "3.6b", "3.7c", "3.8", "next-3.9"] {
                assert!(
                    require(command, &version(raw)).is_ok(),
                    "{command:?} on {raw}"
                );
            }
        }
        for command in [
            &["refresh-client", "-S"][..],
            &["refresh-client", "-t", "-l"],
        ] {
            assert!(require(command, &version("3.3a")).is_ok(), "{command:?}");
        }
    }

    #[test]
    fn colon_and_dot_names_are_refused_on_exactly_3_7() {
        let commands: [&[&str]; 8] = [
            &["new-session", "-d", "-s", "a:b"],
            &["new", "-s", "ok", "-n", "w.x"],
            &["new-window", "-n", "a.b"],
            &["neww", "-t", "$1", "-n", "a:b"],
            &["rename-session", "-t", "$1", "x.y"],
            &["rename", "x.y"],
            &["rename-window", "-t", "@1", "x:y"],
            &["renamew", "x:y"],
        ];
        for command in commands {
            assert!(
                require(command, &version("3.7")).is_err(),
                "{command:?} on 3.7"
            );
            for raw in ["3.7a", "3.8", "3.6b", "3.3a", "next-3.7", "3.7-rc2"] {
                assert!(
                    require(command, &version(raw)).is_ok(),
                    "{command:?} on {raw}"
                );
            }
        }
        for command in [
            &["new-session", "-d", "-s", "plain"][..],
            &["rename-window", "plain"],
            &["new-window", "-t", "a:1", "-n", "plain"],
        ] {
            assert!(require(command, &version("3.7")).is_ok(), "{command:?}");
        }
    }
}
