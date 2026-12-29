---
title: "Inspect a workspace through MCP"
description: "Connect the Rust MCP server to a session loaded by the Rust workspace CLI."
port: rs
product: workspace
sidebar:
  label: "Inspect through MCP"
  group: "Guides"
  order: 28
tableOfContents: true
---

Inspect the session you loaded with the Rust workspace CLI by pointing its MCP
server at the same tmux socket. The loaded windows and panes are ordinary tmux
objects; discovery returns their existing IDs.

Continue the [installation walkthrough](../installation/#load-and-inspect)
through its detached load, keeping that shell and `WORKSPACE_TMP` available.
Leave the `workspace-guide` session running.

<a id="build-the-mcp-server"></a>

## Install the MCP server

Use Rust 1.88 or newer. The command below uses the tested Rust 1.97.1
toolchain:

```console
$ cargo +1.97.1 install --locked tmux-mcp@0.4.8
```

Put Cargo's binary directory on your MCP client's `PATH`, or give the client
the executable's absolute path.

## Select the same socket

Configure an MCP client to launch the following command with the shown
environment. The client owns the process's standard input and output for
JSON-RPC messages.

```console
$ LIBTMUX_TOOLSETS=inspect tmux-mcp -S "$WORKSPACE_TMP/tmux.sock"
```

In a client's configuration file, use absolute executable or script paths and
expand `WORKSPACE_TMP` to its actual value. Configuration files do not perform
shell variable expansion.

For a workspace loaded with `-L NAME`, pass the same `-L NAME` to MCP. The MCP
server also accepts `LIBTMUX_SOCKET` for a name or `LIBTMUX_SOCKET_PATH` for a
path. Keep the same tmux executable on `PATH` for both processes.

## Inspect and wait

1. Discover tools with `tools/list` and read the `tmux://capabilities` resource.
   Confirm that its resolved endpoint matches the loaded socket.
2. Call [list_sessions][mcp-source], [list_windows][mcp-source] and
   [list_panes][mcp-source] without arguments. Select `workspace-guide` from the
   results and retain its session, window and pane IDs.
3. Select one returned pane ID for capture or a bounded text wait. Use the
   argument names below; discover the full schema before adding options.

| Tool | Arguments |
| --- | --- |
| [capture_pane][mcp-source] | `"pane"` |
| [wait_for_text][mcp-source] | `"pane"`, `"patterns"`, `"seconds"` in seconds |

Set `"seconds"` to `10` for a ten-second wait. A pending wait permits other
inspection calls on the same connection. To check that behavior, start a wait
for text absent from the pane, then request [list_panes][mcp-source] before its
deadline. Client cancellation uses `notifications/cancelled` with the
outstanding request ID; the connection remains usable for inspection.

[capture_pane][mcp-source] selects a pane through `"pane"`. Use
[snapshot_pane][mcp-source] when you need structured state and its optional
`"max_lines"` budget. These spellings differ from ports that use `"paneId"` or
`"pane_id"`.

If discovery does not show `workspace-guide`, compare the resolved socket in
capabilities with the CLI's `-S` path. A different socket selects a different
tmux server even when session names match.

## Close the connection

Close the MCP connection's standard input to stop the server and release pending
work. This separately loaded workspace remains running. When you finish the
walkthrough, remove only its session on the same socket:

```console
$ tmux \
    -S "$WORKSPACE_TMP/tmux.sock" \
    kill-session \
    -t '=workspace-guide'
```

The configuration remains in the temporary directory until you remove it.

The release's READMEs describe the [MCP server][mcp-source] and the
[workspace CLI][workspace-source].
[Connect an MCP client](../../../mcp/guides/connect-client/) covers socket and
tool selection. Use the tool schema from the executable you launch.

[workspace-source]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/tmux-workspace/README.md
[mcp-source]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/tmux-mcp/README.md
