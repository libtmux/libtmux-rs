//! The startup-frozen public surface and its closed wire grammars.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::error::Error;

use serde_json::json;
use tmux_mcp::{Selection, TmuxTools};

type TestResult = Result<(), Box<dyn Error>>;

const INSPECT: &[&str] = &[
    "list_sessions",
    "list_windows",
    "list_panes",
    "get_server_info",
    "get_tmux_capabilities",
    "get_session_info",
    "get_window_info",
    "get_pane_info",
    "capture_pane",
    "capture_since",
    "snapshot_pane",
    "search_panes",
    "find_pane_by_position",
    "wait_for_text",
    "get_tmux_variables",
    "show_option",
    "show_environment",
    "show_hooks",
    "call_read_tools_batch",
];
const MANAGE: &[&str] = &[
    "rename_session",
    "rename_window",
    "select_window",
    "select_pane",
    "select_layout",
    "resize_window",
    "resize_pane",
    "move_window",
    "swap_pane",
    "set_pane_title",
    "wait_for_channel",
    "signal_channel",
    "set_mouse_enabled",
];
const EXECUTE: &[&str] = &[
    "create_session",
    "create_window",
    "split_window",
    "respawn_pane",
    "run_shell_command",
    "send_keys",
    "send_keys_batch",
    "paste_text",
    "set_synchronize_panes",
];
const TEARDOWN: &[&str] = &[
    "clear_pane_scrollback",
    "set_history_limit",
    "kill_pane",
    "kill_window",
    "kill_session",
];

fn tools(toolsets: &str) -> Result<TmuxTools, Box<dyn Error>> {
    Ok(TmuxTools::builder(libtmux::tokio::Server::new()?)
        .selection(Selection::parse(Some(toolsets), None, None)?)
        .build())
}

