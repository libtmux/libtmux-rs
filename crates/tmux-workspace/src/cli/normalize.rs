use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::{CliError, Result, discovery, document};

pub(super) struct Workspace {
    pub(super) source: PathBuf,
    pub(super) name: String,
    pub(super) directory: PathBuf,
    pub(super) environment: Vec<(String, String)>,
    pub(super) options: Vec<(String, String)>,
    pub(super) global_options: Vec<(String, String)>,
    pub(super) before_script: Option<String>,
    pub(super) script_directory: PathBuf,
    pub(super) bridge: bool,
    pub(super) readiness: Option<bool>,
    pub(super) warnings: Vec<String>,
    pub(super) windows: Vec<Window>,
}

pub(super) struct Window {
    pub(super) name: Option<String>,
    pub(super) index: Option<i32>,
    pub(super) layout: Option<String>,
    pub(super) focus: bool,
    pub(super) options: Vec<(String, String)>,
    pub(super) options_after: Vec<(String, String)>,
    pub(super) panes: Vec<Pane>,
}

pub(super) struct Pane {
    pub(super) directory: PathBuf,
    pub(super) environment: Vec<(String, String)>,
    pub(super) shell: Option<String>,
    pub(super) focus: bool,
    pub(super) commands: Vec<TypedCommand>,
}

pub(super) struct TypedCommand {
    pub(super) text: String,
    pub(super) enter: bool,
    pub(super) before: Duration,
    pub(super) after: Duration,
}

fn boolean(value: &Value, default: bool, name: &str) -> Result<bool> {
    match value {
        Value::Null => Ok(default),
        Value::Bool(value) => Ok(*value),
        Value::String(value) => match value.as_str() {
            "true" | "yes" | "on" | "1" => Ok(true),
            "false" | "no" | "off" | "0" => Ok(false),
            _ => Err(CliError::invalid(format!("{name} must be a boolean"))),
        },
        _ => Err(CliError::invalid(format!("{name} must be a boolean"))),
    }
}

type Expand = fn(&str) -> String;

fn expansion(value: &Value, bridge: bool) -> Result<Expand> {
    match (&value["expand_environment"], bridge) {
        (Value::Null | Value::Bool(true), _) => Ok(discovery::expand),
        (Value::Bool(false), false) => Ok(str::to_owned),
        (Value::Bool(false), true) => Err(CliError::invalid(
            "expand_environment: false requires the native builder",
        )),
        _ => Err(CliError::invalid("expand_environment must be a boolean")),
    }
}

fn text(value: &Value, name: &str, expand: Expand) -> Result<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_str()
        .map(|v| Some(expand(v)))
        .ok_or_else(|| CliError::invalid(format!("{name} must be a string")))
}

/// A string run by a shell, kept as written for that shell to expand.
fn literal(value: &Value, name: &str) -> Result<Option<String>> {
    text(value, name, str::to_owned)
}

fn directory(value: &Value, parent: &Path, expand: Expand) -> Result<PathBuf> {
    let path =
        text(value, "start_directory", expand)?.map_or_else(|| parent.to_owned(), PathBuf::from);
    Ok(if path.is_absolute() {
        path
    } else {
        parent.join(path)
    })
}

/// The separator in a session name that an ordinary `-t name` target reads
/// as the start of a window or pane rather than part of the name. tmux
/// 3.7a and later can still reach such a session with an explicit `name:`
/// terminator, but no plain target -- the kind a person or another tool
/// types -- can, so this refuses the name outright. One rule, so what
/// `freeze` writes is what `load` accepts.
pub(super) fn unaddressable(name: &str) -> Option<char> {
    name.chars().find(|c| matches!(c, ':' | '.'))
}

fn pairs(value: &Value, options: bool, expand: Expand) -> Result<Vec<(String, String)>> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    document::object(value)?
        .iter()
        .map(|(key, value)| {
            if value.is_array() || value.is_object() || value.is_null() {
                return Err(CliError::invalid(format!("{key} must have a scalar value")));
            }
            let value = if options && value.is_boolean() {
                if value == true {
                    "on".into()
                } else {
                    "off".into()
                }
            } else {
                expand(&document::scalar(value))
            };
            Ok((key.to_owned(), value))
        })
        .collect()
}

