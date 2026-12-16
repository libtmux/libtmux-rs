//! The frozen tool surface as an MCP client reaches it.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

#[path = "support/fixture.rs"]
mod fixture;

use std::collections::BTreeSet;

use libtmux::tokio::test::TestServer;
use rmcp::model::{CallToolRequestParams, ReadResourceRequestParams, ResourceContents};
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt as _, serve_server};
use serde_json::{Value, json};
use tmux_mcp::{Selection, SocketProvenance, TmuxTools};

struct Wire {
    client: RunningService<RoleClient, ()>,
    server: tokio::task::JoinHandle<()>,
}

impl Wire {
    async fn connect(tools: TmuxTools) -> Self {
        let (client_transport, server_transport) = tokio::io::duplex(1 << 20);
        let server = tokio::spawn(async move {
            let service = serve_server(tools, server_transport)
                .await
                .expect("server starts");
            let _ = service.waiting().await;
        });
        let client = ().serve(client_transport).await.expect("client connects");
        Self { client, server }
    }

    async fn call(&self, name: &'static str, arguments: Value) -> rmcp::model::CallToolResult {
        let request = CallToolRequestParams::new(name)
            .with_arguments(arguments.as_object().cloned().expect("object arguments"));
        self.client
            .call_tool(request)
            .await
            .unwrap_or_else(|error| panic!("{name} failed: {error}"))
    }

    async fn shutdown(self) {
        self.client.cancel().await.expect("client shuts down");
        let _ = self.server.await;
    }
}

fn selection(toolsets: &str) -> Selection {
    Selection::parse(Some(toolsets), None, None).expect("valid selection")
}

