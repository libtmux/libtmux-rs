<!-- libtmux-logo -->
<div align="center">
  <picture>
    <source srcset="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/tmux-mcp/assets/logo.svg" type="image/svg+xml">
    <img src="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/tmux-mcp/assets/logo.png" width="128" height="128" alt="libtmux for Rust MCP">
  </picture>
</div>
<!-- /libtmux-logo -->

<div align="center">

# tmux-mcp

A [Model Context Protocol](https://modelcontextprotocol.io) server for
[tmux](https://github.com/tmux/tmux), built on
[libtmux](https://docs.rs/libtmux).

[![tmux-mcp](https://img.shields.io/crates/v/tmux-mcp.svg?label=tmux-mcp)](https://crates.io/crates/tmux-mcp)
[![libtmux.org](https://img.shields.io/badge/docs-libtmux.org-0b7285)](https://libtmux.org/en/rs/latest/mcp/)

</div>

An agent can [find a pane][search_panes], [run a command][run_shell_command]
and read its exit status, or [wait for text][wait_for_text] from a running
program. For a single `tmux send-keys`, shelling out is shorter.

> Before `1.0.0`, breaking changes land only on minor releases (`0.x.0`);
> patch releases (`0.x.N`) stay backwards-compatible within the same minor
> series. The changelog marks each break.

**Contents** — [Quick start](#quick-start) ·
[Connect another client](#connect-another-client) ·
[Choose which tmux it drives](#choose-which-tmux-it-drives) ·
[Run work and wait for it](#run-work-and-wait-for-it) ·
[The tools](#the-tools) ·
[Limiting what a client can do](#limiting-what-a-client-can-do) ·
[What comes back](#what-comes-back) · [Settings](#settings) ·
[What it can reach](#what-it-can-reach) ·
[Using it from Rust](#using-it-from-rust) · [Packages](#packages) ·
[What it leaves out](#what-it-leaves-out) ·
[Support and status](#support-and-status) ·
[Documentation](#documentation)

## Quick start

The default is `LIBTMUX_TOOLSETS=inspect,manage,execute`. An agent can
[read panes][toolset-inspect], [change windows][toolset-manage] and
[send input and run commands][toolset-execute]. Choose a socket it may control.

For inspection tools alone, [set `LIBTMUX_TOOLSETS=inspect`](#passing-options-a-socket-or-a-toolset).
[tmux hooks and aliases](#what-it-can-reach) can still run commands.

You need tmux 3.3a or newer on `PATH`, and Rust 1.88 to build.

```console
$ cargo install tmux-mcp --locked
```

[`cargo binstall`](https://github.com/cargo-bins/cargo-binstall) fetches a
prebuilt binary for Linux or macOS instead, when the release carries one:

```console
$ cargo binstall tmux-mcp
```

Either puts a `tmux-mcp` binary on your path. A client starts it as a
subprocess and speaks MCP on its stdin and stdout. Check that the shell finds
it:

```console
$ tmux-mcp --version
```

### `claude mcp add`: tell Claude Code about it

```console
$ claude mcp add tmux -- tmux-mcp
```

Ask the client to read `tmux://capabilities` and report the socket and
enabled tools. Then ask which sessions are running.

## Connect another client

Every client starts the same command, `tmux-mcp`. [Connect an MCP
client][connect] on libtmux.org covers startup and shutdown.

### `codex mcp add`: Codex CLI

```console
$ codex mcp add tmux -- tmux-mcp
```

### `gemini mcp add`: Gemini CLI

Note the missing `--`: this command takes the server command as a positional
argument, so a `--` before it would be parsed as the end of the arguments and
nothing would be registered.

```console
$ gemini mcp add tmux tmux-mcp
```

### `grok mcp add`: Grok CLI

```console
$ grok mcp add tmux tmux-mcp
```

### `claude_desktop_config.json`: Claude Desktop

Add to `claude_desktop_config.json` — under `~/Library/Application
Support/Claude/` on macOS, `%APPDATA%\Claude\` on Windows:

```json
{
  "mcpServers": {
    "tmux": {
      "command": "tmux-mcp"
    }
  }
}
```

### `.cursor/mcp.json`: Cursor

Add to `.cursor/mcp.json` in a project, or `~/.cursor/mcp.json` for every
project:

```json
{
  "mcpServers": {
    "tmux": {
      "command": "tmux-mcp"
    }
  }
}
```

### `.vscode/mcp.json`: VS Code

```json
{
  "servers": {
    "tmux": {
      "type": "stdio",
      "command": "tmux-mcp"
    }
  }
}
```

### `~/.codeium/windsurf/mcp_config.json`: Windsurf

```json
{
  "mcpServers": {
    "tmux": {
      "command": "tmux-mcp"
    }
  }
}
```

### `~/.config/zed/settings.json`: Zed

Open it with `zed: open settings`:

```json
{
  "context_servers": {
    "tmux": {
      "command": {
        "path": "tmux-mcp",
        "args": []
      }
    }
  }
}
```

### `cline_mcp_settings.json`: Cline and Roo Code

Open the MCP Servers panel and choose Configure MCP Servers, which opens
`cline_mcp_settings.json`. Add:

```json
{
  "mcpServers": {
    "tmux": {
      "command": "tmux-mcp"
    }
  }
}
```

### `~/.config/goose/config.yaml`: Goose

```yaml
extensions:
  tmux:
    enabled: true
    type: stdio
    cmd: tmux-mcp
    args: []
```

### `~/.config/opencode/opencode.json`: opencode

Note that `command` is an array here, and that the table is `mcp` rather than
`mcpServers`:

```json
{
  "mcp": {
    "tmux": {
      "type": "local",
      "command": ["tmux-mcp"]
    }
  }
}
```

### `~/.gemini/config/mcp_config.json`: Antigravity

```json
{
  "mcpServers": {
    "tmux": {
      "command": "tmux-mcp"
    }
  }
}
```

### JetBrains AI Assistant: a stdio server

Settings → Tools → AI Assistant → Model Context Protocol → Add, then choose a
stdio server with command `tmux-mcp`.

### Passing options: a socket or a toolset

A socket or a toolset goes where the client keeps a command's arguments and
environment. Claude Code takes both on the command line. This offers the read
tools only, on the tmux socket named `work`:

```console
$ claude mcp add tmux \
    --env LIBTMUX_TOOLSETS=inspect \
    -- tmux-mcp --socket-name work
```

A JSON client takes the same two settings as `args` and `env`:

```json
{
  "mcpServers": {
    "tmux": {
      "command": "tmux-mcp",
      "args": ["--socket-name", "work"],
      "env": { "LIBTMUX_TOOLSETS": "inspect" }
    }
  }
}
```

### Anything else: the command and no arguments

Any client that runs a stdio MCP server takes the command `tmux-mcp` and no
arguments. That passes tmux no socket, so tmux picks the server: the one `TMUX`
names inside tmux, else its default socket.

## Choose which tmux it drives

The choice is made once, when the server starts, and no tool call can change
it. [Settings](#settings) lists every flag and variable, and
[the contract][contract-server] has the precedence rules.

### [`--socket-name`][guide-existing-server]: pick a socket by name

With no flag and neither `LIBTMUX_SOCKET_PATH` nor `LIBTMUX_SOCKET` set, tmux
picks the server, as above. To work with a tmux server on another socket, name
it:

```console
$ tmux-mcp --socket-name work
```

`-L` is the short form.

### [`--socket`][guide-existing-server]: pick a socket by path

```console
$ tmux-mcp --socket /tmp/tmux-1000/work
```

`-S` is the short form.

- A socket name and a path are mutually exclusive as flags.
- [`LIBTMUX_SOCKET_PATH`][contract-server] and
  [`LIBTMUX_SOCKET`][contract-server] make the same choices from the
  environment, which is how a client's configuration sets them.
- A flag wins over both variables, and `LIBTMUX_SOCKET_PATH` wins over
  `LIBTMUX_SOCKET`, as tmux's `-S` does over `-L`.
- [`LIBTMUX_TMUX_CONFIG`][contract-server] names the tmux configuration for a
  daemon the server starts.

## Run work and wait for it

The server earns its keep once an agent has to wait, look, or avoid breaking
the terminal it works in.

### [`run_shell_command`][run_shell_command]: run a command and read its exit status

[`run_shell_command`][run_shell_command] sends the command, waits for it to
finish, and answers with its exit status and output:

> **You:** Run the API tests in the `api` session and tell me what broke.
>
> **Agent:** [`run_shell_command`][run_shell_command] in pane `%3` finished
> with exit status 1. Two failures, both in `test_auth.py` —
> `test_token_refresh` and `test_expired_session`. Want me to open them?

The agent waited for the command, read its real exit status, and got its
retained output without the prompt or command echo. Output is a bounded tail;
check `truncated` before treating it as complete.

[`examples/run_and_wait`][example-run-and-wait] needs tmux 3.7 or newer.
It creates a session on the [selected server](#choose-which-tmux-it-drives)
and removes that session when it finishes.

```console
$ cargo run --example run_and_wait
```

It runs `ls /no/such/path` and prints the nonzero exit status `ls` returned.
Reaching the deadline ends the waiting and leaves the pane command running, so
inspect the pane before sending more input.

### [`wait_for_text`][wait_for_text]: wait for what a pane prints

[`wait_for_text`][wait_for_text] watches the pane's output for a pattern, with
stop patterns for the failures you already know:

- **tmux 3.7 or newer** reads the output stream, so a line that scrolls past
  between looks is still seen.
- **Below 3.7** polls the visible screen, so a line that scrolls off between
  two reads is missed.

The same example starts a background job that prints `server is ready` a second
later, waits for that line, and prints `waited: Matched`.

### [`capture_since`][capture_since]: follow a pane across turns

[`capture_since`][capture_since] returns only what is new since the cursor it
gave you last time, and says `missed: true` if anything was dropped:

```console
$ cargo run --example follow
```

[`examples/follow`][example-follow] pushes 200 lines through a 24-row pane
between two calls. The second call returns all of them, and the example prints
`saw 200 of 200 lines, missed: false`.

### [`call_read_tools_batch`][call_read_tools_batch]: several reads in one call

One batch lists topology, snapshots a pane, and reads an option, keeping each
child's complete MCP envelope:

```json
{
  "operations": [
    {"tool": "list_sessions", "arguments": {}},
    {"tool": "snapshot_pane", "arguments": {"pane": "%3"}},
    {"tool": "show_option", "arguments": {"name": "status"}}
  ],
  "on_error": "continue"
}
```

Each result row keeps its own `content`, `structuredContent`, `_meta`, and
`isError`. A reply over the size cap is trimmed, and every trimmed row says so.
[The contract][contract-batches] gives the limits.

### Keep reads small

- **Finding where something is.** [`search_panes`][search_panes] matches
  across every pane at once and reports the pane and line. The listing tools
  read names and commands, and cannot see what a terminal is showing.
- **Asking about layout.** [`find_pane_by_position`][find_pane_by_position]
  finds the pane touching a named window corner.
  [`snapshot_pane`][snapshot_pane] adds geometry, cursor, and mode state to the
  visible content.
- **Reading tmux variables.**
  [`get_tmux_variables`][get_tmux_variables] takes validated variable names
  and builds the `#{variable}` references itself.

## The tools

Tools belong to toolsets, and an operator grants or withholds a toolset as a
whole. The [generated tool reference](TOOLS.md) lists every tool's routes and
capabilities, and the [tool pages][tools] publish it.

| Need | Start with |
|---|---|
| Inventory sessions, windows, or panes | [`list_sessions`][list_sessions], [`list_windows`][list_windows], [`list_panes`][list_panes] |
| Read terminal content or cursor and mode state | [`capture_pane`][capture_pane], [`snapshot_pane`][snapshot_pane] |
| Tail new output or wait for text | [`capture_since`][capture_since], [`wait_for_text`][wait_for_text], [`search_panes`][search_panes] |
| Batch multiple read queries in one MCP call | [`call_read_tools_batch`][call_read_tools_batch] |
| Run a command and read its exit status | [`run_shell_command`][run_shell_command] |
| Send interactive keystrokes or multi-line text | [`send_keys`][send_keys], [`paste_text`][paste_text] |
| Create or tear down sessions | [`create_session`][create_session], [`kill_session`][kill_session] |

| Toolset | Intent | Tools |
|---|---|---|
| [`inspect`][toolset-inspect] (19) | Read bounded tmux state and terminal output | [`call_read_tools_batch`][call_read_tools_batch], [`capture_pane`][capture_pane], [`capture_since`][capture_since], [`find_pane_by_position`][find_pane_by_position], [`get_pane_info`][get_pane_info], [`get_server_info`][get_server_info], [`get_session_info`][get_session_info], [`get_tmux_capabilities`][get_tmux_capabilities], [`get_tmux_variables`][get_tmux_variables], [`get_window_info`][get_window_info], [`list_panes`][list_panes], [`list_sessions`][list_sessions], [`list_windows`][list_windows], [`search_panes`][search_panes], [`show_environment`][show_environment], [`show_hooks`][show_hooks], [`show_option`][show_option], [`snapshot_pane`][snapshot_pane], [`wait_for_text`][wait_for_text] |
| [`manage`][toolset-manage] (13) | Change tmux objects without starting a process | [`move_window`][move_window], [`rename_session`][rename_session], [`rename_window`][rename_window], [`resize_pane`][resize_pane], [`resize_window`][resize_window], [`select_layout`][select_layout], [`select_pane`][select_pane], [`select_window`][select_window], [`set_mouse_enabled`][set_mouse_enabled], [`set_pane_title`][set_pane_title], [`signal_channel`][signal_channel], [`swap_pane`][swap_pane], [`wait_for_channel`][wait_for_channel] |
| [`execute`][toolset-execute] (9) | Start configured processes or drive pane programs | [`create_session`][create_session], [`create_window`][create_window], [`paste_text`][paste_text], [`respawn_pane`][respawn_pane], [`run_shell_command`][run_shell_command], [`send_keys`][send_keys], [`send_keys_batch`][send_keys_batch], [`set_synchronize_panes`][set_synchronize_panes], [`split_window`][split_window] |
| [`teardown`][toolset-teardown] (5) | Delete tmux state | [`clear_pane_scrollback`][clear_pane_scrollback], [`kill_pane`][kill_pane], [`kill_session`][kill_session], [`kill_window`][kill_window], [`set_history_limit`][set_history_limit] |

### [`select_window`][select_window]: choose a listed link

[`list_windows`][list_windows] returns one row per session link. Copy the row's
`link` object into [`select_window`][select_window] or
[`move_window`][move_window], including the observed daemon generation:

```json
{
  "link": {
    "session_id": "$1",
    "index": 2,
    "window_id": "@3",
    "generation": {"pid": 123, "started": 456}
  }
}
```

A `link_gone` error requires a fresh listing; another session may still hold
the window. A successful move returns the new placement in `link`.

### [`send_keys`][send_keys]: typing into panes

[`send_keys`][send_keys], [`send_keys_batch`][send_keys_batch],
[`paste_text`][paste_text] and [`run_shell_command`][run_shell_command] type
into panes, and what they type runs with your user's permissions. Before one
acts, the server looks at the panes the input would reach. A failed check
refuses the input and sends nothing.

- **Synchronized panes.** [`send_keys`][send_keys] and
  [`send_keys_batch`][send_keys_batch] also reach every other synchronized pane
  in the window. [`paste_text`][paste_text] reaches only the pane you name, and
  [`run_shell_command`][run_shell_command] refuses when input would reach more
  than one.
- **Panes it refuses.** A dead pane, one with input turned off or in a mode
  such as copy mode, one a person has attached on screen, one reserved by a
  running [`run_shell_command`][run_shell_command], and the pane the server
  runs in.
- **The shell.** [`run_shell_command`][run_shell_command] needs a pane running
  a trusted POSIX-compatible pane shell that the server recognises.
- **No lock.** The checks look; they do not lock. A person can attach, or a
  pane can change, between the check and the keystrokes.
- **No delivery receipt.** A reply lists the panes the input was meant for. It
  does not prove the input arrived.

[The contract][contract-pane-input] has the full checks, the reservation rules
of [`run_shell_command`][run_shell_command], and the batch limits.

## Limiting what a client can do

### [`LIBTMUX_TOOLSETS`]: choose the toolsets

It takes toolset names separated by commas, in any order, and replaces the
default. An empty string offers no toolsets. Empty tokens and unknown names stop
startup.

The default is `inspect`, `manage`, and `execute`, so select `teardown` by
name.

```console
$ LIBTMUX_TOOLSETS=inspect,execute tmux-mcp
```

### [`LIBTMUX_TOOLS`] and [`LIBTMUX_EXCLUDE_TOOLS`]: name exact tools

[`LIBTMUX_TOOLS`] adds named tools after toolset expansion.
[`LIBTMUX_EXCLUDE_TOOLS`] removes named tools last, including calls inside a
batch. The instructions in `initialize` recommend only direct calls available
in `tools/list`. Read `tmux://capabilities` for the full selection.

```console
$ LIBTMUX_TOOLSETS=inspect \
    LIBTMUX_TOOLS=send_keys \
    LIBTMUX_EXCLUDE_TOOLS=capture_pane \
    tmux-mcp
```

An unknown tool, an unknown toolset, or an empty item in any nonempty list
stops startup before tmux is opened, so a typo never widens the surface.

With an empty toolset list, naming
[`call_read_tools_batch`][call_read_tools_batch] offers only the batch. Its
input schema lists the reads you can request inside it. In this example,
`show_environment` is unavailable even inside the batch.

```console
$ LIBTMUX_TOOLSETS='' \
    LIBTMUX_TOOLS=call_read_tools_batch \
    LIBTMUX_EXCLUDE_TOOLS=show_environment \
    tmux-mcp
```

### [`examples/surface`][example-surface]: preview what a client would be offered

It prints a selection's tools, their descriptions, answer fields, and
capability records, without starting a tmux server. With no arguments it
prints the surface the default selection offers:

```console
$ cargo run --example surface
```

It takes the toolsets, the included tools, and the excluded tools as arguments.
This previews the aggregate-only selection above:

```console
$ cargo run --example surface -- '' call_read_tools_batch show_environment
```

### [`examples/refused`][example-refused]: what a client hears for a tool you left out

The example serves only `inspect`, calls [`send_keys`][send_keys] anyway, and
prints the refusal a client gets:

```console
$ cargo run --example refused
```

The refusal is a JSON-RPC invalid-params error. It names why the tool is
missing and the setting an operator would change to offer it.

### [`tmux://capabilities`]: what each tool says about itself

Each tool describes what it reaches and changes, under
`_meta["com.git-pull.libtmux-mcp/capability"]`. The server's one resource,
[`tmux://capabilities`], reports the same records beside the selected socket and
where that choice came from. [The contract][contract-resource] lists the
fields.

| URI | Holds |
|---|---|
| [`tmux://capabilities`] | The frozen effective tool surface, boundary, and connection provenance |

### [`get_tmux_capabilities`][get_tmux_capabilities]: choose an operation for the daemon

`get_tmux_capabilities` separately reports the existing daemon's version,
feature availability, fallbacks and exact-release workarounds. Call it before
choosing a version-dependent operation. Null `daemon_version` means no daemon
exists; errors and cancellation never become executable-version fallbacks.
Later operations still enforce their own admission.

Some tools need a newer tmux:

- **3.3a:** listing, capture, direct input, layout and channel tools.
- **3.4:** `paste_text`, for named-buffer cleanup.
- **3.7:** `capture_since` and `run_shell_command`. `wait_for_text` streams
  from 3.7 and polls the screen below it.

A tool the daemon cannot serve returns an `unsupported_version` refusal.

### Asking first: annotations

The server has no confirmation policy. A client decides whether to ask a
person before a call. Every tool's whole-call hints are `readOnlyHint: false`,
`destructiveHint: true`, `idempotentHint: false`, and `openWorldHint: true`.

Configured aliases, hooks and jobs can add effects even to inspect calls.
Capability records describe direct operations separately from these hints.

Selecting tools shapes what a client is offered, not the tmux user's authority.
[The contract][contract-asking] explains the whole-call annotations.

## What comes back

Every tool publishes an output schema and answers with structured content, so
an agent reads fields rather than parsing text:

```json
{"pane": "%3", "outcome": "completed", "exit_status": 0,
 "output": "ok", "bytes": 2, "truncated": false}
```

Here `printf ok` wrote two bytes. `bytes` counts the command's raw pane
output before trimming and text conversion. A silent command reports zero.

Every error carries the same three fields, so an agent decides what to do next
without reading prose:

```json
{"kind": "object_gone", "retryable": false, "stale": true}
```

- **`stale`** means the saved observation changed, so refresh the listing.
- **`retryable`** means the same call is safe to repeat unchanged.
- **`link_gone`** means the saved window placement was withdrawn or reindexed.
  **`object_gone`** means the window has no surviving link, and
  **`server_replaced`** means the reference names another daemon generation.
- **`partial_effect`** (a `kind`) means tmux accepted part of a multi-step call
  before a later step failed. Inspect the current state first.

## Settings

Flags choose the tmux server once, at startup. `tmux-mcp --help` prints them.

| Flag | Meaning |
|---|---|
| `-S`, `--socket <PATH>` | The tmux server on this socket path |
| `-L`, `--socket-name <NAME>` | The tmux server with this socket name |
| `-V`, `--version` | Print the version and exit |
| `-h`, `--help` | Print the flags and variables and exit |

The environment sets the rest. A flag wins over its variable.

| Variable | Does |
|---|---|
| [`LIBTMUX_TOOLSETS`] | Selects any unordered subset of the toolsets |
| [`LIBTMUX_TOOLS`] | Adds exact tool names after toolset expansion |
| [`LIBTMUX_EXCLUDE_TOOLS`] | Removes exact names after every inclusion |
| [`LIBTMUX_ENVIRONMENT_VALUES`] | Names the tmux environment variables whose values tools may return; none by default |
| [`LIBTMUX_SOCKET_PATH`][contract-server] | Socket path, as `-S`; ignored when `-S` or `-L` is given, and wins over [`LIBTMUX_SOCKET`][contract-server] |
| [`LIBTMUX_SOCKET`][contract-server] | Socket name, as `-L`; ignored when `-S` or `-L` is given |
| [`LIBTMUX_TMUX_CONFIG`][contract-server] | Absolute path of a tmux configuration for a daemon the server starts |

A malformed setting stops startup. The protocol runs on stdout, so anything
the binary prints for a person goes to stderr, where an MCP client collects it
as the server's log.

## What it can reach

One process is bound to one tmux socket, and no tool takes a socket argument.
That limits which tmux objects the tools can name; it does not confine
filesystem, network, credential or process access.

- **Check the server configuration.** A command alias can replace a tmux
  command. Hooks can run other commands even when a tool only reads state.
- **Input runs with your authority.** Execute tools type into panes, and the
  pane program runs what arrives.
- **Environment values stay home.** [`show_environment`][show_environment]
  lists names and whether each is set, and withholds the value.
  [`LIBTMUX_ENVIRONMENT_VALUES`] names, at startup, the variables whose values
  tools may return.
- **Pane output may be sensitive.** Output and tmux metadata can hold secrets
  or untrusted text, and hooks can hold executable configuration.

This lets the tools return the values of `TERM` and `LANG`, and no others:

```console
$ LIBTMUX_ENVIRONMENT_VALUES=TERM,LANG tmux-mcp
```

[The contract][contract-trust] covers the shell requirements of
[`run_shell_command`][run_shell_command] and what the server trusts.

## Using it from Rust

### [`TmuxTools`]: the tool surface as a type

The tool surface is a type, so a program can freeze a [`Selection`] in code,
serve it over a transport other than stdio, or call a tool directly. The
[API reference][api-reference] and [docs.rs][docs-rs] cover it, and
[`examples/readonly`][example-readonly] serves the `inspect` toolset:

```console
$ cargo run --example readonly
```

It speaks MCP on stdin and stdout, so talk to it from a client, or end it with
EOF.

### [`examples/budget`][example-budget]: measure what a client downloads

A client fetches every tool's schema at `tools/list`, which is the constraint
that decides whether a tool earns its place. The example measures it for three
selections, and names the tools that cost the most:

```console
$ cargo run --example budget
```

## Packages

### [`tmux-mcp`](https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-mcp): the server

This crate: the `tmux-mcp` command a client launches, and the library behind
it. [`TmuxTools`] is the tool surface, and [`Selection`] is the toolset
choice.

### [`libtmux`](https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux): the client under it

The async tmux client and object model that every tool calls, in
`libtmux::tokio`. [Its Tokio guide][libtmux-guide] covers filtering, waiting,
and control mode.

### [`tmux-workspace`](https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-workspace): sessions to inspect

Loads a tmuxp-style YAML workspace on a named socket, which an agent can then
read through `tmux-mcp -L` with the same socket name. [Its
README][workspace-agent] has the two commands.

## What it leaves out

- **Per-call socket selection.** One process serves one socket. Run one MCP
  process per socket, and ask [`get_server_info`][get_server_info] for the
  server a process is pinned to.
- **Host commands.** No public tool runs a caller-authored command on the host.
  Spawn tools start only the configured process.
- **A consent policy.** A client decides approval from each tool's
  [annotations](#asking-first-annotations).
- **Pane modes.** Copy mode and the other modes belong to the person attached.
  Read with [`capture_pane`][capture_pane], [`snapshot_pane`][snapshot_pane],
  [`search_panes`][search_panes], or [`capture_since`][capture_since].
- **Live resources.** [`tmux://capabilities`] is the only resource. Read tmux
  state through the inspect tools.
- **Background jobs, prompts, and idle heuristics.** The
  [migration table][migration] says what replaced each.

## Support and status

- **Versions.** Before `1.0.0`, breaking changes land on minor releases
  (`0.x.0`); patch releases (`0.x.N`) stay backwards-compatible within the same
  minor series.
- **tmux 3.3a or newer**, on `PATH`.
- **Rust 1.88 to build.** The libraries under it build on 1.85.
- **Linux, including WSL.** macOS is best-effort.
- **Windows.** Native Windows is unsupported because tmux is unavailable
  there.

## Documentation

| | |
|---|---|
| [Tool pages][tools] | Every tool's arguments and results, one page each |
| [Connect a client][connect] | Install, choose a socket, check the connection |
| [Tool selection][topic-tool-selection] | Toolsets, inclusions, exclusions |
| [API reference][api-reference] | The Rust API on libtmux.org |
| [docs.rs][docs-rs] | The Rust API as rustdoc |
| [`TOOLS.md`](TOOLS.md) | The generated tool reference |
| [`docs/contracts.md`][contracts] | What the server promises |
| [`docs/migration.md`][migration] | Moving from an earlier release |
| [`CHANGELOG.md`](CHANGELOG.md) | What each release of this crate changed; the [main changelog](https://github.com/libtmux/libtmux-rs/blob/master/CHANGELOG.md) holds what spans crates |
| [`examples/`][examples] | Runnable programs against a tmux of their own |

## Development

```console
$ cargo test -p tmux-mcp
```

The tests drive a real tmux on an isolated socket, so tmux must be on `$PATH`.

## Related

- [libtmux](https://docs.rs/libtmux) — the typed tmux client underneath
- [libtmux-mcp](https://github.com/tmux-python/libtmux-mcp) — the Python server
  this one learned its discoverability habits from

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT) at your option.

[tools]: https://libtmux.org/en/rs/latest/mcp/tools/
[connect]: https://libtmux.org/en/rs/latest/mcp/guides/connect-client/
[api-reference]: https://libtmux.org/en/rs/latest/mcp/reference/
[docs-rs]: https://docs.rs/tmux-mcp/latest/tmux_mcp/
[topic-tool-selection]: https://libtmux.org/en/rs/latest/mcp/topics/tool-selection/
[guide-existing-server]: https://libtmux.org/en/rs/latest/mcp/guides/connect-client/#connect-to-an-existing-server
[contracts]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/docs/contracts.md
[contract-pane-input]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/docs/contracts.md#pane-input
[contract-batches]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/docs/contracts.md#batches
[contract-resource]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/docs/contracts.md#the-capabilities-resource
[contract-asking]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/docs/contracts.md#asking-first
[contract-server]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/docs/contracts.md#choosing-a-server
[contract-trust]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/docs/contracts.md#trust-boundary
[migration]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/docs/migration.md
[examples]: https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-mcp/examples
[example-run-and-wait]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/examples/run_and_wait.rs
[example-follow]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/examples/follow.rs
[example-surface]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/examples/surface.rs
[example-refused]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/examples/refused.rs
[example-readonly]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/examples/readonly.rs
[example-budget]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/examples/budget.rs
[libtmux-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/tokio.md
[workspace-agent]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-workspace/README.md#let-an-agent-watch-it
[toolset-inspect]: https://libtmux.org/en/rs/latest/mcp/topics/tool-selection/#toolsets-inspect
[toolset-manage]: https://libtmux.org/en/rs/latest/mcp/topics/tool-selection/#toolsets-manage
[toolset-execute]: https://libtmux.org/en/rs/latest/mcp/topics/tool-selection/#toolsets-execute
[toolset-teardown]: https://libtmux.org/en/rs/latest/mcp/topics/tool-selection/#toolsets-teardown
[call_read_tools_batch]: https://libtmux.org/en/rs/latest/mcp/tools/call_read_tools_batch/
[capture_pane]: https://libtmux.org/en/rs/latest/mcp/tools/capture_pane/
[capture_since]: https://libtmux.org/en/rs/latest/mcp/tools/capture_since/
[clear_pane_scrollback]: https://libtmux.org/en/rs/latest/mcp/tools/clear_pane_scrollback/
[create_session]: https://libtmux.org/en/rs/latest/mcp/tools/create_session/
[create_window]: https://libtmux.org/en/rs/latest/mcp/tools/create_window/
[find_pane_by_position]: https://libtmux.org/en/rs/latest/mcp/tools/find_pane_by_position/
[get_pane_info]: https://libtmux.org/en/rs/latest/mcp/tools/get_pane_info/
[get_server_info]: https://libtmux.org/en/rs/latest/mcp/tools/get_server_info/
[get_tmux_capabilities]: https://libtmux.org/en/rs/latest/mcp/tools/get_tmux_capabilities/
[get_session_info]: https://libtmux.org/en/rs/latest/mcp/tools/get_session_info/
[get_tmux_variables]: https://libtmux.org/en/rs/latest/mcp/tools/get_tmux_variables/
[get_window_info]: https://libtmux.org/en/rs/latest/mcp/tools/get_window_info/
[kill_pane]: https://libtmux.org/en/rs/latest/mcp/tools/kill_pane/
[kill_session]: https://libtmux.org/en/rs/latest/mcp/tools/kill_session/
[kill_window]: https://libtmux.org/en/rs/latest/mcp/tools/kill_window/
[list_panes]: https://libtmux.org/en/rs/latest/mcp/tools/list_panes/
[list_sessions]: https://libtmux.org/en/rs/latest/mcp/tools/list_sessions/
[list_windows]: https://libtmux.org/en/rs/latest/mcp/tools/list_windows/
[move_window]: https://libtmux.org/en/rs/latest/mcp/tools/move_window/
[paste_text]: https://libtmux.org/en/rs/latest/mcp/tools/paste_text/
[rename_session]: https://libtmux.org/en/rs/latest/mcp/tools/rename_session/
[rename_window]: https://libtmux.org/en/rs/latest/mcp/tools/rename_window/
[resize_pane]: https://libtmux.org/en/rs/latest/mcp/tools/resize_pane/
[resize_window]: https://libtmux.org/en/rs/latest/mcp/tools/resize_window/
[respawn_pane]: https://libtmux.org/en/rs/latest/mcp/tools/respawn_pane/
[run_shell_command]: https://libtmux.org/en/rs/latest/mcp/tools/run_shell_command/
[search_panes]: https://libtmux.org/en/rs/latest/mcp/tools/search_panes/
[select_layout]: https://libtmux.org/en/rs/latest/mcp/tools/select_layout/
[select_pane]: https://libtmux.org/en/rs/latest/mcp/tools/select_pane/
[select_window]: https://libtmux.org/en/rs/latest/mcp/tools/select_window/
[send_keys]: https://libtmux.org/en/rs/latest/mcp/tools/send_keys/
[send_keys_batch]: https://libtmux.org/en/rs/latest/mcp/tools/send_keys_batch/
[set_history_limit]: https://libtmux.org/en/rs/latest/mcp/tools/set_history_limit/
[set_mouse_enabled]: https://libtmux.org/en/rs/latest/mcp/tools/set_mouse_enabled/
[set_pane_title]: https://libtmux.org/en/rs/latest/mcp/tools/set_pane_title/
[set_synchronize_panes]: https://libtmux.org/en/rs/latest/mcp/tools/set_synchronize_panes/
[show_environment]: https://libtmux.org/en/rs/latest/mcp/tools/show_environment/
[show_hooks]: https://libtmux.org/en/rs/latest/mcp/tools/show_hooks/
[show_option]: https://libtmux.org/en/rs/latest/mcp/tools/show_option/
[signal_channel]: https://libtmux.org/en/rs/latest/mcp/tools/signal_channel/
[snapshot_pane]: https://libtmux.org/en/rs/latest/mcp/tools/snapshot_pane/
[split_window]: https://libtmux.org/en/rs/latest/mcp/tools/split_window/
[swap_pane]: https://libtmux.org/en/rs/latest/mcp/tools/swap_pane/
[wait_for_channel]: https://libtmux.org/en/rs/latest/mcp/tools/wait_for_channel/
[wait_for_text]: https://libtmux.org/en/rs/latest/mcp/tools/wait_for_text/

[`tmux://capabilities`]: https://libtmux.org/en/rs/latest/mcp/reference/mcp-resources-capabilities/
[`LIBTMUX_TOOLSETS`]: https://libtmux.org/en/rs/latest/mcp/reference/mcp-policy-toolsets_env/
[`LIBTMUX_TOOLS`]: https://libtmux.org/en/rs/latest/mcp/reference/mcp-policy-tools_env/
[`LIBTMUX_EXCLUDE_TOOLS`]: https://libtmux.org/en/rs/latest/mcp/reference/mcp-policy-exclude_tools_env/
[`LIBTMUX_ENVIRONMENT_VALUES`]: https://libtmux.org/en/rs/latest/mcp/reference/mcp-policy-environment_values_env/
[`Selection`]: https://libtmux.org/en/rs/latest/mcp/reference/mcp-policy-selection/
[`TmuxTools`]: https://libtmux.org/en/rs/latest/mcp/reference/mcp-src-tmuxtools/