/// tmux keeps some of the options a workspace lists under `options:` in the
/// window table, so writing one through the session would land it at a scope
/// the document did not name. They are taken out of the session's list and
/// applied to each of the workspace's own windows, where what the document
/// asked for takes effect.
fn window_scoped(options: &mut Vec<(String, String)>) -> Vec<(String, String)> {
    use libtmux_core::options::{OptionScope, option_schema};

    let mut moved = Vec::new();
    options.retain(|(name, value)| {
        let window_only = option_schema(name).is_some_and(|schema| {
            !schema.accepts(OptionScope::Session) && schema.accepts(OptionScope::Window)
        });
        if window_only {
            moved.push((name.clone(), value.clone()));
        }
        !window_only
    });
    moved
}

fn keys(value: &Value, names: &[&str], scope: &str) -> Result<()> {
    for key in document::object(value)?.keys() {
        // A key starting with `x-`, at any level, is inert: accepted here,
        // ignored below since nothing reads it, and `convert` still copies
        // the document field unchanged.
        if key.starts_with("x-") || names.contains(&key.as_str()) {
            continue;
        }
        return Err(CliError::unsupported_key(format!(
            "unsupported execution key {scope}.{key}; conversion preserves this key, or prefix it x- to keep it inert"
        )));
    }
    Ok(())
}

fn entries(value: &Value) -> Vec<Value> {
    match value {
        Value::Null => Vec::new(),
        Value::Array(values)
            if values.len() == 1
                && (values[0].is_null()
                    || matches!(values[0].as_str(), Some("blank" | "pane"))) =>
        {
            Vec::new()
        }
        Value::Array(values) => values.clone(),
        Value::String(value) if matches!(value.as_str(), "blank" | "pane") => Vec::new(),
        Value::Object(value) if value.contains_key("shell_command") => {
            entries(&value["shell_command"])
        }
        value => vec![value.clone()],
    }
}

fn delay(value: &Value, default: Duration, name: &str) -> Result<Duration> {
    if value.is_null() {
        return Ok(default);
    }
    let seconds = value
        .as_f64()
        .or_else(|| value.as_str().and_then(|v| v.parse().ok()))
        .ok_or_else(|| CliError::invalid(format!("{name} must be a nonnegative number")))?;
    Duration::try_from_secs_f64(seconds)
        .map_err(|_| CliError::invalid(format!("{name} must be a finite nonnegative number")))
}

fn commands(values: Vec<Value>, pane: &Value, suppress: bool) -> Result<Vec<TypedCommand>> {
    let mut enter = boolean(&pane["enter"], true, "enter")?;
    let mut before = delay(&pane["sleep_before"], Duration::ZERO, "sleep_before")?;
    let mut after = delay(&pane["sleep_after"], Duration::ZERO, "sleep_after")?;
    let mut result = Vec::new();
    for value in values {
        let value = if value.is_object() {
            keys(
                &value,
                &["cmd", "enter", "sleep_before", "sleep_after"],
                "command",
            )?;
            enter = boolean(&value["enter"], enter, "enter")?;
            if let Some(value) = value.get("sleep_before") {
                before = delay(value, Duration::ZERO, "sleep_before")?;
            }
            if let Some(value) = value.get("sleep_after") {
                after = delay(value, Duration::ZERO, "sleep_after")?;
            }
            value["cmd"].clone()
        } else {
            value
        };
        let Some(mut text) = literal(&value, "command")? else {
            continue;
        };
        if suppress {
            text.insert(0, ' ');
        }
        result.push(TypedCommand {
            text,
            enter,
            before,
            after,
        });
    }
    Ok(result)
}

