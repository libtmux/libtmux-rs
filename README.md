<!-- libtmux-logo -->
<div align="center">
  <picture>
    <source srcset="assets/logo.svg" type="image/svg+xml">
    <img src="assets/logo.png" width="128" height="128" alt="libtmux for Rust">
  </picture>
</div>
<!-- /libtmux-logo -->

<div align="center">

# libtmux for Rust

[![CI]][actions] [![libtmux]][libtmux-crate]
[![libtmux.org](https://img.shields.io/badge/docs-libtmux.org-0b7285)](https://libtmux.org/rs/)
[![License]][license] [![MSRV]][rust-1.85]

[CI]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml/badge.svg
[actions]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml
[libtmux]: https://img.shields.io/crates/v/libtmux.svg?label=libtmux
[libtmux-crate]: https://crates.io/crates/libtmux
[tmux-mcp]: https://img.shields.io/crates/v/tmux-mcp.svg?label=tmux-mcp
[mcp-crate]: https://crates.io/crates/tmux-mcp
[MSRV]: https://img.shields.io/badge/rustc-1.85+-lightgray.svg
[rust-1.85]: https://blog.rust-lang.org/2025/02/20/Rust-1.85.0/
[License]: https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg
[license]: https://github.com/libtmux/libtmux-rs/blob/master/LICENSE-MIT

Drive tmux from Rust using a native blocking client or Tokio. Both clients
share session, window and pane IDs, creation requests and receipts.

</div>

Start with a [blocking script](#quick-start), build a
[Tokio service](crates/libtmux/docs/tokio.md#quick-start), or
[connect an agent](#drive-tmux-from-an-agent).

> Before `1.0.0`, breaking changes land only on minor releases (`0.x.0`);
> patch releases (`0.x.N`) stay backwards-compatible within the same minor
> series. The changelog marks each break.

**Contents** — [Quick start](#quick-start) ·
[Is this for you?](#is-this-for-you) ·
[Work in panes](#work-in-panes) ·
[Query what is there](#query-what-is-there) ·
[Refresh an object](#refresh-an-object) ·
[Pick how commands reach tmux](#pick-how-commands-reach-tmux) ·
[Watch tmux change](#watch-tmux-change) ·
[Use both clients](#use-both-clients) ·
[Load workspaces](#load-workspaces-from-yaml) ·
[Drive tmux from an agent](#drive-tmux-from-an-agent) ·
[Packages](#packages) · [What it leaves out](#what-it-leaves-out) ·
[Support](#support-and-status)

## Quick start

Add `libtmux` to your project to use the default blocking client. It needs no
async runtime.

```console
$ cargo add libtmux
```

Save this as `src/main.rs` to list the sessions on your current tmux server.

<!-- blocking-inspect-example -->

```rust,no_run
use libtmux::{Error, Server};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::from_env()?;
    let sessions = Error::after_cleanup(server.sessions(), server.shutdown())?;

    for session in sessions {
        println!("{}", session.name().display_lossy());
    }
    Ok(())
}
```

<!-- /blocking-inspect-example -->

Run it from a pane inside tmux.

```console
$ cargo run
```

It prints one session name per line and leaves the daemon and sessions running.

### Choose a client

- [Blocking guide](crates/libtmux/docs/blocking.md) to start a private server, scope
  a session or test an interactive CLI.
- [Tokio guide](crates/libtmux/docs/tokio.md#quick-start) for an async project
  and a scoped service.
- [Use both clients](#use-both-clients) to pass a pane key between them.
- [Pane output guide](crates/libtmux/docs/pane-output.md) for reading output
  as either client receives it.

## Is this for you?

Both clients can [send input][`Pane::send_line`], [query snapshots][Typed field handles]
and follow pane output. Use a blocking iterator or poll a Tokio stream.
[Compare the APIs](crates/libtmux/docs/api-parity.md)

| You want to | Use |
| --- | --- |
| Drive tmux from synchronous Rust | [`libtmux`](crates/libtmux) with its default features |
| Await operations or consume an asynchronous output stream | [`libtmux`](crates/libtmux) with the `tokio` feature |
| [Read pane output with a deadline](crates/libtmux/docs/pane-output.md) | Enable `control-mode` on tmux 3.7 or newer. Use `next_chunk_timeout` with the blocking client or `tokio::time::timeout` with Tokio |
| Use both in one program | `libtmux` with both features, and `ServerConfig` to build each client |
| Filter sessions, windows or panes by their observed fields | Enable `query` for either client |
| Let an AI agent read and drive tmux | [`tmux-mcp`](crates/tmux-mcp) |
| Filter your own structs with the same grammar | [`libtmux-macros`](crates/libtmux-macros) |
| Load tmuxp workspaces from the command line, or build them from Rust | [`tmux-workspace`](crates/tmux-workspace) |

On Windows, run tmux and your Rust program inside WSL.

## Work in panes

Enable both clients and the optional features used by the examples below.

```console
$ cargo add libtmux --no-default-features --features blocking,tokio,plan,query,control-mode
```

```console
$ cargo add tokio --features macros,rt-multi-thread
```

### [`Window::split`]: split a window, type into the new pane, and read it back

[`Pane::send_line`] types, [`Pane::capture`] reads the screen, and
[`Pane::capture_with`] reaches into scrollback. [`Pane::split`] divides a pane
you name, and [`Pane::resize`] and [`Window::resize`] set a size in cells:

```rust
use libtmux::tokio::{NewSession, PaneWait, Server, SplitDirection, SplitOptions};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    server
        .try_with_session(
            NewSession::new(format!("libtmux-panes-{}", std::process::id()))
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let mut window = session
                    .active_window()
                    .await?
                    .ok_or("session has no window")?;
                window.resize(100, 40).await?;
                let mut pane = window
                    .split(SplitOptions::new(SplitDirection::Below).command("exec /bin/sh"))
                    .await?;
                pane.resize(100, 10).await?;
                assert_eq!((pane.width(), pane.height()), (100, 10));

                // Start a new row even if the shell has yet to print its prompt.
                pane.send_line("echo; echo $((6 * 7))").await?;
                assert_eq!(
                    pane.wait_for_text("42", Duration::from_secs(5)).await?,
                    PaneWait::Arrived
                );
                assert!(
                    pane.capture()
                        .await?
                        .iter()
                        .any(|line| line == "42")
                );
                pane.kill().await?;
                assert_eq!(window.panes().await?.len(), 1);
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

- Kill with [`Pane::kill`], [`Window::kill`], [`Session::kill`] or
  [`Server::kill`].
- Set and read an option with [`Session::set_option`] and
  [`Session::typed_option`], and set a hook with [`Session::set_hook`].

### [`PaneProgram`](crates/libtmux-core/src/pane_program.rs) runs a program with literal arguments

Pass one operating-system string per argument. The pane prints
`build #{pane_id}`. The Rust program checks that line and exits quietly.
Add the checkout's `crates/libtmux` as a path dependency, then save the example
as `src/main.rs`.

```rust
use libtmux::blocking::{PaneWait, Server};
use libtmux::{NewSession, PaneProgram};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let message = "build #{pane_id}";
    let program = PaneProgram::new("awk")?.args([
        r#"BEGIN { print ARGV[1]; ARGV[1] = ""; fflush() } {}"#,
        message,
    ]);
    let guard = Server::temporary()?;
    let server = guard.server();
    let created = server.new_session(NewSession::new("build").program(program))?;
    let pane = server.pane_by_key(created.pane())?.ok_or("pane exited")?;
    let seen = pane.wait_until(Duration::from_secs(5), |lines| {
        lines.iter().any(|line| line.as_bytes() == message.as_bytes())
    })?;
    guard.shutdown()?;
    assert_eq!(seen, PaneWait::Arrived);
    Ok(())
}
```

Run it directly. The
[temporary server](crates/libtmux/docs/blocking.md#start-a-private-server)
uses its own directory under `TMUX_TMPDIR` (or the system temporary directory)
and removes it on shutdown.

```console
$ cargo run
```

Use `.program(program)` on `NewSession`, `NewWindow` and `SplitPane` in either
client. Plans accept it on `NewSession`, `NewWindow` and `SplitWindow`.
`Pane::respawn_program` and `Window::respawn_program` reuse the same builder.
Use `.command("…")` when the pane should interpret shell syntax.

### [`Session::run_program`] runs a program and reports how it ended

The program runs in a window of its own, and its pane is removed afterwards.
The window goes with it unless another client put a pane there. The report
holds its exit status or signal and the newest lines it left on its terminal.
This needs tmux 3.6 or newer, and the example ends early on an older
one, where nothing is created. Save it as `src/main.rs`.

```rust
use libtmux::blocking::{Error, PaneExit, Server};
use libtmux::{NewSession, PaneProgram};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let guard = Server::temporary()?;
    let server = guard.server();
    let session = server.new_session_handle(NewSession::new("build"))?;

    // `sh` gets the two arguments as written. No other shell reads them.
    let check = PaneProgram::new("sh")?.args(["-c", "echo checking; sleep 1; exit 3"]);
    let report = match session.run_program(check, Duration::from_secs(30)) {
        Err(Error::UnsupportedCapability { .. }) => return Ok(guard.shutdown()?),
        report => report?,
    };
    let windows = session.windows()?.len();
    guard.shutdown()?;

    assert_eq!(report.exit(), &PaneExit::Exited(3));
    assert_eq!(report.output().lines(), ["checking"]);
    assert_eq!(windows, 1);
    Ok(())
}
```

A program still running after the time given is reported as
`PaneExit::TimedOut`, and removing its pane closes its terminal.
`Session::with_program` lends the running program to a closure, which can call
`Program::wait`, `Program::output` and `Program::terminate`. The end of the
output can be missing when a program exits right after writing it, which is
why this one sleeps first.

## Query what is there

### [`Filterable::filter_fields`]: a comparison that means nothing does not compile

[Typed field handles] build the expression, so a comparison that has no meaning
for a field is a compile error rather than an empty result:

```rust
use libtmux::tokio::query::{Filterable as _, QueryIteratorExt as _};
use libtmux::tokio::{NewSession, Pane, Server};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    server
        .with_session(
            NewSession::new(format!("libtmux-query-{}", std::process::id()))
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let fields = Pane::filter_fields();
                let active = fields.pane_width.gte(80).and(fields.pane_active.eq(true));
                let panes = session.panes().await?;
                assert_eq!(panes.iter().matching(&active).count(), 1);
                Ok(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

### [`SessionTree`] and [`WindowTree`]: ask what a session contains

Ask what a session *contains*, and the relation is part of the expression:

```rust
use libtmux::tokio::query::{Filterable as _, QueryIteratorExt as _};
use libtmux::tokio::{NewSession, Server, SessionTree, WindowTree};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    server
        .with_session(
            NewSession::new(format!("libtmux-relations-{}", std::process::id()))
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                session.new_window("build").await?;
                server
                    .with_session(
                        NewSession::new(format!("libtmux-idle-{}", std::process::id())),
                        async |idle| {
                            let sessions = SessionTree::filter_fields();
                            let windows = WindowTree::filter_fields();
                            let has_build =
                                sessions.windows.any(windows.window.window_name.eq("build"));
                            let tree = server.hierarchy().await?;
                            let matched: Vec<_> = tree
                                .iter()
                                .matching(&has_build)
                                .map(|branch| branch.session.id().clone())
                                .collect();
                            assert!(matched.contains(session.id()));
                            assert!(!matched.contains(idle.id()));
                            Ok(())
                        },
                    )
                    .await?;
                Ok(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

## Refresh an object

### [`Window::refresh`] and [`Window::refreshed`]: read a held handle again

A `Session`, `Window` or `Pane` you hold is what tmux said when it was read. A
change made through another handle, another client or tmux itself does not
reach it.

- `refresh().await?` reads it again in place, as Python libtmux's `.refresh()`
  does.
- `refreshed().await?` returns a new handle and leaves the receiver as it was.
- Methods that change an object, such as `rename`, update the handle they were
  called on.

```rust
use libtmux::tokio::{NewSession, Server};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    server
        .with_session(
            NewSession::new(format!("libtmux-refresh-{}", std::process::id()))
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let mut editor = session.new_window("editor").await?;
                let mut other = editor.clone();
                other.rename("build").await?;
                assert_eq!(editor.name(), "editor");

                let later = editor.refreshed().await?;
                assert_eq!(later.name(), "build");
                assert_eq!(editor.name(), "editor");

                editor.refresh().await?;
                assert_eq!(editor.name(), "build");
                Ok(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

[`Session`] and [`Pane`] have the same two methods. A refresh returns
`Error::ObjectGone` when the object no longer exists.

## Pick how commands reach tmux

### [`Planner::explain`]: chain commands, and see what each step costs

A plan, behind the `plan` feature, records commands without sending them. Ask a
planner how it would group them before anything runs:

- [`Planner::Sequential`] is one tmux process per command, and names the one
  that failed.
- [`Planner::Folding`] shares a process between neighbours that need no answer.

```rust
use libtmux::tokio::plan::{NewWindow, Plan, Planner, SendKeys, SplitWindow, StepReason};
use libtmux::tokio::{NewSession, Server};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    server
        .with_session(
            NewSession::new(format!("libtmux-plan-{}", std::process::id()))
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let mut plan = Plan::new();
                let window = plan.add(NewWindow::new(session.id().clone()).name("build"));
                let pane = plan.add(SplitWindow::new(window).focus());
                plan.add(SendKeys::new(pane).text("echo one").enter());
                plan.add(SendKeys::new(pane).text("echo two").enter());

                assert_eq!(Planner::Sequential.steps(&plan).len(), 4);
                assert_eq!(Planner::Folding.steps(&plan).len(), 3);
                let reasons: Vec<StepReason> = Planner::Folding
                    .explain(&plan)
                    .into_iter()
                    .map(|(_, reason)| reason)
                    .collect();
                assert_eq!(
                    reasons,
                    [
                        StepReason::CreatesId,
                        StepReason::CreatesId,
                        StepReason::Folded
                    ]
                );

                let result = server.run_plan(&plan, Planner::Folding).await?;
                assert!(result.is_complete());
                assert_eq!(result.dispatches(), Planner::Folding.steps(&plan).len());
                Ok(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

A qualified control sender can execute the same plan with `sender.run_plan(&plan)`. More:
[the Tokio guide](crates/libtmux/docs/tokio.md#choosing-how-commands-reach-tmux).

## Watch tmux change

### [`ControlMode::attach`]: hear changes as tmux makes them

Control mode keeps one tmux client attached. It needs the `control-mode`
feature and tmux 3.7 or newer. [`ControlSender::subscribe`] has tmux watch a
numeric or ID projection. [`Server::over_control_mode`] lets a typed handle
share the connection. The example waits for tmux to report the window count.

```rust
use libtmux::tokio::control::{ControlMode, Event, Subscription};
use libtmux::tokio::{NewSession, Server};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    server
        .with_session(
            NewSession::new(format!("libtmux-watch-{}", std::process::id()))
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let version = server.daemon_version().await?;
                if !version.has_behavior(&libtmux::tokio::since::CONTROL_ACQUISITION) {
                    return Ok(());
                }
                let (commands, mut events) =
                    ControlMode::attach(&server, session.id()).await?.split();
                commands
                    .subscribe("windows", &Subscription::Session, "#{session_windows}")
                    .await?;

                let mut observed = false;
                while let Some(event) = events.next_event().await {
                    if let Event::SubscriptionChanged { name, value, .. } = event? {
                        assert_eq!(name, "windows");
                        assert_eq!(value, "1");
                        println!("{} = {}", name.display_lossy(), value.display_lossy());
                        observed = true;
                        break;
                    }
                }

                assert!(observed, "the subscription ended before its first report");
                commands.unsubscribe("windows").await?;
                events.shutdown().await?;
                Ok(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

It prints `windows = 1`. tmux reports a value at most once a second, and says
what it became, not the steps between. More:
[the Tokio guide](crates/libtmux/docs/tokio.md#watch-tmux-change).

## Use both clients

Select both client features explicitly, including when switching from a
Tokio-only installation. Add these dependencies to `Cargo.toml` and save
the Rust program as `src/main.rs`.

<!-- mixed-example -->

```toml
[dependencies]
libtmux = { version = "0.4.8", default-features = false, features = ["blocking", "tokio"] }
tokio = { version = "1.40", features = ["rt", "time"] }
```

```rust,no_run
use std::io::Write as _;
use std::time::Duration;

use libtmux::blocking::{PaneWait, Server, SessionOutcome};
use libtmux::{Error, NewSession, ServerConfig};

enum CaptureOutcome {
    Ready(Vec<u8>),
    Missing,
    NotReady(PaneWait),
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let guard = Server::temporary()?;
    let blocking = guard.server();
    let service = ServerConfig::at(blocking.socket_path()).tokio()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    let request = NewSession::new("mixed")
        .size(40, 1)
        .command("printf 'mixed runtime'; exec cat");
    let outcome = blocking.find_or_create_session(request)?;
    let receipt = match &outcome {
        SessionOutcome::Created(created) => Some(created),
        SessionOutcome::Reused(_) => None,
    };
    let pane_key = receipt.map(|created| created.pane().clone());
    let session_key = outcome.session_key();
    let capture = (|| -> Result<CaptureOutcome, Error> {
        let key = match pane_key {
            Some(pane) => pane,
            None => {
                let Some(session) = blocking.session_by_key(&session_key)? else {
                    return Ok(CaptureOutcome::Missing);
                };
                let Some(pane) = session.panes()?.pop() else {
                    return Ok(CaptureOutcome::Missing);
                };
                pane.key().clone()
            }
        };
        runtime.block_on(async {
            let Some(pane) = service.pane_by_key(&key).await? else {
                return Ok(CaptureOutcome::Missing);
            };
            let readiness = pane
                .wait_for_text("mixed runtime", Duration::from_secs(5))
                .await?;
            if readiness != PaneWait::Arrived {
                return Ok(CaptureOutcome::NotReady(readiness));
            }
            Ok(CaptureOutcome::Ready(service.capture(&key).await?))
        })
    })();
    let cleanup = match receipt {
        Some(created) => blocking
            .kill_created_session(created)
            .map_err(|error| error.after_creation(created.clone())),
        None => Ok(()),
    };
    let capture = Error::after_cleanup(capture, cleanup);
    let capture = Error::after_cleanup(capture, runtime.block_on(service.shutdown()));
    let outcome = match (capture, guard.shutdown()) {
        (Ok(outcome), Ok(())) => outcome,
        (Err(error), Ok(())) => return Err(error.into()),
        (Ok(_), Err(error)) => return Err(error.into()),
        (Err(error), Err(shutdown)) => {
            return Err(format!("{error}; server shutdown failed: {shutdown}").into());
        }
    };
    match outcome {
        CaptureOutcome::Ready(bytes) => std::io::stdout().write_all(&bytes)?,
        CaptureOutcome::Missing => return Err("the session or pane is gone".into()),
        CaptureOutcome::NotReady(readiness) => {
            return Err(format!("pane readiness returned {readiness:?}").into());
        }
    }
    Ok(())
}
```

<!-- /mixed-example -->

Run it directly. It starts a private server, ensures its session and prints
`mixed runtime` after the marker arrives. The wait reports `Dead` or
`TimedOut` when a pane exits or remains silent. Cleanup retires the created
session and private server in each case.

The [mixed-client checkout example](crates/libtmux/docs/tokio.md#run-the-mixed-example-on-an-isolated-socket)
uses the pane key from a creation receipt and runs on an isolated socket.

## Load workspaces from YAML

### [`tmux-workspace load`][workspace-cli-load]: build a session from a file

[`tmux-workspace`](crates/tmux-workspace) is a native tmuxp. It
[loads][workspace-cli-load] tmuxp workspace files,
[freezes][workspace-cli-freeze] running sessions back into them, and
[imports][workspace-cli-import] tmuxinator and teamocil projects.

```console
$ cargo install tmux-workspace --locked
```

```console
$ tmux-workspace load ./dev.yaml
```

See [its README](crates/tmux-workspace/README.md) for every command.

## Drive tmux from an agent

### [`tmux-mcp`][mcp-tools]: a tmux server for agents

[`tmux-mcp`](crates/tmux-mcp) is a Model Context Protocol server. By default
an agent can read panes, arrange windows, send keys and run shell commands.
Use a tmux socket you intend the agent to control.

```console
$ cargo install tmux-mcp --locked
```

The default is `LIBTMUX_TOOLSETS=inspect,manage,execute`.
To offer only inspection tools, [set `LIBTMUX_TOOLSETS=inspect` for the client](crates/tmux-mcp/README.md#passing-options-a-socket-or-a-toolset).
Check `tmux://capabilities` for the selected socket and tools.

## Packages

| Crate | Version | What it is |
| --- | --- | --- |
| [`libtmux`](crates/libtmux) | [![libtmux]][libtmux-crate] | The application crate: the blocking client, the Tokio client and the shared types |
| [`libtmux-core`](crates/libtmux-core) | [![libtmux-core]][core-crate] | tmux IDs, snapshots, options and commands shared by both clients |
| [`libtmux-macros`](crates/libtmux-macros) | [![libtmux-macros]][macros-crate] | `#[derive(Filterable)]`, for your own structs |
| [`tmux-mcp`](crates/tmux-mcp) | [![tmux-mcp]][mcp-crate] | A Model Context Protocol server over tmux |
| [`tmux-workspace`](crates/tmux-workspace) | [![tmux-workspace]][workspace-crate] | A tmuxp-style YAML builder |

[libtmux-core]: https://img.shields.io/crates/v/libtmux-core.svg?label=libtmux-core
[core-crate]: https://crates.io/crates/libtmux-core
[libtmux-macros]: https://img.shields.io/crates/v/libtmux-macros.svg?label=libtmux-macros
[macros-crate]: https://crates.io/crates/libtmux-macros
[tmux-workspace]: https://img.shields.io/crates/v/tmux-workspace.svg?label=tmux-workspace
[workspace-crate]: https://crates.io/crates/tmux-workspace

### [`libtmux`](https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux)

The application crate. `libtmux::Server` is the native blocking client, and the
`tokio` feature adds `libtmux::tokio::Server`. It re-exports the shared types.

[![libtmux]][libtmux-crate] [API reference][libtmux-api] ·
[docs.rs][libtmux-docsrs] · [Guide][libtmux-guide] ·
[Programs][libtmux-examples]

The examples above are this crate's.

### [`libtmux-macros`](https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux-macros)

`#[derive(Filterable)]`: your own structs take the same typed queries as tmux
objects. `libtmux` re-exports it behind its `derive` feature.

[![libtmux-macros]][macros-crate] [API reference][macros-docsrs] ·
[Guide][macros-guide]

```console
$ cargo add libtmux --features derive
```

[Its README][macros-guide] filters a list of `Job` structs with the expressions
`libtmux` uses for panes.

### [`tmux-workspace`](https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-workspace)

A native tmuxp, as one binary with no Python: it loads workspace files, freezes
running sessions back into them, and imports tmuxinator and teamocil projects.

[![tmux-workspace]][workspace-crate] [Command reference][workspace-cli] ·
[API reference][workspace-api] · [docs.rs][workspace-docsrs] ·
[Guide][workspace-guide]

Describe a session in `dev.yaml`:

```yaml
session_name: dev
windows:
  - window_name: editor
    panes:
      - vim
      - git status
```

Save a running session back to a file:

```console
$ tmux-workspace freeze dev -o dev.yaml
```

### [`tmux-mcp`](https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-mcp)

The [MCP server](#drive-tmux-from-an-agent) connects one client to one tmux
socket. The default includes tools that run commands.

[![tmux-mcp]][mcp-crate] [Tools][mcp-tools] · [API reference][mcp-api] ·
[docs.rs][mcp-docsrs] · [Connect a client][mcp-connect] · [Guide][mcp-guide]

Register the default tools with Claude Code. [The guide][mcp-guide] covers
other clients.

```console
$ claude mcp add tmux -- tmux-mcp
```

For inspection tools on the socket named `work`, use this command instead.

```console
$ claude mcp add tmux \
    --env LIBTMUX_TOOLSETS=inspect \
    -- tmux-mcp --socket-name work
```

## What it leaves out

- **Native Windows.** tmux does not run there, so use WSL.
- **A mock tmux.** Tests run against a real tmux, because what tmux answers is
  the thing under test. [`libtmux::tokio::test::TestServer`] gives each test an
  isolated socket.
- **Proc macros in `libtmux` itself.** Its own [`Filterable`] implementations
  are hand-written, and the derive exists for structs outside this workspace.

## Support and status

- **Rust 1.85 or newer** for the libraries. `tmux-mcp` needs 1.88.
- **tmux 3.3a or newer.** See the [supported releases][tmux-support].
  [Release candidates][tmux-rc] are not supported.
- **Linux, including WSL.** macOS is best-effort.
- **Unix only.** Native Windows is unsupported, because tmux does not run
  there.

For timely pane exit reports with `libutempter`, use tmux 3.6 or newer.
Earlier versions need the [exit notification fix][pane-exit-fix].

[pane-exit-fix]: crates/libtmux/docs/findings.md#delayed-pane-exit-reports

[Documentation](https://libtmux.org/rs/) ·
[API reference][libtmux-api] ·
[docs.rs][libtmux-docsrs] ·
[Design notes](crates/libtmux/docs/design.md) ·
[Changelog](CHANGELOG.md) ·
[Contributing](.github/CONTRIBUTING.md) ·
[AI policy](https://libtmux.org/meta/ai-policy/)

Licensed under [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT). Part of the
[libtmux.org](https://libtmux.org/) family alongside
[Python libtmux](https://github.com/tmux-python/libtmux).

[libtmux-api]: https://libtmux.org/rs/reference/
[libtmux-docsrs]: https://docs.rs/libtmux/latest/libtmux/
[libtmux-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/README.md
[libtmux-examples]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux/examples
[macros-docsrs]: https://docs.rs/libtmux-macros/latest/libtmux_macros/derive.Filterable.html
[macros-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-macros/README.md#quick-start
[workspace-cli]: https://libtmux.org/rs/workspace/cli/
[workspace-cli-load]: https://libtmux.org/rs/workspace/cli/load/
[workspace-cli-freeze]: https://libtmux.org/rs/workspace/cli/freeze/
[workspace-cli-import]: https://libtmux.org/rs/workspace/cli/import/
[workspace-api]: https://libtmux.org/rs/workspace/reference/
[workspace-docsrs]: https://docs.rs/tmux-workspace/latest/tmux_workspace/
[workspace-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-workspace/README.md
[mcp-tools]: https://libtmux.org/rs/mcp/tools/
[mcp-api]: https://libtmux.org/rs/mcp/reference/
[mcp-docsrs]: https://docs.rs/tmux-mcp/latest/tmux_mcp/
[mcp-connect]: https://libtmux.org/rs/mcp/guides/connect-client/
[mcp-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/README.md
[tmux-support]: https://libtmux.org/tmux/guides/tmux-support/
[tmux-rc]: https://libtmux.org/tmux/guides/tmux-support/#release-candidates

[Typed field handles]: https://libtmux.org/rs/reference/libtmux_core-query-filterable-filter_fields/
[Three switches]: https://libtmux.org/rs/concepts/transports/
[Folding]: https://libtmux.org/rs/reference/libtmux_core-plan-planner-folding/
[`Window::refresh`]: https://libtmux.org/rs/reference/libtmux-tokio-window-refresh/
[`Window::refreshed`]: https://libtmux.org/rs/reference/libtmux-tokio-window-refreshed/
[`Session`]: https://libtmux.org/rs/reference/libtmux-tokio-session/
[`Pane`]: https://libtmux.org/rs/reference/libtmux-tokio-pane/
[`Planner::explain`]: https://libtmux.org/rs/reference/libtmux_core-plan-planner-explain/
[`Planner::Sequential`]: https://libtmux.org/rs/reference/libtmux_core-plan-planner-sequential/
[`Planner::Folding`]: https://libtmux.org/rs/reference/libtmux_core-plan-planner-folding/
[`ControlMode::attach`]: https://libtmux.org/rs/reference/libtmux-tokio-control-controlmode-attach/
[`ControlSender::subscribe`]: https://libtmux.org/rs/reference/libtmux-tokio-control-controlsender-subscribe/
[`Server::over_control_mode`]: https://libtmux.org/rs/reference/libtmux-tokio-server-over_control_mode/
[Control mode]: https://libtmux.org/rs/reference/libtmux-tokio-control-controlmode/
[`Filterable`]: https://libtmux.org/rs/reference/libtmux_core-query-filterable/
[`libtmux::tokio::test::TestServer`]: https://libtmux.org/rs/reference/libtmux-tokio-test-testserver/
[`Filterable::filter_fields`]: https://libtmux.org/rs/reference/libtmux_core-query-filterable-filter_fields/
[`Pane::send_line`]: https://libtmux.org/rs/reference/libtmux-tokio-pane-send_line/
[`Window::split`]: https://libtmux.org/rs/reference/libtmux-tokio-window-split/
[`Pane::split`]: https://libtmux.org/rs/reference/libtmux-tokio-pane-split/
[`Pane::kill`]: https://libtmux.org/rs/reference/libtmux-tokio-pane-kill/
[`Pane::resize`]: https://libtmux.org/rs/reference/libtmux-tokio-pane-resize/
[`Window::resize`]: https://libtmux.org/rs/reference/libtmux-tokio-window-resize/
[`Pane::capture`]: https://libtmux.org/rs/reference/libtmux-tokio-pane-capture/
[`Pane::capture_with`]: https://libtmux.org/rs/reference/libtmux-tokio-pane-capture_with/
[`Window::kill`]: https://libtmux.org/rs/reference/libtmux-tokio-window-kill/
[`Session::kill`]: https://libtmux.org/rs/reference/libtmux-tokio-session-kill/
[`Server::kill`]: https://libtmux.org/rs/reference/libtmux-tokio-server-kill/
[`Session::set_option`]: https://libtmux.org/rs/reference/libtmux-tokio-session-set_option/
[`Session::typed_option`]: https://libtmux.org/rs/reference/libtmux-tokio-session-typed_option/
[`Session::set_hook`]: https://libtmux.org/rs/reference/libtmux-tokio-session-set_hook/
[`Session::run_program`]: https://libtmux.org/rs/reference/libtmux-blocking-session-run_program/
[`SessionTree`]: https://libtmux.org/rs/reference/libtmux-tokio-sessiontree/
[`WindowTree`]: https://libtmux.org/rs/reference/libtmux-tokio-windowtree/