#[test]
fn only_waiting_on_a_channel_accepts_seconds() -> TestResult {
    let offered = tools("manage")?.offered();
    for (name, accepts_seconds) in [("wait_for_channel", true), ("signal_channel", false)] {
        let tool = offered
            .iter()
            .find(|tool| tool.name == name)
            .expect("channel tool");
        let schema = serde_json::Value::Object((*tool.input_schema).clone());
        let validator = jsonschema::draft202012::new(&schema)?;
        assert!(validator.is_valid(&json!({"channel": "build"})), "{name}");
        assert_eq!(
            validator.is_valid(&json!({"channel": "build", "seconds": 5})),
            accepts_seconds,
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn placement_tools_require_the_complete_listed_link() -> TestResult {
    let offered = tools("manage")?.offered();
    let link = json!({
        "session_id": "$1", "index": 2, "window_id": "@3",
        "generation": {"pid": 123, "started": 456},
    });
    for (name, mut arguments) in [
        ("select_window", json!({"link": link})),
        (
            "move_window",
            json!({"link": link, "destination_session": "$4", "destination_index": 7}),
        ),
    ] {
        let tool = offered
            .iter()
            .find(|tool| tool.name == name)
            .expect("placement tool");
        let schema = serde_json::Value::Object((*tool.input_schema).clone());
        let validator = jsonschema::draft202012::new(&schema)?;
        assert!(
            validator.is_valid(&arguments),
            "{name} rejected a complete link"
        );
        let old = arguments.as_object_mut().expect("arguments").remove("link");
        arguments["window"] = json!("@3");
        assert!(
            !validator.is_valid(&arguments),
            "{name} accepted an intrinsic id"
        );
        arguments
            .as_object_mut()
            .expect("arguments")
            .remove("window");
        arguments["link"] = old.expect("saved link");
        arguments["link"]
            .as_object_mut()
            .expect("link")
            .remove("generation");
        assert!(
            !validator.is_valid(&arguments),
            "{name} accepted an unqualified link"
        );
    }
    Ok(())
}

#[test]
fn mcp_layout_schema_describes_native_names_and_saved_layouts() -> TestResult {
    let tool = tools("manage")?
        .offered()
        .into_iter()
        .find(|tool| tool.name == "select_layout")
        .expect("layout tool");
    let description = tool.description.expect("tool description");
    let input = tool.input_schema["properties"]["layout"]["description"]
        .as_str()
        .expect("layout description");
    for text in [description.as_ref(), input] {
        assert!(text.contains("abbreviation"), "{text}");
        assert!(text.contains("saved"), "{text}");
        assert!(text.contains("daemon"), "{text}");
    }
    Ok(())
}

#[test]
fn every_toolset_permutation_is_exact() -> TestResult {
    let groups = [
        ("inspect", INSPECT),
        ("manage", MANAGE),
        ("execute", EXECUTE),
        ("teardown", TEARDOWN),
    ];
    for mask in 0_u8..16 {
        let selected = groups
            .iter()
            .enumerate()
            .filter(|(bit, _)| mask & (1 << bit) != 0)
            .map(|(_, (name, _))| *name)
            .collect::<Vec<_>>()
            .join(",");
        let expected: BTreeSet<_> = groups
            .iter()
            .enumerate()
            .filter(|(bit, _)| mask & (1 << bit) != 0)
            .flat_map(|(_, (_, names))| names.iter().map(|name| (*name).to_owned()))
            .collect();
        let actual: BTreeSet<_> = tools(&selected)?
            .offered()
            .into_iter()
            .map(|tool| tool.name.into_owned())
            .collect();

        assert_eq!(actual, expected, "LIBTMUX_TOOLSETS={selected:?}");
    }
    Ok(())
}

#[test]
fn every_advertised_schema_is_valid_and_closed() -> TestResult {
    let all_tools = tools("inspect,manage,execute,teardown")?;
    for tool in all_tools.offered() {
        let input = serde_json::Value::Object((*tool.input_schema).clone());
        jsonschema::draft202012::meta::validate(&input)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        assert_eq!(input["additionalProperties"], false, "{} input", tool.name);
        if let Some(output) = tool.output_schema {
            let output = serde_json::Value::Object((*output).clone());
            jsonschema::draft202012::meta::validate(&output)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
        }
    }
    Ok(())
}

/// Whole-call hints cover configured tmux behavior for every toolset,
/// including inspect tools whose direct operation only observes.
#[test]
fn capability_schema_descriptions_exclude_rustdoc_examples() -> TestResult {
    let tool = tools("inspect")?
        .offered()
        .into_iter()
        .find(|tool| tool.name == "get_tmux_capabilities")
        .expect("the capability tool");
    let output = tool.output_schema.expect("typed capability output");
    for name in ["CapabilityHandling", "CapabilitySupport"] {
        let description = output["$defs"][name]["description"]
            .as_str()
            .expect("a schema description");
        assert!(
            !description
                .lines()
                .any(|line| line.starts_with('#') || line.starts_with("```")),
            "{name} copies Rust examples into the MCP schema: {description}"
        );
    }
    Ok(())
}

#[test]
fn every_toolset_carries_configurable_tmux_whole_call_hints() -> TestResult {
    for tool in tools("inspect,manage,execute,teardown")?.offered() {
        let name = tool.name.as_ref();
        let hints = tool.annotations.as_ref().expect("annotations");
        assert_eq!(hints.read_only_hint, Some(false), "{name} readOnlyHint");
        assert_eq!(hints.destructive_hint, Some(true), "{name} destructiveHint");
        assert_eq!(hints.idempotent_hint, Some(false), "{name} idempotentHint");
        assert_eq!(hints.open_world_hint, Some(true), "{name} openWorldHint");
    }
    Ok(())
}

/// Collect every property below `schema` that has no description.
///
/// A `const` property is exempt: its one legal value says all there is.
fn undocumented(schema: &serde_json::Value, path: &str, missing: &mut Vec<String>) {
    match schema {
        serde_json::Value::Object(object) => {
            if let Some(properties) = object
                .get("properties")
                .and_then(serde_json::Value::as_object)
            {
                for (name, property) in properties {
                    let described = property
                        .get("description")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|text| !text.trim().is_empty());
                    if !described && property.get("const").is_none() {
                        missing.push(format!("{path}.{name}"));
                    }
                }
            }
            for (key, value) in object {
                undocumented(value, &format!("{path}/{key}"), missing);
            }
        }
        serde_json::Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                undocumented(item, &format!("{path}/{index}"), missing);
            }
        }
        _ => {}
    }
}