pub(super) fn workspace(value: &Value, path: &Path) -> Result<Workspace> {
    keys(
        value,
        &[
            "session_name",
            "expand_environment",
            "start_directory",
            "environment",
            "options",
            "global_options",
            "shell_command_before",
            "suppress_history",
            "windows",
            "before_script",
            "plugins",
            "workspace_builder",
            "workspace_builder_options",
            "workspace_builder_paths",
            "config",
            "socket_name",
        ],
        "workspace",
    )?;
    let bridge = extension_bridge(value)?;
    let expand = expansion(value, bridge)?;
    let name = text(&value["session_name"], "session_name", expand)?
        .filter(|v| !v.is_empty())
        .ok_or_else(|| CliError::invalid("session_name is required"))?;
    if let Some(separator) = unaddressable(&name) {
        return Err(CliError::invalid(format!(
            "session_name must not contain {separator:?}; tmux reads it as a target separator and the session could not be addressed afterward"
        )));
    }
    if !bridge {
        for key in ["config", "socket_name"] {
            if value.get(key).is_some() {
                return Err(CliError::unsupported_key(format!(
                    "unsupported execution key workspace.{key}; select the endpoint with CLI flags"
                )));
            }
        }
    }
    let warnings = if bridge || value["workspace_builder_options"].is_null() {
        Vec::new()
    } else {
        unknown_builder_options(&value["workspace_builder_options"])?
    };
    let readiness = readiness(&value["workspace_builder_options"])?;
    // With no start_directory, panes start in the invocation directory,
    // matching tmuxp; an explicit one resolves against the document's
    // directory. YAML reads a bare `~` as null, which says nothing about a
    // path, so it is the same as leaving the key out.
    let directory = if value
        .get("start_directory")
        .is_some_and(|value| !value.is_null())
    {
        directory(
            &value["start_directory"],
            path.parent().unwrap_or_else(|| Path::new(".")),
            expand,
        )?
    } else {
        std::env::current_dir()?
    };
    let suppress = boolean(&value["suppress_history"], true, "suppress_history")?;
    let source_windows = value["windows"]
        .as_array()
        .ok_or_else(|| CliError::invalid("windows must be a list"))?;
    if source_windows.is_empty() {
        return Err(CliError::invalid("workspace requires at least one window"));
    }
    let mut options = pairs(&value["options"], true, expand)?;
    let inherited = window_scoped(&mut options);
    let mut indexes = BTreeSet::new();
    let windows = source_windows
        .iter()
        .map(|source| {
            window(
                source,
                value,
                &directory,
                suppress,
                &mut indexes,
                &inherited,
                expand,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Workspace {
        source: path.to_owned(),
        name,
        script_directory: directory.clone(),
        directory,
        environment: pairs(&value["environment"], false, expand)?,
        options,
        global_options: pairs(&value["global_options"], true, expand)?,
        before_script: text(&value["before_script"], "before_script", expand)?,
        bridge,
        readiness,
        warnings,
        windows,
    })
}

/// A key under `workspace_builder_options` that this builder has no setting
/// for names one another builder does. A document written for that builder is
/// still a document this one can load, so the key is reported and passed
/// over rather than refusing the file.
fn unknown_builder_options(value: &Value) -> Result<Vec<String>> {
    let mut unknown = Vec::new();
    for key in document::object(value)?.keys() {
        if key.starts_with("x-") || key == "pane_readiness" {
            continue;
        }
        unknown.push(format!(
            "workspace_builder_options.{key} is not a setting this builder has; it was ignored"
        ));
    }
    Ok(unknown)
}

fn extension_bridge(value: &Value) -> Result<bool> {
    let plugins = match value.get("plugins") {
        None => false,
        Some(Value::Array(plugins)) => {
            for (index, plugin) in plugins.iter().enumerate() {
                if !plugin.is_string() {
                    return Err(CliError::invalid(format!(
                        "plugins[{index}] must be a string"
                    )));
                }
            }
            !plugins.is_empty()
        }
        Some(_) => return Err(CliError::invalid("plugins must be a list of strings")),
    };
    let builder = match value.get("workspace_builder") {
        None | Some(Value::Null) => false,
        Some(Value::String(builder)) => !builder.is_empty(),
        Some(_) => {
            return Err(CliError::invalid(
                "workspace_builder must be a string or null",
            ));
        }
    };
    Ok(plugins || builder)
}

fn readiness(options: &Value) -> Result<Option<bool>> {
    if options.is_null() {
        return Ok(None);
    }
    let value = document::object(options)?
        .get("pane_readiness")
        .unwrap_or(&Value::Null);
    if value.is_null() {
        return Ok(None);
    }
    match document::scalar(value).trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(None),
        "always" | "true" | "yes" | "on" | "1" => Ok(Some(true)),
        "never" | "false" | "no" | "off" | "0" => Ok(Some(false)),
        _ => Err(CliError::invalid(
            "pane_readiness must be auto, always/true/on/yes/1, or never/false/off/no/0",
        )),
    }
}

fn window(
    window: &Value,
    value: &Value,
    directory: &Path,
    suppress: bool,
    indexes: &mut BTreeSet<i32>,
    inherited: &[(String, String)],
    expand: Expand,
) -> Result<Window> {
    keys(
        window,
        &[
            "window_name",
            "window_index",
            "window_shell",
            "start_directory",
            "environment",
            "options",
            "options_after",
            "layout",
            "focus",
            "shell_command_before",
            "suppress_history",
            "panes",
        ],
        "window",
    )?;
    let window_directory = self::directory(&window["start_directory"], directory, expand)?;
    let environment = pairs(&window["environment"], false, expand)?;
    let window_suppress = boolean(&window["suppress_history"], suppress, "suppress_history")?;
    let index = if window["window_index"].is_null() {
        None
    } else {
        let index = document::scalar(&window["window_index"])
            .parse::<i32>()
            .map_err(|_| CliError::invalid("window_index must be a nonnegative integer"))?;
        if index < 0 || !indexes.insert(index) {
            return Err(CliError::invalid(
                "window_index must be nonnegative and unique",
            ));
        }
        Some(index)
    };
    let mut source_panes = if window["panes"].is_null() {
        vec![Value::Null]
    } else {
        window["panes"]
            .as_array()
            .ok_or_else(|| CliError::invalid("panes must be a list"))?
            .clone()
    };
    if source_panes.is_empty() {
        source_panes.push(Value::Null);
    }
    let panes = source_panes
        .into_iter()
        .map(|source| {
            pane(
                source,
                value,
                window,
                &window_directory,
                &environment,
                window_suppress,
                expand,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Window {
        name: text(&window["window_name"], "window_name", expand)?,
        index,
        layout: text(&window["layout"], "layout", expand)?,
        focus: boolean(&window["focus"], false, "focus")?,
        options: {
            let mut options = inherited.to_vec();
            options.extend(pairs(&window["options"], true, expand)?);
            options
        },
        options_after: pairs(&window["options_after"], true, expand)?,
        panes,
    })
}

fn pane(
    source: Value,
    value: &Value,
    window: &Value,
    window_directory: &Path,
    environment: &[(String, String)],
    window_suppress: bool,
    expand: Expand,
) -> Result<Pane> {
    let pane = if source.is_object() {
        source
    } else {
        json!({"shell_command":source})
    };
    keys(
        &pane,
        &[
            "shell_command",
            "shell_command_before",
            "environment",
            "start_directory",
            "focus",
            "shell",
            "enter",
            "suppress_history",
            "sleep_before",
            "sleep_after",
        ],
        "pane",
    )?;
    let mut sequence = entries(&value["shell_command_before"]);
    sequence.extend(entries(&window["shell_command_before"]));
    sequence.extend(entries(&pane["shell_command_before"]));
    sequence.extend(entries(&pane["shell_command"]));
    let suppress = boolean(
        &pane["suppress_history"],
        window_suppress,
        "suppress_history",
    )?;
    let shell = literal(
        pane.get("shell").unwrap_or(&window["window_shell"]),
        "shell",
    )?;
    let commands = commands(sequence, &pane, suppress)?;
    let mut environment = if pane.get("environment").is_some() {
        pairs(&pane["environment"], false, expand)?
    } else {
        environment.to_owned()
    };
    // The pane's shell expands `$NAME` in what it runs. The loader's value of
    // each variable named reaches it through the pane's environment, as data:
    // pasted into the text, as tmuxp does, a value holding `;` or `$(...)`
    // would run as a command of its own.
    let texts = commands.iter().map(|command| command.text.as_str());
    for name in texts
        .chain(shell.as_deref())
        .flat_map(discovery::referenced)
    {
        if environment.iter().any(|(set, _)| set == name) {
            continue;
        }
        if let Ok(value) = std::env::var(name) {
            environment.push((name.to_owned(), value));
        }
    }
    Ok(Pane {
        directory: directory(&pane["start_directory"], window_directory, expand)?,
        environment,
        shell,
        focus: boolean(&pane["focus"], false, "focus")?,
        commands,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_name_rejects_tmux_target_separators() {
        for (name, separator) in [("a:b", ':'), ("a.b", '.')] {
            let source = json!({"session_name":name,"windows":[{"panes":["blank"]}]});
            let Err(error) = workspace(&source, Path::new("/tmp/workspace.yaml")) else {
                panic!("{name} should have been refused");
            };
            assert!(
                error.message.contains(separator),
                "expected the message to name {separator:?}: {}",
                error.message
            );
        }
    }

    #[test]
    fn endpoint_fields_require_the_explicit_extension_route() -> Result<()> {
        for key in ["config", "socket_name"] {
            let mut value = json!({"session_name":"demo","windows":[{}]});
            value[key] = json!("endpoint");
            assert!(workspace(&value, Path::new("/tmp/workspace.yaml")).is_err());
            value["plugins"] = json!(["custom.Extension"]);
            assert!(workspace(&value, Path::new("/tmp/workspace.yaml"))?.bridge);
        }
        Ok(())
    }

    #[test]
    fn blank_shorthand_does_not_erase_explicit_commands_or_empty_enter() -> Result<()> {
        let source = json!({"session_name":"demo","suppress_history":false,"windows":[{"panes":["blank", ["blank","echo yes"], {"shell_command":[{"cmd":"blank","sleep_after":0.25},{"cmd":"","sleep_after":null},"echo done"]}]}]});
        let workspace = workspace(&source, Path::new("/tmp/workspace.yaml"))?;
        let panes = &workspace.windows[0].panes;
        assert!(panes[0].commands.is_empty());
        assert_eq!(panes[1].commands[0].text, "blank");
        assert_eq!(panes[2].commands.len(), 3);
        assert_eq!(panes[2].commands[0].text, "blank");
        assert_eq!(panes[2].commands[1].text, "");
        assert_eq!(panes[2].commands[1].after, Duration::ZERO);
        assert_eq!(panes[2].commands[2].after, Duration::ZERO);
        Ok(())
    }

    #[test]
    fn invalid_readiness_is_rejected_before_any_backend() {
        for options in [json!({"pane_readiness":"sometimes"}), json!(["always"])] {
            let source = json!({"session_name":"demo","workspace_builder_options":options,"windows":[{"panes":["blank"]}]});
            assert!(workspace(&source, Path::new("/tmp/workspace.yaml")).is_err());
        }
    }

    /// A setting another builder understands is reported and passed over: the
    /// document still loads, and the setting this builder does have is still
    /// read out of the same mapping.
    #[test]
    fn a_setting_for_another_builder_warns_rather_than_refusing() -> Result<()> {
        for options in [
            json!({"pane_readines":"never"}),
            json!({"pane_readiness":"never", "timeout":1}),
        ] {
            let source = json!({"session_name":"demo","workspace_builder_options":options,"windows":[{"panes":["blank"]}]});
            let workspace = workspace(&source, Path::new("/tmp/workspace.yaml"))?;
            assert_eq!(workspace.warnings.len(), 1, "{:?}", workspace.warnings);
            assert!(
                workspace.warnings[0].contains("workspace_builder_options."),
                "{:?}",
                workspace.warnings
            );
        }
        Ok(())
    }

    #[test]
    fn readiness_preserves_native_values_and_extension_fields() -> Result<()> {
        for (value, expected) in [
            (Value::Null, None),
            (json!({}), None),
            (json!({"pane_readiness":"always"}), Some(true)),
            (json!({"pane_readiness":false}), Some(false)),
        ] {
            let source = json!({"session_name":"demo","workspace_builder_options":value,"windows":[{"panes":["blank"]}]});
            assert_eq!(
                workspace(&source, Path::new("workspace.yaml"))?.readiness,
                expected
            );
        }
        for (plugins, builder) in [
            (json!(["example.Plugin"]), Value::Null),
            (json!([]), json!("example:Builder")),
        ] {
            let source = json!({"session_name":"demo","plugins":plugins,"workspace_builder":builder,"workspace_builder_options":{"extension_setting":true},"windows":[{"panes":["blank"]}]});
            assert!(workspace(&source, Path::new("workspace.yaml"))?.bridge);
        }
        Ok(())
    }

    #[test]
    fn x_prefixed_keys_are_inert_at_every_level_and_other_unknowns_still_refuse() -> Result<()> {
        let source = json!({
            "session_name":"demo",
            "x-workspace-level":{"anything":1},
            "windows":[{"x-window-level":true,"panes":[{"x-pane-level":"kept","shell_command":"echo hi"}]}],
        });
        workspace(&source, Path::new("workspace.yaml"))?;

        for (level, key) in [
            (
                json!({"session_name":"demo","not-x-prefixed":1,"windows":[{"panes":["blank"]}]}),
                "workspace",
            ),
            (
                json!({"session_name":"demo","windows":[{"not-x-prefixed":1,"panes":["blank"]}]}),
                "window",
            ),
            (
                json!({"session_name":"demo","windows":[{"panes":[{"not-x-prefixed":1,"shell_command":"echo hi"}]}]}),
                "pane",
            ),
        ] {
            let Err(error) = workspace(&level, Path::new("workspace.yaml")) else {
                panic!("{key} should have refused an unknown key that is not x-prefixed");
            };
            assert_eq!(error.code, "unsupported_key");
            assert!(error.message.contains("x-"), "{}", error.message);
        }
        Ok(())
    }
}
