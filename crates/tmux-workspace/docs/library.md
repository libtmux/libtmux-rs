Build tmux workspaces from [tmuxp](https://tmuxp.git-pull.com/)-style YAML,
using [libtmux](https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux).

The package also ships the `tmux-workspace` command, a native tmuxp.
Run `cargo install tmux-workspace --version 0.3.0-alpha.1 --locked`. See its
[README](https://crates.io/crates/tmux-workspace) and [reference](crate::command).

The library reads tmuxp's own example files and, by default, records rather
than acts on a handful of tmuxp's keys;
[Reading a tmuxp file](#reading-a-tmuxp-file) names them and says where it
still departs from tmuxp.

> Before `1.0.0`, any release may change or remove exported identifiers.
> The changelog marks each break. Pin an exact version to keep using the
> release you tested.

Describe the workspace:

```yaml
session_name: dev
windows:
  - window_name: editor
    panes:
      - vim
      - htop
```

The Rust examples use the normal Tokio client. `Server::new` selects the
configured endpoint or lets tmux choose; tests can supply a private endpoint
in the process environment. Add the dependencies under [Install](#install).
Each example kills only the session it creates.

Freeze a session back into one. This example scopes a temporary session:

```rust
use libtmux::tokio::{NewSession, Server};
use tmux_workspace::{Workspace, freeze};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    server
        .with_session(
            NewSession::new(format!("workspace-freeze-{}", std::process::id())),
            async |session| {
                let workspace = freeze(session).await?;
                let yaml = workspace.to_yaml();
                assert_eq!(Workspace::from_yaml(&yaml)?, workspace);
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

What freezing recovers is the shape -- windows, panes, working directories,
which is focused. What it cannot is history: tmux remembers what a pane is
running, not the command someone typed to start it.

Build it:

```rust
use libtmux::tokio::{Error, Server};
use tmux_workspace::{Workspace, WorkspaceBuilder};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut workspace = Workspace::from_yaml(
        "
session_name: dev
windows:
  - window_name: editor
    panes: [/bin/sh, /bin/sh]
",
    )?;
    workspace.session_name = format!("workspace-build-{}", std::process::id());
    let server = Server::new()?;
    let session = WorkspaceBuilder::new(&server).build_or_cleanup(&workspace).await?;
    let observed = session.windows().await.map(|windows| {
        assert_eq!(session.name().as_bytes(), workspace.session_name.as_bytes());
        assert_eq!(windows.len(), 1);
    });
    let observed = Error::after_cleanup(observed, session.kill().await);
    Error::after_cleanup(observed, server.shutdown().await)?;
    Ok(())
}
```

`build_or_cleanup` kills a partially built session when tmux supplied its
creation receipt. `build` leaves a partially built workspace available for
inspection.

If the first creation has no verified receipt, `build` returns
[`BuildError::CreationUnconfirmed`](crate::BuildError::CreationUnconfirmed)
with the requested session name and original tmux error. It adopts no session
by name and runs no later build step. Inspect the server before repeating the
build: creation may have run even when a duplicate-name diagnostic was printed.

`cargo run --example build` does all of this end to end: parse, list the
plan's steps, build, and freeze the result back to YAML.

## See what it would do first

`plan` returns the work without doing any of it, so a caller can print it,
count it, or decide against it. This program needs no runtime or daemon:

```rust
use libtmux::tokio::Server;
use tmux_workspace::{Workspace, WorkspaceBuilder};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workspace = Workspace::from_yaml(
        "
session_name: dev
windows:
  - window_name: editor
    panes: [/bin/sh, /bin/sh]
",
    )?;
    let server = Server::new()?;
    let plan = WorkspaceBuilder::new(&server).plan(&workspace);
    let commands: Vec<_> = plan
        .preview()
        .into_iter()
        .flatten()
        .map(|command| command.summary().to_string())
        .collect();
    assert!(commands[0].contains("new-session"));
    Ok(())
}
```

## Reading a tmuxp file

`Workspace::from_yaml` requires a `windows` list. Each entry must be a
mapping. Use `windows: []` to keep the initial window that tmux creates,
or `windows: [{}]` to configure one window with the workspace defaults.

- Omit `panes`, set it to `null` or use `panes: []` for one blank pane.
  The pane inherits the workspace and window `shell_command_before`.
- Both `shell_command` and `shell_command_before` accept a string, a mapping
  such as `{cmd: make, enter: false}`, or a list of either. Put the mapping
  under the command key. A bare `cmd` on a pane is ignored by
  [`Workspace::from_yaml`] and rejected by [`Workspace::from_yaml_strict`].
- A lone `pane`, `blank` or empty `-` is a pane with no command. Among other
  commands the word is typed.
- Commands are typed after a space, which keeps them out of history in a
  shell set to ignore such lines, unless `suppress_history: false`. The space
  reaches whatever the pane runs, a program as much as a shell.
- `enter: false` on a command holds for the commands after it in that pane,
  so the next one is typed onto the same line. A pane's `enter: false` covers
  its `shell_command_before` commands, which are typed first.
- `sleep_before` and `sleep_after` hold the same way, and are waited for in
  tmux: each is a `libtmux::tokio::plan::Pause` between the commands it
  separates.
- `~` and `$NAME` or `${NAME}` expand from the loading process's environment
  in names, start directories, and `environment` and option values. An unset
  variable stays as written, and there is no escape: a frozen name holding
  `$HOME` reads back as the home directory.
- A window's relative `start_directory` joins the session's. One starting
  with `.` starts from the directory it would inherit, else from the file's.
  tmuxp's `start-directory.yaml` names a window for the file's directory that
  tmuxp's loader, and this crate, put in the session's. A pane's other
  relative path is not joined to its window's: it starts from the current
  directory, as tmux would start it.
- A window that names no `layout` is tiled (an even grid). tmuxp stacks it
  instead, halving each split from the last. With no explicit `focus`, the
  last pane a window builds stays active, as tmuxp leaves it.
- `window_shell` is the default shell for every pane in the window, not only
  the one it comes with, as tmuxp's own builder does (`get_pane_shell`); a
  pane's own `shell` overrides it for that pane.
- A pane's own `environment` replaces its window's, rather than adding to
  it, as tmuxp's builder does.
- `shell_command_before` trickles down through the workspace, the window
  and the pane, in that order, ahead of the pane's own `shell_command`.
- `<<: *anchor` and `<<: [*a, *b]` merge keys resolve at every level, as
  `PyYAML`'s safe loader does.
- A missing or null `windows` key is refused, as tmuxp's own schema
  validation requires; an empty list is not, and keeps the window tmux made.

It differs where following tmuxp would be unsafe or impossible:

- Commands are typed as written, for the pane's shell to expand, and the
  loader's value of each variable a command, `window_shell` or a pane's own
  `shell` names is added to that pane's environment unless the document sets
  it. tmuxp pastes the value into the command instead, which reads a
  variable's value as shell code.
- `~name` in a start directory is refused, not looked up; elsewhere it stays
  as written.
- A `.` path with nothing to inherit, and a null among commands, crash
  tmuxp. Here the first starts from the file's directory and the second is
  an error naming its line.

Three of tmuxp's keys are not acted on, and are listed in `unsupported_keys`
along with any key tmuxp does not have: `before_script`, `plugins`, and a
window's `options_after`.

[`Workspace::from_yaml`] and [`Workspace::from_file`] record a key they do
not act on in `unsupported_keys` rather than refusing it, so a richer tmuxp
file still loads: the three above, plus `workspace_builder`,
`workspace_builder_options`, `config` and `socket_name` on the workspace.
[`Workspace::from_yaml_strict`] and [`Workspace::from_file_strict`] refuse
any other unrecognized key instead, unless it starts with `x-`, which is the
`tmux-workspace` command's own policy. `cargo run --example strict` reads one
document both ways.

The [`tmux-workspace` command](crate::command) requires at least one
window. Use `windows: [{}]` for a file that works in both entry points.

## Install

Create a binary project and enter its directory.

```console
$ cargo new workspace-example
$ cd workspace-example
```

Add the library dependencies to `Cargo.toml`.

```toml
[dependencies]
tmux-workspace = { version = "=0.3.0-alpha.1", default-features = false }
libtmux = { version = "=0.3.0-alpha.1", default-features = false, features = ["tokio"] }
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
```

`default-features = false` leaves the command and its dependencies out. Save
any complete Rust example from this page as `src/main.rs`, then run
`cargo run --quiet`. The preview starts no daemon. The live examples own their
sessions and close their clients without killing an existing daemon.