#[test]
fn every_input_property_carries_a_description() -> TestResult {
    let mut missing = Vec::new();
    for tool in tools("inspect,manage,execute,teardown")?.offered() {
        let input = serde_json::Value::Object((*tool.input_schema).clone());
        undocumented(&input, &tool.name, &mut missing);
    }

    assert!(
        missing.is_empty(),
        "{} undocumented input properties: {missing:#?}",
        missing.len()
    );
    Ok(())
}

/// A client downloads `tools/list` before its first call, and a copy of
/// every tool in `_meta` once nearly doubled it unnoticed.
///
/// The ceiling leaves room for new descriptions, not for a second copy of
/// any schema.
#[test]
fn default_tool_list_stays_under_its_byte_ceiling() -> TestResult {
    // The daemon feature report adds one 3.9 kB schema and one inspect route.
    // Keep the first download bounded as each new tool joins the default set.
    const CEILING: usize = 124_100;
    let tools = TmuxTools::builder(libtmux::tokio::Server::new()?)
        .selection(Selection::parse_for_socket(None, None, None, true)?)
        .build();
    let bytes = serde_json::to_string(&tools.offered())?.len();

    assert!(
        bytes <= CEILING,
        "tools/list carries {bytes} bytes of tools, over its {CEILING}-byte ceiling"
    );
    Ok(())
}

/// Streamed text repeats every redraw a line editor makes, so an agent
/// reading it has to know the screen is elsewhere.
#[test]
fn streamed_text_says_it_is_not_the_screen() -> TestResult {
    let offered = tools("inspect,execute")?.offered();
    for (name, field) in [
        ("wait_for_text", "text"),
        ("capture_since", "text"),
        ("run_shell_command", "output"),
    ] {
        let tool = offered
            .iter()
            .find(|tool| tool.name == name)
            .expect("streaming tool");
        let description = tool.description.as_deref().expect("description");
        let output =
            serde_json::Value::Object((**tool.output_schema.as_ref().expect("output")).clone());
        let field = output["properties"][field]["description"]
            .as_str()
            .expect("field description");

        for text in [description, field] {
            // Rustdoc line breaks reach the wire inside a field description.
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(text.contains("not the rendered screen"), "{name}: {text}");
            assert!(text.contains("capture_pane"), "{name}: {text}");
        }
    }
    Ok(())
}

#[test]
fn configured_process_routes_have_no_executable_payload() -> TestResult {
    let tools = tools("execute")?;
    for name in [
        "create_session",
        "create_window",
        "split_window",
        "respawn_pane",
    ] {
        let tool = tools
            .offered()
            .into_iter()
            .find(|tool| tool.name == name)
            .expect("configured-process route");
        let properties = tool.input_schema["properties"]
            .as_object()
            .expect("object properties");
        for prohibited in ["command", "environment", "env"] {
            assert!(!properties.contains_key(prohibited), "{name}: {prohibited}");
        }
    }
    Ok(())
}

#[test]
fn foreground_commands_expose_no_retired_job_handle() -> TestResult {
    let tool = tools("execute")?
        .offered()
        .into_iter()
        .find(|tool| tool.name == "run_shell_command")
        .expect("pane-command route");
    let output = tool.output_schema.expect("typed output");
    let properties = output["properties"].as_object().expect("object properties");

    assert!(!properties.contains_key("job"));
    Ok(())
}