#[tokio::test]
async fn client_sees_the_exact_cross_port_inventory() {
    let server = libtmux::tokio::Server::builder()
        .socket_name("libtmux-mcp")
        .build()
        .expect("server config");
    let tools = TmuxTools::builder(server)
        .selection(selection("inspect,manage,execute,teardown"))
        .build();
    let wire = Wire::connect(tools).await;
    let peer = wire.client.peer_info().expect("server initialized");
    let identity = peer.server_info.as_ref().expect("server identifies itself");
    assert_eq!(identity.name, env!("CARGO_PKG_NAME"));
    assert_eq!(identity.version, env!("CARGO_PKG_VERSION"));
    let actual: BTreeSet<_> = wire
        .client
        .list_all_tools()
        .await
        .expect("tools list")
        .into_iter()
        .map(|tool| tool.name.into_owned())
        .collect();
    let expected: BTreeSet<_> = [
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
        "set_history_limit",
        "create_session",
        "create_window",
        "split_window",
        "respawn_pane",
        "run_shell_command",
        "send_keys",
        "send_keys_batch",
        "paste_text",
        "set_synchronize_panes",
        "clear_pane_scrollback",
        "kill_pane",
        "kill_window",
        "kill_session",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    assert_eq!(actual, expected);
    wire.shutdown().await;
}

#[tokio::test]
async fn descriptions_annotations_and_manifest_metadata_survive_the_wire() {
    let tools = TmuxTools::builder(libtmux::tokio::Server::new().expect("server config"))
        .selection(selection("inspect,manage,execute,teardown"))
        .build();
    let wire = Wire::connect(tools).await;
    let listed = wire.client.list_all_tools().await.expect("tools list");

    for tool in listed {
        let schemas = serde_json::to_string(&(&tool.input_schema, &tool.output_schema))
            .expect("discovery schemas serialise");
        assert!(
            !schemas.contains("```"),
            "{} leaked Rust examples into MCP discovery",
            tool.name
        );
        let description = tool.description.expect("controlled description");
        // The safety sentence trails the tool's own text, so a
        // caller that truncates to the first sentence still sees something
        // that names what the tool does.
        assert!(
            description.ends_with("Inspect tmux metadata; accepts no client-supplied executable input.")
                || description.ends_with("Returned content may be sensitive or untrusted.")
                || description.ends_with("Read the tmux environment; accepts no client-supplied executable input. Values are withheld unless the operator allowed the name.")
                || description.ends_with("Read configured tmux commands; accepts no client-supplied executable input. Returned values may contain executable configuration.")
                || description.ends_with("Change tmux state; no client-supplied executable input.")
                || description.ends_with("Start a pane's configured process; accepts no command payload.")
                || description.ends_with("Send input to a pane's program; a shell that receives it runs it with your user's permissions.")
                || description.ends_with("Run a shell command in a pane with your user's permissions.")
                || description.ends_with("Delete tmux state; accepts no command payload."),
            "{}: {description}",
            tool.name,
        );
        let annotations = tool.annotations.expect("whole-call annotations");
        assert_eq!(
            annotations.read_only_hint,
            Some(false),
            "{} readOnlyHint",
            tool.name
        );
        assert_eq!(
            annotations.destructive_hint,
            Some(true),
            "{} destructiveHint",
            tool.name
        );
        assert_eq!(
            annotations.idempotent_hint,
            Some(false),
            "{} idempotentHint",
            tool.name
        );
        assert_eq!(
            annotations.open_world_hint,
            Some(true),
            "{} openWorldHint",
            tool.name
        );
        assert!(
            tool.meta
                .as_ref()
                .and_then(|meta| meta.0.get("com.git-pull.libtmux-mcp/capability"))
                .is_some(),
            "{}",
            tool.name,
        );
    }
    wire.shutdown().await;
}

#[tokio::test]
async fn an_observe_tool_discloses_whole_call_hints_when_a_configured_hook_changes_tmux() {
    let guard = TestServer::new().await.expect("fixture starts");
    guard
        .session("observe-hook")
        .await
        .expect("fixture session");
    let configured = guard
        .server()
        .cmd(
            libtmux::tokio::Command::new("set-hook")
                .arg("-g")
                .arg("after-list-sessions")
                .arg("set-option -g @mcp-observe-hook fired"),
        )
        .await
        .expect("hook client completes");
    assert!(configured.success(), "hook installs");
    let tools = TmuxTools::builder(guard.server().clone())
        .selection(selection("inspect"))
        .build();
    let wire = Wire::connect(tools).await;
    let listed = wire.client.list_all_tools().await.expect("tools list");
    let tool = listed
        .iter()
        .find(|tool| tool.name == "list_sessions")
        .expect("list tool");
    let result = wire.call("list_sessions", json!({})).await;
    let observed = guard
        .server()
        .cmd(
            libtmux::tokio::Command::new("show-options")
                .arg("-gqv")
                .arg("@mcp-observe-hook"),
        )
        .await
        .expect("read hook witness");
    wire.shutdown().await;
    guard.shutdown().await.expect("fixture shuts down");

    assert_ne!(result.is_error, Some(true), "the observe tool completes");
    assert_eq!(
        observed.stdout(),
        b"fired\n",
        "the configured hook changed tmux"
    );
    let row = &tool.meta.as_ref().expect("metadata").0["com.git-pull.libtmux-mcp/capability"];
    assert_eq!(row["processReach"], "none");
    assert_eq!(row["tmuxEffects"], json!(["observe"]));
    assert_eq!(row["outputClasses"], json!(["tmux-metadata"]));
    let annotations = tool.annotations.as_ref().expect("whole-call annotations");
    assert_eq!(annotations.read_only_hint, Some(false));
    assert_eq!(annotations.destructive_hint, Some(true));
    assert_eq!(annotations.idempotent_hint, Some(false));
    assert_eq!(annotations.open_world_hint, Some(true));
}

#[tokio::test]
async fn read_batch_rejects_more_than_sixteen_operations() {
    let tools = TmuxTools::builder(libtmux::tokio::Server::new().expect("server config"))
        .selection(selection("inspect"))
        .build();
    let wire = Wire::connect(tools).await;
    let operations: Vec<_> = (0..17)
        .map(|_| json!({"tool": "list_sessions", "arguments": {}}))
        .collect();

    let arguments = json!({"operations": operations, "on_error": "stop"});
    let request = CallToolRequestParams::new("call_read_tools_batch")
        .with_arguments(arguments.as_object().cloned().expect("object arguments"));
    let result = wire
        .client
        .call_tool(request)
        .await
        .expect("too many operations is a tool result, not a protocol error");

    assert_eq!(result.is_error, Some(true), "{result:?}");
    let text = result.content.first().and_then(|block| block.as_text());
    assert!(
        text.is_some_and(|text| text.text.contains("1 through 16")),
        "{result:?}"
    );
    wire.shutdown().await;
}

#[tokio::test]
async fn send_keys_batch_rejects_more_than_sixty_four_operations() {
    let tools = TmuxTools::builder(libtmux::tokio::Server::new().expect("server config"))
        .selection(selection("execute"))
        .build();
    let wire = Wire::connect(tools).await;
    let operations: Vec<_> = (0..65)
        .map(|_| json!({"pane": "%0", "text": "x"}))
        .collect();

    let arguments = json!({"operations": operations, "on_error": "stop"});
    let request = CallToolRequestParams::new("send_keys_batch")
        .with_arguments(arguments.as_object().cloned().expect("object arguments"));
    let result = wire
        .client
        .call_tool(request)
        .await
        .expect("too many operations is a tool result, not a protocol error");

    assert_eq!(result.is_error, Some(true), "{result:?}");
    let text = result.content.first().and_then(|block| block.as_text());
    assert!(
        text.is_some_and(|text| text.text.contains("1 through 64")),
        "{result:?}"
    );
    wire.shutdown().await;
}

#[tokio::test]
async fn read_batch_reports_a_nested_business_refusal_as_a_failed_result() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let tools = TmuxTools::builder(guard.server().clone())
        .selection(selection("inspect"))
        .build();
    let wire = Wire::connect(tools).await;

    let response = wire
        .call(
            "call_read_tools_batch",
            json!({
                "operations": [{
                    "tool": "get_pane_info",
                    "arguments": {"pane": "%999999"}
                }],
                "on_error": "stop"
            }),
        )
        .await;
    let structured = response
        .structured_content
        .expect("batch has structured content");
    let item = &structured["results"][0];

    // A nested tool's own tmux-level refusal is not a JSON-RPC protocol
    // fault: it comes back as a failed nested `CallToolResult`, in
    // `result`, and `error` stays unset for it.
    assert_eq!(item["success"], false, "{item}");
    assert!(item["error"].is_null(), "{item}");
    let nested = &item["result"];
    assert_eq!(nested["isError"], true, "{nested}");
    let text = nested["content"][0]["text"]
        .as_str()
        .expect("nested content is text");
    let detail: Value = serde_json::from_str(text).expect("nested body is JSON");
    assert_eq!(detail["message"], "no pane %999999", "{detail}");
    assert_eq!(detail["data"]["kind"], "object_gone", "{detail}");
    assert_eq!(detail["data"]["retryable"], false, "{detail}");
    assert_eq!(detail["data"]["stale"], true, "{detail}");

    wire.shutdown().await;
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn read_batch_preserves_a_nested_protocol_error() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let tools = TmuxTools::builder(guard.server().clone())
        .selection(selection("inspect"))
        .build();
    let wire = Wire::connect(tools).await;

    // A nested tool that is not on this batch operation's own allow list is
    // rejected before the nested router is asked at all -- a protocol-shaped
    // fault about the batch request itself, not about anything tmux did, so
    // it stays in `error` rather than `result`.
    let response = wire
        .call(
            "call_read_tools_batch",
            json!({
                "operations": [{
                    "tool": "kill_pane",
                    "arguments": {"pane": "%0"}
                }],
                "on_error": "stop"
            }),
        )
        .await;
    let structured = response
        .structured_content
        .expect("batch has structured content");
    let item = &structured["results"][0];

    assert_eq!(item["success"], false, "{item}");
    assert!(item["result"].is_null(), "{item}");
    let error = &item["error"];
    assert_eq!(error["code"], -32602, "{error}");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.contains("kill_pane")),
        "{error}"
    );

    wire.shutdown().await;
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn withheld_tools_are_neither_listed_nor_callable() {
    let tools = TmuxTools::builder(libtmux::tokio::Server::new().expect("server config"))
        .selection(selection("inspect"))
        .build();
    let wire = Wire::connect(tools).await;
    let names: BTreeSet<_> = wire
        .client
        .list_all_tools()
        .await
        .expect("tools list")
        .into_iter()
        .map(|tool| tool.name.into_owned())
        .collect();

    assert_eq!(names.len(), 19);
    assert!(!names.contains("kill_session"));
    wire.client
        .call_tool(
            CallToolRequestParams::new("kill_session")
                .with_arguments(json!({"session": "$1"}).as_object().cloned().unwrap()),
        )
        .await
        .expect_err("withheld route");
    wire.shutdown().await;
}

