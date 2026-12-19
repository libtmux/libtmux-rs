<!-- libtmux-logo -->
<div align="center">
  <picture>
    <source srcset="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/tmux-workspace/assets/logo.svg" type="image/svg+xml">
    <img src="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/tmux-workspace/assets/logo.png" width="128" height="128" alt="libtmux for Rust workspace">
  </picture>
</div>
<!-- /libtmux-logo -->

<div align="center">

# tmux-workspace

Load tmux sessions from [tmuxp](https://tmuxp.git-pull.com/) workspace
files and save running sessions as YAML. The native loader runs without
Python. The Python shell, plugins and custom builders use tmuxp.

[![tmux-workspace](https://img.shields.io/crates/v/tmux-workspace.svg?label=tmux-workspace)](https://crates.io/crates/tmux-workspace)
[![libtmux.org](https://img.shields.io/badge/docs-libtmux.org-0b7285)](https://libtmux.org/en/rs/latest/workspace/)

</div>

[Load][cli-load] a session from a file, [freeze][cli-freeze] a running one
back into one, [import][cli-import] a tmuxinator or teamocil project, and
[search][cli-search] the workspaces you have. The same package is a
[library](#using-it-from-rust).

> Before `1.0.0`, breaking changes land only on minor releases (`0.x.0`);
> patch releases (`0.x.N`) stay backwards-compatible within the same minor
> series. The changelog marks each break.

**Contents** — [Quick start](#quick-start) ·
[Load sessions](#load-sessions) ·
[Save, convert, and import](#save-convert-and-import) ·
[Find workspaces](#find-workspaces) · [Shell setup](#shell-setup) ·
[Coming from tmuxp](#coming-from-tmuxp) · [Scripting](#scripting) ·
[Let an agent watch it](#let-an-agent-watch-it) ·
[Using it from Rust](#using-it-from-rust) · [Packages](#packages) ·
[What it leaves out](#what-it-leaves-out) ·
[Support and status](#support-and-status) · [Documentation](#documentation)

## Quick start

Install the command. It needs tmux 3.3a or newer on `PATH`, and Rust 1.85 to
build:

```console
$ cargo install tmux-workspace --locked
```

[`cargo binstall`](https://github.com/cargo-bins/cargo-binstall) fetches a
prebuilt binary for Linux or macOS when the release carries one, and builds
from source when it does not:

```console
$ cargo binstall tmux-workspace
```

Describe a session in `dev.yaml`:

```yaml
session_name: dev
windows:
  - window_name: editor
    layout: main-vertical
    panes:
      - vim
      - git status
  - window_name: monitor
    panes:
      - top
```

Then load it:

```console
$ tmux-workspace load ./dev.yaml
```

That builds the session and attaches to it. Run inside tmux, it asks whether
to switch to the new session, keep it in the background, or add its windows
to the session you are in.

## Load sessions

### [`tmux-workspace load`][cli-load]: build a workspace

[`load`][cli-load] builds a workspace, and attaches to it unless told not to.
Build the [`.tmuxp.yaml`] in a project directory:

```console
$ tmux-workspace load .
```

Keep workspaces in `~/.config/tmuxp/` and load them by name from anywhere:

```console
$ tmux-workspace load dev
```

See what one would build, with sessions, windows, panes, directories and
commands, without touching tmux or running its [`before_script`]:

```console
$ tmux-workspace load --dry-run dev
```

Load several, attaching to the last:

```console
$ tmux-workspace load api web
```

Build without attaching:

```console
$ tmux-workspace load -d dev
```

Build under a different session name:

```console
$ tmux-workspace load -s scratch dev
```

Add the windows to the session you are in:

```console
$ tmux-workspace load -a tools
```

Build on a separate tmux server, named or by socket path:

```console
$ tmux-workspace load -L work dev
```

## Save, convert, and import

### [`tmux-workspace freeze`][cli-freeze]: save a running session

```console
$ tmux-workspace freeze dev -o dev.yaml
```

Freezing recovers windows, panes, layouts and working directories. It cannot
recover the command someone typed to start a pane, only what the pane is
running now, so read the file before relying on it.

### [`tmux-workspace convert`][cli-convert]: change a file's format

It converts between YAML and JSON, shows the destination, and asks first:

```console
$ tmux-workspace convert dev.yaml
```

### [`tmux-workspace import`][cli-import]: bring in a tmuxinator or teamocil project

[`import tmuxinator`][cli-import-tmuxinator] and
[`import teamocil`][cli-import-teamocil] ask, then save the project where
[`load`][cli-load] finds it by name. Here that is `~/.config/tmuxp/api.yaml`,
so [`tmux-workspace load api`][cli-load] builds it next:

```console
$ tmux-workspace import tmuxinator api
```

```console
$ tmux-workspace import teamocil dev
```

### [`tmux-workspace edit`][cli-edit]: open a workspace in `$EDITOR`

```console
$ tmux-workspace edit dev
```

## Find workspaces

[`ls`][cli-ls] and [`search`][cli-search] read the same places [`load`][cli-load] does.

### [`tmux-workspace ls`][cli-ls]: list what it can find

It lists every workspace it can find, grouped by directory:

```console
$ tmux-workspace ls --tree
```

### [`tmux-workspace search`][cli-search]: find a workspace by what it holds

`window:`, `session:`, `pane:` and `path:` limit a pattern to one field:

```console
$ tmux-workspace search window:logs
```

## Shell setup

### [`tmux-workspace --generate`][cli-completion]: completions and the manual page

The binary generates both. For zsh, with `~/.zfunc` on `fpath`:

```console
$ tmux-workspace --generate zsh > ~/.zfunc/_tmux-workspace
```

```console
$ tmux-workspace --generate man > ~/.local/share/man/man1/tmux-workspace.1
```

bash, fish, PowerShell and elvish are in the
[command reference](docs/cli.md#generating-completions-and-the-manual). Every
command has examples under `--help`.

### [`tmux-workspace debug-info`][cli-debug-info]: attach this to a bug report

```console
$ tmux-workspace debug-info
```

## Coming from tmuxp

[`load`][cli-load] finds `.tmuxp.yaml` project files and workspaces in
`$TMUXP_CONFIGDIR`, `~/.config/tmuxp` and `~/.tmuxp`. It accepts `-d`, `-s`,
`-a`, `-L`, `-S`, `-f`, `-2` and `-y`. Check these details when porting a file.

- Include at least one window. Use `windows: [{}]` for one blank pane.
- Put a command mapping such as `{cmd: make}` under `shell_command`.
- The loader rejects unknown keys. Prefix custom fields with `x-` to keep
  them through [`convert`][cli-convert].
- A window that names no [`layout`] is tiled rather than stacked.
- A [`session_name`] containing `:` or `.` is refused: tmux reads those as
  window and pane separators.
- `$VAR` in a command is expanded by the pane's shell, with your value passed
  to it, rather than pasted into the command text: a value holding `;` stays
  a value.
- [`freeze`][cli-freeze] saves only where `-o` says, or prints with
  [`--json`].
- [`plugins`] and custom `workspace_builder`s run through tmuxp itself, so
  they need a tmuxp environment. Select it with [`TMUX_WORKSPACE_PYTHON`].

[The command reference](docs/cli.md) has the complete list, and its
[Python extensions](docs/cli.md#python-extensions) section names what that
environment must provide.

## Scripting

### [`--json` and `--ndjson`][output]: output a program can read

[`--json`] prints one JSON document, and [`--ndjson`] streams one event per
line as windows and panes are created. Use `-d` for either format unless
you append to the current session.

```console
$ tmux-workspace --ndjson load -d api web
```

A failure writes `{"schema_version":1,"code":"...","message":"..."}` to
stderr and exits 1, or 2 when the command line itself is wrong. The codes and
events are in the [command reference](docs/cli.md#machine-output).

## Let an agent watch it

The `inspect` toolset of [`tmux-mcp`](https://crates.io/crates/tmux-mcp) lets
an MCP client list sessions and capture panes from a workspace. Load on a
named server and point the MCP server at the same one:

```console
$ tmux-workspace load -d -L agents dev
```

```console
$ LIBTMUX_TOOLSETS=inspect tmux-mcp -L agents
```

Configure your MCP client to launch that second command. The workspace keeps
running after the client disconnects. The
[tmux-mcp README][mcp-guide] covers installing it and wiring clients.

## Using it from Rust

The library uses the Tokio client in `libtmux` and reads a document the way
the command does, tmuxp's way. The command reference lists
[where the two differ](docs/cli.md#where-the-command-and-the-library-differ).

Create a binary project and enter its directory.

```console
$ cargo new workspace-plan
$ cd workspace-plan
```

Add the library dependencies to `Cargo.toml`.

```toml
[dependencies]
tmux-workspace = { version = "0.4.8", default-features = false }
libtmux = { version = "0.4.8", default-features = false, features = ["tokio"] }
```

`default-features = false` leaves the command and its dependencies out.

### [`Workspace::from_yaml`]: read a workspace

It parses a document and records the keys it does not model in
[`unsupported_keys`]. [`WorkspaceBuilder::build`] turns the result into a
session, and [`freeze`] goes the other way.

### [`WorkspaceBuilder::plan`]: see the commands first

It previews what loading a workspace would send to tmux, and sends nothing:

```rust
use tmux_workspace::{Workspace, WorkspaceBuilder};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workspace = Workspace::from_yaml(
        "
session_name: dev
windows:
  - window_name: editor
    panes: [vim, htop]
",
    )?;

    // Building a handle starts nothing; `plan` is where the commands appear.
    let server = libtmux::tokio::Server::new()?;
    let plan = WorkspaceBuilder::new(&server).plan(&workspace);

    let commands: Vec<String> = plan
        .preview()
        .into_iter()
        .flatten()
        .map(|command| command.summary().to_string())
        .collect();

    assert!(commands[0].contains("new-session"));
    Ok(())
}
```

Save the program as `src/main.rs` and run `cargo run --quiet`. It checks the
preview and starts no daemon.

The [API reference][api-reference] has the same items on libtmux.org, and
[docs.rs][docs-rs] has the rest.

## Packages

### [`tmux-workspace`](https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-workspace): the command and the library

This crate. [`tmux-workspace`][cli-manual] is the command, and
[`Workspace`] and [`WorkspaceBuilder`] are the library.

### [`libtmux`](https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux): shared types and client choices

The facade exports shared types and optional blocking and Tokio clients.
[Its README][libtmux-guide] covers choosing a client.

### [`tmux-mcp`](https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-mcp): a server for agents

Lets an MCP client read the sessions a workspace built, as
[above](#let-an-agent-watch-it).

## What it leaves out

- **Silent unknown keys.** A key it does not know is refused, unless it starts
  with `x-`.
- **The command typed to start a pane.** [`freeze`][cli-freeze] recovers what a
  pane is running now, because tmux keeps no history of what was typed.
- **Python without tmuxp.** [`plugins`] and `workspace_builder` need a tmuxp
  environment. Every other command runs without Python.
- **Native Windows.** tmux is unavailable there; WSL works.

## Support and status

- **Versions.** Before `1.0.0`, breaking changes land only on minor
  releases (`0.x.0`); patch releases (`0.x.N`) stay backwards-compatible within
  the same minor series. The [changelog][changelog] lists each change.
- **tmux 3.3a or newer**, on `PATH`, and **Rust 1.85** to build.
- **Linux, including WSL.** macOS is best-effort.
- **Prebuilt binaries** for Linux and macOS come with a release when it
  carries them.

## Documentation

| | |
|---|---|
| [Command reference][cli-manual] | Every command and flag, and the machine-readable output |
| [`docs/cli.md`](docs/cli.md) | How a workspace is found, what a load does when it cannot finish, and where the command departs from tmuxp |
| [API reference][api-reference] | The library on libtmux.org |
| [docs.rs][docs-rs] | The library as rustdoc |
| [Changelog][changelog] | What each release of this crate changed; the [main changelog](https://github.com/libtmux/libtmux-rs/blob/master/CHANGELOG.md) holds what spans crates |

## Development

The tests drive a real tmux on an isolated socket, so tmux must be on `$PATH`:

```console
$ cargo test -p tmux-workspace --all-features
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT) at your option.

[changelog]: CHANGELOG.md
[cli-manual]: https://libtmux.org/en/rs/latest/workspace/cli/
[cli-load]: https://libtmux.org/en/rs/latest/workspace/cli/load/
[cli-freeze]: https://libtmux.org/en/rs/latest/workspace/cli/freeze/
[cli-convert]: https://libtmux.org/en/rs/latest/workspace/cli/convert/
[cli-import]: https://libtmux.org/en/rs/latest/workspace/cli/import/
[cli-import-tmuxinator]: https://libtmux.org/en/rs/latest/workspace/cli/import-tmuxinator/
[cli-import-teamocil]: https://libtmux.org/en/rs/latest/workspace/cli/import-teamocil/
[cli-edit]: https://libtmux.org/en/rs/latest/workspace/cli/edit/
[cli-ls]: https://libtmux.org/en/rs/latest/workspace/cli/ls/
[cli-search]: https://libtmux.org/en/rs/latest/workspace/cli/search/
[cli-completion]: https://libtmux.org/en/rs/latest/workspace/cli/completion/
[cli-debug-info]: https://libtmux.org/en/rs/latest/workspace/cli/debug-info/
[api-reference]: https://libtmux.org/en/rs/latest/workspace/reference/
[docs-rs]: https://docs.rs/tmux-workspace/latest/tmux_workspace/
[libtmux-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/README.md
[mcp-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/README.md
[output]: https://libtmux.org/en/rs/latest/workspace/reference/output/

[`.tmuxp.yaml`]: https://libtmux.org/en/rs/latest/workspace/configuration/directories/
[`before_script`]: https://libtmux.org/en/rs/latest/workspace/configuration/hooks/
[`layout`]: https://libtmux.org/en/rs/latest/workspace/configuration/layouts/
[`session_name`]: https://libtmux.org/en/rs/latest/workspace/configuration/session/
[`plugins`]: https://libtmux.org/en/rs/latest/workspace/configuration/hooks/
[`--json`]: https://libtmux.org/en/rs/latest/workspace/reference/output/
[`--ndjson`]: https://libtmux.org/en/rs/latest/workspace/reference/output/
[`TMUX_WORKSPACE_PYTHON`]: https://libtmux.org/en/rs/latest/workspace/reference/compatibility/
[`Workspace`]: https://libtmux.org/en/rs/latest/workspace/reference/tmux_workspace-config-workspace/
[`Workspace::from_yaml`]: https://libtmux.org/en/rs/latest/workspace/reference/tmux_workspace-config-workspace-from_yaml/
[`unsupported_keys`]: https://libtmux.org/en/rs/latest/workspace/reference/tmux_workspace-config-workspace-unsupported_keys/
[`WorkspaceBuilder`]: https://libtmux.org/en/rs/latest/workspace/reference/tmux_workspace-workspacebuilder/
[`WorkspaceBuilder::plan`]: https://libtmux.org/en/rs/latest/workspace/reference/tmux_workspace-workspacebuilder-plan/
[`WorkspaceBuilder::build`]: https://libtmux.org/en/rs/latest/workspace/reference/tmux_workspace-workspacebuilder-build/
[`freeze`]: https://libtmux.org/en/rs/latest/workspace/reference/tmux_workspace-freeze-freeze/