#[test]
fn pane_input_guards_add_no_mode_controls() -> TestResult {
    let tools = tools("execute")?;
    for name in [
        "send_keys",
        "send_keys_batch",
        "paste_text",
        "run_shell_command",
    ] {
        let tool = tools
            .offered()
            .into_iter()
            .find(|tool| tool.name == name)
            .expect("pane input route");
        let properties = tool.input_schema["properties"]
            .as_object()
            .expect("object properties");
        for prohibited in ["force", "cancel_mode", "exit_mode"] {
            assert!(!properties.contains_key(prohibited), "{name}: {prohibited}");
        }
    }
    Ok(())
}

#[test]
fn pane_text_results_also_declare_their_structured_tmux_metadata() -> TestResult {
    let tools = tools("inspect,execute")?;
    for name in [
        "capture_pane",
        "capture_since",
        "wait_for_text",
        "run_shell_command",
    ] {
        let tool = tools
            .offered()
            .into_iter()
            .find(|tool| tool.name == name)
            .expect("pane text route");
        let capability = tool
            .meta
            .as_ref()
            .and_then(|meta| meta.0.get("com.git-pull.libtmux-mcp/capability"))
            .expect("capability row");

        assert_eq!(
            capability["outputClasses"],
            json!(["tmux-metadata", "terminal-content"]),
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn choice_vocabularies_reject_unknown_values() -> TestResult {
    let tools = tools("manage,execute")?;
    for (name, valid, invalid) in [
        (
            "split_window",
            json!({"pane": "%1", "direction": "above"}),
            json!({"pane": "%1", "direction": "sideways"}),
        ),
        (
            "resize_pane",
            json!({"pane": "%1", "direction": "left", "cells": 1}),
            json!({"pane": "%1", "direction": "inward", "cells": 1}),
        ),
        (
            "select_window",
            json!({"link": {"session_id": "$1", "index": 2, "window_id": "@3", "generation": {"pid": 123, "started": 456}}, "direction": "last"}),
            json!({"link": {"session_id": "$1", "index": 2, "window_id": "@3", "generation": {"pid": 123, "started": 456}}, "direction": "first"}),
        ),
    ] {
        let tool = tools
            .offered()
            .into_iter()
            .find(|tool| tool.name == name)
            .expect("route");
        let schema = serde_json::Value::Object((*tool.input_schema).clone());
        let validator = jsonschema::draft202012::new(&schema)?;
        assert!(validator.is_valid(&valid), "{name} rejected {valid}");
        assert!(!validator.is_valid(&invalid), "{name} accepted {invalid}");
    }
    Ok(())
}

#[test]
fn batch_error_policy_is_a_typed_on_error_enum() -> TestResult {
    let tools = tools("inspect,execute")?;
    for name in ["call_read_tools_batch", "send_keys_batch"] {
        let tool = tools
            .offered()
            .into_iter()
            .find(|tool| tool.name == name)
            .expect("batch route");
        let schema = serde_json::Value::Object((*tool.input_schema).clone());
        let properties = schema["properties"].as_object().expect("input properties");
        let on_error = &properties["on_error"];
        let enum_schema = on_error["$ref"]
            .as_str()
            .and_then(|reference| reference.strip_prefix("#/$defs/"))
            .map_or(on_error, |name| &schema["$defs"][name]);
        let values: BTreeSet<_> = enum_schema["enum"]
            .as_array()
            .expect("typed on_error enum")
            .iter()
            .map(|value| value.as_str().expect("on_error value"))
            .collect();

        assert_eq!(values, BTreeSet::from(["continue", "stop"]), "{name}");
        assert!(!properties.contains_key("continue_on_error"), "{name}");
    }
    Ok(())
}

#[test]
fn pattern_schemas_publish_the_runtime_limits() -> TestResult {
    let tools = tools("inspect")?;
    for (name, valid, invalid) in [
        (
            "search_panes",
            json!({"pattern": "x".repeat(4096)}),
            json!({"pattern": "x".repeat(4097)}),
        ),
        (
            "wait_for_text",
            json!({"pane": "%1", "patterns": vec!["x"; 32]}),
            json!({"pane": "%1", "patterns": vec!["x"; 33]}),
        ),
    ] {
        let tool = tools
            .offered()
            .into_iter()
            .find(|tool| tool.name == name)
            .expect("route");
        let schema = serde_json::Value::Object((*tool.input_schema).clone());
        let validator = jsonschema::draft202012::new(&schema)?;

        assert!(validator.is_valid(&valid), "{name} rejected its limit");
        assert!(!validator.is_valid(&invalid), "{name} exceeded its limit");
    }
    Ok(())
}

#[test]
fn tmux_variable_schema_accepts_only_a_bounded_name_list() -> TestResult {
    let tool = tools("inspect")?
        .offered()
        .into_iter()
        .find(|tool| tool.name == "get_tmux_variables")
        .expect("tmux variable route");
    let schema = serde_json::Value::Object((*tool.input_schema).clone());
    let validator = jsonschema::draft202012::new(&schema)?;

    assert!(validator.is_valid(&json!({"names": ["session_name"], "pane": "%1"})));
    for invalid in [
        json!({"names": []}),
        json!({"names": vec!["pane_id"; 33]}),
        json!({"names": ["#{pane_id}"]}),
        json!({"names": ["pane-id"]}),
    ] {
        assert!(!validator.is_valid(&invalid), "accepted {invalid}");
    }
    Ok(())
}

#[test]
fn read_batch_schema_names_exact_effective_nested_authority() -> TestResult {
    let eligible: Vec<_> = INSPECT
        .iter()
        .copied()
        .filter(|name| !matches!(*name, "wait_for_text" | "call_read_tools_batch"))
        .collect();
    let mut expected: BTreeSet<_> = eligible.iter().copied().collect();
    expected.remove("capture_pane");
    let selected = Selection::parse(Some("inspect"), None, Some("capture_pane"))?;
    let tools = TmuxTools::builder(libtmux::tokio::Server::new()?)
        .selection(selected)
        .build();
    let batch = tools
        .offered()
        .into_iter()
        .find(|tool| tool.name == "call_read_tools_batch")
        .expect("batch route");
    let schema = serde_json::Value::Object((*batch.input_schema).clone());
    let operations = &schema["properties"]["operations"];
    assert_eq!(operations["minItems"], 1);
    assert_eq!(operations["maxItems"], 16);
    let names: BTreeSet<_> = schema["properties"]["operations"]["items"]["oneOf"]
        .as_array()
        .unwrap_or_else(|| panic!("nested tool enum: {schema}"))
        .iter()
        .map(|branch| {
            branch["properties"]["tool"]["const"]
                .as_str()
                .expect("tool name")
        })
        .collect();

    assert!(!names.contains("capture_pane"));
    assert_eq!(names, expected);

    let exclusions = eligible.join(",");
    let selected = Selection::parse(Some("inspect"), None, Some(&exclusions))?;
    let tools = TmuxTools::builder(libtmux::tokio::Server::new()?)
        .selection(selected)
        .build();
    let batch = tools
        .offered()
        .into_iter()
        .find(|tool| tool.name == "call_read_tools_batch")
        .expect("batch route");
    let schema = serde_json::Value::Object((*batch.input_schema).clone());
    jsonschema::draft202012::meta::validate(&schema)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let validator = jsonschema::draft202012::new(&schema)?;
    assert!(!validator.is_valid(&json!({
        "operations": [{"tool": "list_sessions", "arguments": {}}],
        "on_error": "stop"
    })));
    Ok(())
}

#[test]
fn capability_rows_publish_only_schema_keyed_literalization_controls() -> TestResult {
    let all_tools = tools("inspect,manage,execute,teardown")?;

    for tool in all_tools.offered() {
        let meta = tool.meta.as_ref().expect("tool metadata");
        assert!(
            meta.0.keys().all(|key| !key.contains("internal")),
            "{}: {:?}",
            tool.name,
            meta.0.keys().collect::<Vec<_>>(),
        );
        let capability = meta
            .0
            .get("com.git-pull.libtmux-mcp/capability")
            .expect("capability row");
        let literalization = capability["inputLiteralization"]
            .as_object()
            .expect("input literalization");
        let schema_keys = tool.input_schema["properties"]
            .as_object()
            .expect("schema properties");

        assert!(capability.get("inputSinks").is_none(), "{}", tool.name);
        assert!(
            capability.get("tmuxFormatControls").is_none(),
            "{}",
            tool.name,
        );
        assert!(
            literalization.values().all(|strategy| matches!(
                strategy.as_str(),
                Some("double-hash-once" | "validated-variable-name")
            )),
            "{}: {literalization:?}",
            tool.name,
        );
        assert!(
            literalization
                .keys()
                .all(|name| schema_keys.contains_key(name)),
            "{}: {literalization:?}",
            tool.name,
        );
    }

    let controls = |name: &str| {
        let tool = tools("inspect")?
            .offered()
            .into_iter()
            .find(|tool| tool.name == name)
            .ok_or_else(|| format!("missing tool {name}"))?;
        let capability = tool
            .meta
            .as_ref()
            .and_then(|meta| meta.0.get("com.git-pull.libtmux-mcp/capability"))
            .ok_or_else(|| format!("missing capability row for {name}"))?;
        Ok::<_, Box<dyn Error>>(capability["inputLiteralization"].clone())
    };
    assert_eq!(
        controls("get_tmux_variables")?["names"],
        "validated-variable-name"
    );
    assert_eq!(controls("show_option")?["name"], "double-hash-once");
    Ok(())
}

#[test]
fn aggregate_only_selection_keeps_native_pruned_operation_schemas() -> TestResult {
    let selected = Selection::parse(
        Some(""),
        Some("call_read_tools_batch"),
        Some("capture_pane"),
    )?;
    let tools = TmuxTools::builder(libtmux::tokio::Server::new()?)
        .selection(selected)
        .build();
    let offered = tools.offered();
    assert_eq!(offered.len(), 1);
    let batch = &offered[0];
    assert_eq!(batch.name, "call_read_tools_batch");
    let capability = batch
        .meta
        .as_ref()
        .and_then(|meta| meta.0.get("com.git-pull.libtmux-mcp/capability"))
        .expect("capability row");
    let authority: BTreeSet<_> = capability["nestedAuthority"]
        .as_array()
        .expect("nested authority")
        .iter()
        .map(|name| name.as_str().expect("nested name"))
        .collect();
    assert_eq!(authority.len(), 16);
    assert!(!authority.contains("capture_pane"));

    let schema = serde_json::Value::Object((*batch.input_schema).clone());
    jsonschema::draft202012::meta::validate(&schema)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let validator = jsonschema::draft202012::new(&schema)?;
    assert!(validator.is_valid(&json!({
        "operations": [{"tool": "list_sessions", "arguments": {}}],
        "on_error": "stop"
    })));
    assert!(validator.is_valid(&json!({
        "operations": [{"tool": "get_pane_info", "arguments": {"pane": "%1"}}],
        "on_error": "stop"
    })));
    assert!(!validator.is_valid(&json!({
        "operations": [{"tool": "get_pane_info", "arguments": {}}],
        "on_error": "stop"
    })));
    assert!(!validator.is_valid(&json!({
        "operations": [{"tool": "list_sessions", "arguments": {"extra": true}}],
        "on_error": "stop"
    })));
    assert!(!validator.is_valid(&json!({
        "operations": [{"tool": "capture_pane", "arguments": {"pane": "%1"}}],
        "on_error": "stop"
    })));
    Ok(())
}

#[test]
fn empty_aggregate_authority_has_a_valid_impossible_schema() -> TestResult {
    let eligible = INSPECT
        .iter()
        .copied()
        .filter(|name| !matches!(*name, "wait_for_text" | "call_read_tools_batch"))
        .collect::<Vec<_>>();
    let selected = Selection::parse(
        Some(""),
        Some("call_read_tools_batch"),
        Some(&eligible.join(",")),
    )?;
    let tools = TmuxTools::builder(libtmux::tokio::Server::new()?)
        .selection(selected)
        .build();
    let batch = tools.offered().into_iter().next().expect("batch route");
    let schema = serde_json::Value::Object((*batch.input_schema).clone());
    jsonschema::draft202012::meta::validate(&schema)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let validator = jsonschema::draft202012::new(&schema)?;
    assert!(!validator.is_valid(&json!({
        "operations": [{"tool": "list_sessions", "arguments": {}}],
        "on_error": "stop"
    })));
    let capability = batch
        .meta
        .as_ref()
        .and_then(|meta| meta.0.get("com.git-pull.libtmux-mcp/capability"))
        .expect("capability row");
    assert_eq!(capability["nestedAuthority"], json!([]));
    assert_eq!(capability["tmuxEffects"], json!(["observe"]));
    assert_eq!(capability["outputClasses"], json!([]));
    Ok(())
}

#[test]
fn retired_background_job_subsystem_is_structurally_absent() -> TestResult {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    assert!(!source.join("jobs.rs").exists());
    assert!(!source.join("jobs").exists());

    let library = std::fs::read_to_string(source.join("lib.rs"))?;
    let observer = std::fs::read_to_string(source.join("tools/observe.rs"))?;
    let errors = std::fs::read_to_string(source.join("tools/error.rs"))?;
    let joined = format!("{library}\n{observer}\n{errors}");
    for retired in [
        "mod jobs;",
        "JobTable",
        "MAX_JOBS",
        "background job capacity",
    ] {
        assert!(
            !joined.contains(retired),
            "retired job token remains: {retired}"
        );
    }
    Ok(())
}

#[test]
fn aggregate_effects_and_outputs_follow_pruned_authority() -> TestResult {
    let inspect = tools("inspect")?;
    let capture = inspect
        .offered()
        .into_iter()
        .find(|tool| tool.name == "capture_since")
        .expect("capture_since route");
    let capture_capability = capture
        .meta
        .as_ref()
        .and_then(|meta| meta.0.get("com.git-pull.libtmux-mcp/capability"))
        .expect("capability row");
    assert_eq!(capture_capability["tmuxEffects"], json!(["observe"]));

    let selected = Selection::parse(
        Some(""),
        Some("call_read_tools_batch"),
        Some("capture_since"),
    )?;
    let tools = TmuxTools::builder(libtmux::tokio::Server::new()?)
        .selection(selected)
        .build();
    let batch = tools.offered().into_iter().next().expect("batch route");
    let capability = batch
        .meta
        .as_ref()
        .and_then(|meta| meta.0.get("com.git-pull.libtmux-mcp/capability"))
        .expect("capability row");

    assert_eq!(capability["tmuxEffects"], json!(["observe"]));
    assert_eq!(
        capability["outputClasses"],
        json!([
            "tmux-metadata",
            "terminal-content",
            "process-environment",
            "configured-command"
        ])
    );

    let excluded = INSPECT
        .iter()
        .copied()
        .filter(|name| {
            !matches!(
                *name,
                "wait_for_text" | "call_read_tools_batch" | "capture_since"
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let selected = Selection::parse(Some(""), Some("call_read_tools_batch"), Some(&excluded))?;
    let tools = TmuxTools::builder(libtmux::tokio::Server::new()?)
        .selection(selected)
        .build();
    let batch = tools.offered().into_iter().next().expect("batch route");
    let capability = batch
        .meta
        .as_ref()
        .and_then(|meta| meta.0.get("com.git-pull.libtmux-mcp/capability"))
        .expect("capability row");
    assert_eq!(capability["tmuxEffects"], json!(["observe"]));
    assert_eq!(
        capability["outputClasses"],
        json!(["tmux-metadata", "terminal-content"])
    );
    Ok(())
}