#[tokio::test]
async fn capabilities_resource_reports_the_effective_surface() {
    let tools = TmuxTools::builder(libtmux::tokio::Server::new().expect("server config"))
        .selection(
            Selection::parse(Some("inspect"), None, Some("capture_pane")).expect("selection"),
        )
        .build();
    let typed = serde_json::to_value(tools.capability_report()).expect("typed capability report");
    let wire = Wire::connect(tools).await;
    let resource = wire
        .client
        .read_resource(ReadResourceRequestParams::new("tmux://capabilities"))
        .await
        .expect("capabilities resource");
    let ResourceContents::TextResourceContents { text, .. } = &resource.contents[0] else {
        panic!("capabilities must be text")
    };
    let report: Value = serde_json::from_str(text).expect("JSON report");
    assert_eq!(report, typed, "Rust and MCP expose the same frozen report");
    let listed = wire.client.list_all_tools().await.expect("tools list");
    let names: BTreeSet<_> = report["tools"]
        .as_array()
        .expect("tool rows")
        .iter()
        .map(|row| row["name"].as_str().expect("tool name"))
        .collect();
    let nested: BTreeSet<_> = report["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "call_read_tools_batch")
        .expect("batch row")["nestedAuthority"]
        .as_array()
        .expect("nested authority")
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();

    assert!(!names.contains("capture_pane"));
    assert!(!nested.contains("capture_pane"));
    for tool in &listed {
        let row = report["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == tool.name.as_ref())
            .unwrap_or_else(|| panic!("{} report row", tool.name));
        let metadata = tool
            .meta
            .as_ref()
            .and_then(|meta| meta.0.get("com.git-pull.libtmux-mcp/capability"))
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{} capability metadata", tool.name));
        // `_meta` carries only what the tool itself does not.
        let on_the_tool = [
            "name",
            "title",
            "description",
            "annotations",
            "inputSchema",
            "outputSchema",
        ];
        for (key, value) in metadata {
            assert!(
                !on_the_tool.contains(&key.as_str()),
                "{} repeats {key}",
                tool.name
            );
            assert_eq!(&row[key], value, "{} metadata/report {key}", tool.name);
        }
        let mut hints = serde_json::to_value(tool.annotations.as_ref().expect("hints")).unwrap();
        hints.as_object_mut().unwrap().remove("title");
        assert_eq!(row["annotations"], hints, "{} annotations", tool.name);
        assert_eq!(
            row["annotations"],
            json!({
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true,
            }),
            "{} whole-call annotations",
            tool.name,
        );
        // The description and schemas are the tool's; the client already has
        // them from `tools/list`, and the report does not send them twice.
        for repeated in ["description", "inputSchema", "outputSchema"] {
            assert!(
                row.get(repeated).is_none(),
                "{} repeats {repeated}",
                tool.name
            );
        }
    }
    assert_eq!(report["schemaVersion"], 2);
    assert_eq!(report["minimumTmuxVersion"], "3.3a");
    assert!(
        text.len() < 32 * 1024,
        "the report grew to {} bytes; it is read to learn the socket",
        text.len()
    );
    wire.shutdown().await;
}

#[tokio::test]
async fn aggregate_only_selection_dispatches_hidden_native_routes() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    guard
        .server()
        .new_session("nested-only")
        .await
        .expect("session");
    let selected = Selection::parse(Some(""), Some("call_read_tools_batch"), None)
        .expect("aggregate-only selection");
    let tools = TmuxTools::builder(guard.server().clone())
        .selection(selected)
        .build();
    let wire = Wire::connect(tools).await;
    let names: Vec<_> = wire
        .client
        .list_all_tools()
        .await
        .expect("tools list")
        .into_iter()
        .map(|tool| tool.name.into_owned())
        .collect();
    assert_eq!(names, ["call_read_tools_batch"]);

    let response = wire
        .call(
            "call_read_tools_batch",
            json!({
                "operations": [{"tool": "list_sessions", "arguments": {}}],
                "on_error": "stop"
            }),
        )
        .await;
    let nested = &response
        .structured_content
        .expect("batch structured result")["results"][0];
    assert_eq!(nested["success"], true, "{nested}");
    assert_eq!(
        nested["result"]["structuredContent"]["sessions"][0]["name"], "nested-only",
        "{nested}",
    );
    wire.client
        .call_tool(CallToolRequestParams::new("list_sessions"))
        .await
        .expect_err("hidden child is not directly callable");

    wire.shutdown().await;
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn capability_report_uses_the_common_socket_and_boundary_shape() {
    let server = libtmux::tokio::Server::builder()
        .socket_name("libtmux-mcp")
        .build()
        .expect("server config");
    let tools = TmuxTools::builder(server)
        .selection(selection("inspect"))
        .socket_provenance(SocketProvenance::DedicatedMinimal)
        .build();
    let wire = Wire::connect(tools).await;
    let resource = wire
        .client
        .read_resource(ReadResourceRequestParams::new("tmux://capabilities"))
        .await
        .expect("capabilities resource");
    let ResourceContents::TextResourceContents { text, .. } = &resource.contents[0] else {
        panic!("capabilities must be text")
    };
    let report: Value = serde_json::from_str(text).expect("JSON report");

    assert_eq!(report["hostCommandTools"], 0);
    assert_eq!(
        report["toolFilteringBoundary"],
        "interface-shaping-not-authorization"
    );
    assert_eq!(report["executionAuthority"], "tmux-user");
    assert_eq!(report["operatingSystemBoundary"], "none");
    assert_eq!(report["boundary"]["oneSocketPerProcess"], true);
    assert_eq!(report["boundary"]["perCallSocketSelection"], false);
    assert_eq!(report["boundary"]["hostCommandExecution"], false);
    assert_eq!(report["boundary"]["dynamicResources"], false);
    assert_eq!(report["toolCount"], 19);
    assert_eq!(report["toolsets"], json!(["inspect"]));
    assert_eq!(report["socket"]["selector"], "name:libtmux-mcp");
    assert_eq!(report["socket"]["selectionProvenance"], "default-dedicated");
    assert_eq!(report["socket"]["serverState"], "created");
    assert_eq!(report["socket"]["configurationProvenance"], "minimal");
    assert_eq!(report["socket"]["namespaceBoundary"], "tmux-objects-only");
    assert_eq!(report["connection"]["socketSelector"], "name:libtmux-mcp");
    assert_eq!(
        report["connection"]["socketProvenance"],
        "default-dedicated"
    );
    assert_eq!(report["connection"]["serverState"], "created");
    assert_eq!(report["connection"]["configurationProvenance"], "minimal");
    for row in report["tools"].as_array().expect("tool rows") {
        assert_eq!(
            row["annotations"],
            json!({
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true,
            }),
            "initially minimal configuration does not constrain later tmux behaviour",
        );
    }
    assert!(report["connection"]["resolvedSocketPath"].is_string());
    assert!(
        report["connection"]["attachCommand"]
            .as_str()
            .is_some_and(|command| command.contains(" -N -S ") && command.ends_with(" attach"))
    );
    wire.shutdown().await;
}

#[tokio::test]
async fn commandless_creation_runs_the_configured_process() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let tools = TmuxTools::builder(guard.server().clone())
        .selection(selection("inspect,execute,teardown"))
        .caller(None)
        .build();
    let wire = Wire::connect(tools).await;

    let created = wire.call("create_session", json!({"name": "wire"})).await;
    assert_ne!(created.is_error, Some(true));
    let listed = wire.call("list_sessions", json!({})).await;
    assert_ne!(listed.is_error, Some(true));
    let rendered = serde_json::to_string(&listed.structured_content).expect("JSON answer");
    assert!(rendered.contains("wire"), "{rendered}");

    wire.shutdown().await;
    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// A tmux-level refusal is `isError` tool content, not a JSON-RPC error:
/// the model can read it and decide what to do next, and a client
/// that does not surface protocol errors to the model still sees it.
#[tokio::test]
async fn a_tmux_refusal_is_an_is_error_result_not_a_protocol_error() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let tools = TmuxTools::builder(guard.server().clone())
        .selection(selection("inspect"))
        .build();
    let wire = Wire::connect(tools).await;

    let request = CallToolRequestParams::new("get_pane_info").with_arguments(
        json!({"pane": "%999999"})
            .as_object()
            .cloned()
            .expect("object arguments"),
    );
    let result = wire
        .client
        .call_tool(request)
        .await
        .expect("a tmux refusal is a tool result, not a protocol error");

    assert_eq!(result.is_error, Some(true), "{result:?}");
    let text = result
        .content
        .first()
        .and_then(|block| block.as_text())
        .expect("isError content is text");
    let detail: Value = serde_json::from_str(&text.text).expect("content body is JSON");
    assert_eq!(detail["data"]["kind"], "object_gone", "{detail}");

    wire.shutdown().await;
    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// A request the framework cannot route at all is still a JSON-RPC
/// protocol error, because no tool body ever ran to produce content for
/// the model to read.
#[tokio::test]
async fn an_unknown_tool_is_still_a_protocol_error() {
    let tools = TmuxTools::builder(libtmux::tokio::Server::new().expect("server config"))
        .selection(selection("inspect"))
        .build();
    let wire = Wire::connect(tools).await;

    let request = CallToolRequestParams::new("this_tool_does_not_exist");
    wire.client
        .call_tool(request)
        .await
        .expect_err("an unknown tool name cannot become a tool result");

    wire.shutdown().await;
}

#[tokio::test]
async fn instructions_recommend_only_tools_the_client_can_call_directly() {
    let server = libtmux::tokio::Server::new().unwrap();
    let all = TmuxTools::builder(server.clone())
        .selection(selection("inspect,manage,execute,teardown"))
        .build()
        .offered();
    let names: BTreeSet<_> = all.iter().map(|tool| tool.name.as_ref()).collect();
    for (toolsets, include, exclude, expected) in [
        ("inspect", None, None, "wait_for_text"),
        ("manage", None, None, "wait_for_channel"),
        ("execute", None, None, "run_shell_command"),
        ("", Some("list_sessions"), None, "list_sessions"),
        (
            "",
            Some("call_read_tools_batch"),
            None,
            "call_read_tools_batch",
        ),
        (
            "inspect",
            Some("run_shell_command"),
            Some("wait_for_text"),
            "run_shell_command",
        ),
        ("", None, None, "No tools"),
    ] {
        let selected = Selection::parse(Some(toolsets), include, exclude).unwrap();
        let wire = Wire::connect(
            TmuxTools::builder(server.clone())
                .selection(selected)
                .build(),
        )
        .await;
        let peer = wire.client.peer_info().unwrap();
        let instructions = peer.instructions.as_deref().unwrap();
        let listed = wire.client.list_all_tools().await.unwrap();
        let direct: BTreeSet<_> = listed.iter().map(|tool| tool.name.as_ref()).collect();
        for word in instructions.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            if names.contains(word) {
                assert!(direct.contains(word), "{toolsets:?} recommends {word}");
            }
        }
        assert!(instructions.contains(expected), "{instructions}");
        assert!(instructions.contains("tmux://capabilities"));
        if toolsets.is_empty() {
            assert!(!instructions.contains("Waits default"));
        }
        wire.shutdown().await;
    }
}

/// What an agent reads at connect time is reviewed as text, not assembled
/// out of sight: a change to it shows up as a diff of the snapshot. Set
/// `TMUX_MCP_BLESS=1` to rewrite the snapshot after a deliberate change.
#[test]
fn the_instructions_match_their_reviewed_snapshot() {
    use rmcp::ServerHandler as _;
    let tools = TmuxTools::builder(libtmux::tokio::Server::new().expect("server config"))
        .caller(None)
        .build();
    let instructions = tools.get_info().instructions.expect("instructions");
    let snapshot =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/instructions.txt");
    if std::env::var_os("TMUX_MCP_BLESS").is_some() {
        std::fs::write(&snapshot, &instructions).expect("snapshot is written");
    }
    let expected = std::fs::read_to_string(&snapshot).expect("snapshot is readable");
    assert_eq!(
        instructions, expected,
        "rerun with TMUX_MCP_BLESS=1 after a deliberate change"
    );
}

#[tokio::test]
async fn daemon_capability_tool_reports_a_cold_endpoint_without_starting_a_daemon() {
    let directory = fixture::directory().expect("an owned fixture directory");
    let socket = directory.path().join("s");
    let cold = libtmux::tokio::Server::builder()
        .socket_path(&socket)
        .build()
        .expect("a cold endpoint");
    let wire = Wire::connect(
        TmuxTools::builder(cold.clone())
            .selection(selection("inspect"))
            .build(),
    )
    .await;
    let response = wire.call("get_tmux_capabilities", json!({})).await;
    let structured = response.structured_content.expect("the cold report");
    assert!(structured["daemon_version"].is_null());
    assert_eq!(structured["capabilities"], json!([]));
    assert_eq!(structured["workarounds"], json!([]));
    assert!(!socket.exists(), "the MCP read cannot start a daemon");
    wire.shutdown().await;
    cold.shutdown().await.expect("the cold client closes");
}

#[tokio::test]
async fn daemon_capability_tool_projects_core_decisions_in_text_and_structured_content() {
    let mut builder = TestServer::builder();
    if let Some(binary) = std::env::var_os("LIBTMUX_TEST_MINIMUM_TMUX") {
        builder = builder.tmux_executable(binary);
    }
    let guard = builder.start().await.expect("an owned daemon");
    let server = libtmux::tokio::Server::builder()
        .socket_path(guard.socket_path())
        .build()
        .expect("the configured client");
    let expected = server
        .daemon_capabilities()
        .await
        .expect("core discovery")
        .expect("a live daemon");
    let tools = TmuxTools::builder(server.clone())
        .selection(selection("inspect"))
        .build();
    let wire = Wire::connect(tools).await;
    let frozen_before = wire
        .client
        .read_resource(ReadResourceRequestParams::new("tmux://capabilities"))
        .await
        .expect("the initial frozen tool report");
    let ResourceContents::TextResourceContents { text, .. } = &frozen_before.contents[0] else {
        panic!("the policy report must be text");
    };
    let frozen_before: Value = serde_json::from_str(text).expect("policy JSON");
    let response = wire.call("get_tmux_capabilities", json!({})).await;
    assert_ne!(response.is_error, Some(true), "{response:?}");
    let text = response
        .content
        .first()
        .and_then(|content| content.as_text())
        .expect("JSON text");
    let text: Value = serde_json::from_str(&text.text).expect("a JSON report");
    let structured = response.structured_content.expect("structured content");
    assert_eq!(text, structured);
    assert_eq!(structured["daemon_version"], expected.tmux_version().raw());
    for feature in expected.features() {
        let definition = feature.definition();
        let actual = structured["capabilities"]
            .as_array()
            .expect("feature rows")
            .iter()
            .find(|row| row["id"] == definition.id())
            .expect("every core feature");
        assert_eq!(
            actual["support"],
            feature.support().as_str(),
            "{}",
            definition.id()
        );
        assert_eq!(actual["since"], definition.since().to_string());
        assert_eq!(actual["handling"], definition.handling().as_str());
    }
    for workaround in expected.workarounds() {
        let definition = workaround.definition();
        let actual = structured["workarounds"]
            .as_array()
            .expect("workaround rows")
            .iter()
            .find(|row| row["id"] == definition.id())
            .expect("every core workaround");
        assert_eq!(actual["active"], workaround.active(), "{}", definition.id());
    }
    let batch = wire
        .call(
            "call_read_tools_batch",
            json!({
                "operations": [{"tool": "get_tmux_capabilities", "arguments": {}}],
                "on_error": "stop"
            }),
        )
        .await;
    let batch = batch
        .structured_content
        .expect("the batched discovery report");
    assert_eq!(batch["results"][0]["success"], true);
    assert_eq!(
        batch["results"][0]["result"]["structuredContent"],
        structured
    );
    let frozen = wire
        .client
        .read_resource(ReadResourceRequestParams::new("tmux://capabilities"))
        .await
        .expect("the frozen tool report");
    let ResourceContents::TextResourceContents { text, .. } = &frozen.contents[0] else {
        panic!("the policy report must be text");
    };
    assert_eq!(
        serde_json::from_str::<Value>(text).expect("policy JSON"),
        frozen_before
    );
    wire.shutdown().await;
    server.shutdown().await.expect("configured client closes");
    guard.shutdown().await.expect("the fixture closes");
}
