---
title: Connect an MCP client
description: Install the Rust MCP server, choose its tmux socket, and inspect the tools your client can call.
port: rs
product: mcp
equivalence: mcp-client-setup
sidebar:
  group: Guides
  order: 10
---

`tmux-mcp` connects an MCP client to one tmux server. The client launches
the executable and exchanges JSON-RPC messages over stdin and stdout.
The launcher writes diagnostics to stderr.

Use Rust 1.88 or newer and tmux 3.3a or newer on Linux or macOS.
The command below uses the tested Rust 1.97.1 toolchain and installs the
published `tmux-mcp` 0.4.8 crate. Cargo's binary directory must be on the
path available to your MCP client.

## Install and connect

```console
$ cargo +1.97.1 install --locked tmux-mcp@0.4.8
```

Check that the installed command runs:

```console
$ tmux-mcp --version
```

Expected output:

```text
tmux-mcp 0.4.8
```

For a client that accepts `mcpServers`, add this entry to its configuration:

```json
{
  "mcpServers": {
    "tmux-rust": {
      "command": "tmux-mcp",
      "env": {
        "LIBTMUX_TOOLSETS": "inspect"
      }
    }
  }
}
```

Restart the connection after changing its environment. The server chooses
its socket and tools once at startup. Running `tmux-mcp` in a terminal
waits for protocol input; it does not open an interactive tmux client.

This configuration offers inspection tools. They read metadata and terminal
output, and include bounded observation through
[`wait_for_text`](../../tools/wait_for_text/). They do not send pane input
or create sessions. See [Tool selection](../../topics/tool-selection/)
to add those operations deliberately.

## Check the connection

Ask your client to list the available tools, then read
`tmux://capabilities`. Its connection fields identify the resolved socket,
whether a tmux server already existed, and what the launcher knows about its
configuration. Its effective tool list should match discovery.

Call [`list_sessions`](../../tools/list_sessions/) with this MCP
`tools/call` params object:

```json
{
  "name": "list_sessions",
  "arguments": {}
}
```

Use the returned IDs for subsequent calls. Connecting the MCP client
starts no tmux server and creates no session. When no server runs on the
selected socket, the call fails with the error kind `server_gone`.

Without a socket selector, the launcher passes tmux no socket, and tmux
uses the server named by `TMUX` inside a pane, or otherwise its default
socket. `LIBTMUX_TMUX_CONFIG` names the absolute path of a tmux
configuration file for a tmux server that starts on the selected socket.
A running tmux server keeps its configuration.

## Connect to an existing server

To work with a named tmux server, use the same name in the client entry:

```json
{
  "mcpServers": {
    "tmux-rust": {
      "command": "tmux-mcp",
      "args": ["--socket-name", "work"],
      "env": {
        "LIBTMUX_TOOLSETS": "inspect"
      }
    }
  }
}
```

The `work` tmux server must already exist for inspection calls to succeed.
Read the startup connection report to tell a missing server from a tmux
server with no sessions.

Use `--socket` with an absolute socket path instead when the server was
started with `tmux -S`. Do not combine the two socket flags.
`LIBTMUX_SOCKET` and `LIBTMUX_SOCKET_PATH` supply the corresponding
environment settings; an explicit command-line selector takes precedence.
When both variables are set, `LIBTMUX_SOCKET_PATH` wins.

Socket selection limits which tmux objects the process can address.
Commands sent to panes still run with the tmux user's filesystem,
network, and process access. Tool selection describes the callable
interface, not an operating-system permission boundary.

## Stop the connection

Closing the client's protocol input ends the MCP process. The launcher
stops no tmux server, including one a `create_session` call started, so
the selected tmux server and its sessions keep running. Inspect the selected
socket before stopping a tmux server manually.

## Diagnose startup failures

Read the client's server log for stderr. An unknown tool name, malformed
selection, both socket flags together, or an empty or relative
`LIBTMUX_TMUX_CONFIG` value stops startup. Correct the setting before
reconnecting.

If the executable cannot be found, configure the client with the installed
binary's absolute path. If a tool is missing, compare discovery with
`tmux://capabilities` and the [selection rules](../../topics/tool-selection/).
For a missing session or pane, list the objects again before choosing
another target.

[Launcher source](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/tmux-mcp/src/bin/tmux-mcp.rs)
defines socket selection and the startup checks.

