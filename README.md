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
[![libtmux.org](https://img.shields.io/badge/docs-libtmux.org-0b7285)](https://libtmux.org/en/rs/)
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

Use the native blocking or Tokio client to create sessions, split windows,
[send input][`Pane::send_line`], wait for output and run a plan. You can also [query stored fields][Typed field handles], [load tmuxp
workspaces][workspace-cli-load] from YAML and [drive tmux over MCP][mcp-tools].

> Before `1.0.0`, any release may change or remove exported identifiers.
> The changelog marks each break. Pin an exact version to keep using the
> release you tested.

**Contents** — [Quick start](#quick-start) ·
[Is this for you?](#is-this-for-you) ·
[Work in panes](#work-in-panes) ·
[Query what is there](#query-what-is-there) ·
[Refresh an object](#refresh-an-object) ·
[Pick how commands reach tmux](#pick-how-commands-reach-tmux) ·
[Watch tmux change](#watch-tmux-change) ·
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

Save this as `src/main.rs` to list the sessions on an existing tmux server.

<!-- blocking-inspect-example -->

```rust,no_run
use libtmux::{Error, Server};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass a tmux socket path")?;
    let server = Server::at(socket)?;
    let sessions = Error::after_cleanup(server.sessions(), server.shutdown())?;

    for session in sessions {
        println!("{}", session.name().to_string_lossy());
    }
    Ok(())
}
```

<!-- /blocking-inspect-example -->

Run it inside tmux to pass the current server's socket.

```console
$ cargo run -- "$(tmux display-message -p '#{socket_path}')"
```

It prints one session name per line and leaves the daemon and sessions running.

### Create a session and read its pane

`Server::with_session` creates a session, runs the body and kills that session
when the body ends or fails. This program lists the sessions already there,
creates one, waits for its pane to print and reads the screen.

<!-- first-script-example -->

```rust,no_run
//! List sessions, create one with cleanup and read its pane, without a runtime.

use std::error::Error;
use std::time::Duration;

use libtmux::{NewSession, PaneWait, Server};

fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    for session in server.sessions()? {
        println!("existing: {}", session.name().to_string_lossy());
    }

    let request = NewSession::new("first-script").command("printf 'ready\\n'; exec cat");
    let lines = server.with_session(request, |session| -> Result<_, Box<dyn Error>> {
        let pane = session.panes()?.pop().ok_or("the session has no pane")?;
        let seen = pane.wait_for_text("ready", Duration::from_secs(5))?;
        if seen != PaneWait::Arrived {
            return Err(format!("waiting for output returned {seen:?}").into());
        }
        Ok(pane.capture()?)
    })?;

    let first = lines.first().ok_or("the pane printed nothing")?;
    println!("pane printed: {}", first.to_string_lossy());
    server.shutdown()?;
    Ok(())
}
```

<!-- /first-script-example -->

Run it the same way. With one existing session named `fixture`, it prints:

```text
existing: fixture
pane printed: ready
```

### Test an interactive CLI

Save this as `src/main.rs`. The test waits for the greeter to ask for a
name, types `Ada $HOME` and checks the whole reply. It presses Enter once the
reply appears, then checks the greeter's exit status.

<!-- blocking-example -->

```rust,no_run
use libtmux::{Availability, NewSession, PaneWait, Server};
use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("pass an absolute socket path in a private directory")?;
    let timeout = Duration::from_secs(5);
    let server = Server::builder()
        .socket_path(socket)
        .config_file("/dev/null")
        .default_timeout(timeout)
        .build()?;
    let greeter = concat!(
        r#"exec /bin/sh -c 'printf "Name?\n"; IFS= read -r name || exit 1; "#,
        r#"printf "Hello, %s! Press Enter to exit.\n" "$name"; read -r done || exit 1; exit 37'"#,
    );

    let request = NewSession::new("greeting-test").command(greeter);
    let test = server.with_session(request, |session| {
        let mut pane = session.panes()?.pop().ok_or("session has no pane")?;
        pane.set_option("remain-on-exit", "on")?;
        for (prompt, input) in [
            ("Name?", "Ada $HOME"),
            ("Hello, Ada $HOME! Press Enter to exit.", ""),
        ] {
            let seen = pane.wait_until(timeout, |lines| lines.iter().any(|line| line == prompt))?;
            if seen != PaneWait::Arrived {
                return Err(format!("waiting for {prompt:?} returned {seen:?}").into());
            }
            pane.send_line(input)?;
        }

        let deadline = Instant::now() + timeout;
        loop {
            let status = pane.refresh()?.snapshot().pane_dead_status().copied();
            if status != Availability::Absent || Instant::now() >= deadline {
                return Ok::<_, Box<dyn Error>>(status);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });

    let status = match (test, server.shutdown()) {
        (Ok(status), Ok(())) => status,
        failures => return Err(format!("CLI test and client shutdown {failures:?}").into()),
    };
    assert_eq!(status, Availability::Available(37));
    println!("greeting test passed");
    Ok(())
}
```

<!-- /blocking-example -->

Run it with a socket path in a fresh private directory.

```sh
(
  set -eu
  mkdir -p /tmp/libtmux-rs-dev
  directory=$(mktemp -d /tmp/libtmux-rs-dev/greeter.XXXXXX)
  socket="$directory/greeter"
  cleanup() {
    attempts=0
    while [ -S "$socket" ] && tmux -N -S "$socket" display-message -p '#{pid}' >/dev/null 2>&1; do
      attempts=$((attempts + 1))
      if [ "$attempts" -ge 100 ]; then
        printf 'tmux is still running at %s\n' "$socket" >&2
        return 1
      fi
      sleep 0.02
    done
    rm -f -- "$socket" && rmdir "$directory"
  }
  trap 'status=$?; cleanup || exit 1; exit "$status"' EXIT
  cargo run -- "$socket"
)
```

It prints `greeting test passed`. `with_session` handles session cleanup, and
`remain-on-exit` keeps the pane until the test reads its exit status.

### Use the Tokio client

For an async application, enable `tokio`. A service that does not need the
blocking client can turn the default features off, and then has no root
`libtmux::Server`:

```console
$ cargo add libtmux --no-default-features --features tokio
```

```console
$ cargo add tokio --features macros,rt
```

This program does what the blocking one above does, with `.await` on each call.
Pass the socket of an existing server as the first argument.

<!-- first-service-example -->

```rust,no_run
//! List sessions, create one with cleanup and read its pane on Tokio.

use std::error::Error;
use std::time::Duration;

use libtmux::tokio::Server;
use libtmux::{NewSession, PaneWait};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    for session in server.sessions().await? {
        println!("existing: {}", session.name().to_string_lossy());
    }

    let request = NewSession::new("first-service").command("printf 'ready\\n'; exec cat");
    let lines = server
        .with_session(request, async |session| -> Result<_, Box<dyn Error>> {
            let pane = session.panes().await?.pop().ok_or("the session has no pane")?;
            let seen = pane.wait_for_text("ready", Duration::from_secs(5)).await?;
            if seen != PaneWait::Arrived {
                return Err(format!("waiting for output returned {seen:?}").into());
            }
            Ok(pane.capture().await?)
        })
        .await?;

    let first = lines.first().ok_or("the pane printed nothing")?;
    println!("pane printed: {}", first.to_string_lossy());
    server.shutdown().await?;
    Ok(())
}
```

<!-- /first-service-example -->

It prints the same two lines.

`libtmux::tokio::Server::at` has the blocking client's defaults: a 30-second
request deadline, 32 MiB of stdout and 1 MiB of stderr per command.
[More on the Tokio client](crates/libtmux/docs/tokio.md#quick-start)

### Read output as it arrives

`Pane::stream_output` reads a pane's output as it is written. It needs the
`control-mode` feature and tmux 3.7 or newer. The blocking client returns an
iterator of byte chunks, and the Tokio client returns a stream.

- [`stream_output.rs`](crates/libtmux/examples/stream_output.rs) is the blocking
  program.
- [`stream_output_tokio.rs`](crates/libtmux/examples/stream_output_tokio.rs) is
  the Tokio program. It adds `tokio-stream` for `StreamExt::next`.

### Use both clients

`ServerConfig::at(socket)` collects the socket and limits once. `.blocking()?`
and `.tokio()?` each build a client from it.

This program creates a session with the blocking client and hands the pane's
`PaneKey` to the Tokio client, which waits for the pane and reads it. The
blocking scope kills the session afterwards, on success or failure.

```rust,no_run
use std::error::Error;
use std::io::Write;
use std::time::Duration;

use libtmux::{NewSession, ServerConfig};

fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass a tmux socket path")?;
    let config = ServerConfig::at(socket);
    let script = config.blocking()?;
    let service = config.tokio()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    let request = NewSession::new("mixed")
        .size(40, 1)
        .command("printf 'mixed runtime'; exec cat");
    let bytes = script.with_session(request, |session| -> Result<_, Box<dyn Error>> {
        let pane = session.panes()?.pop().ok_or("the session has no pane")?;
        let key = pane.key();
        runtime.block_on(async {
            let pane = service.pane_by_key(key).await?.ok_or("the pane is gone")?;
            pane.wait_for_text("mixed runtime", Duration::from_secs(5))
                .await?;
            Ok(service.capture(key).await?)
        })
    })?;

    runtime.block_on(service.shutdown())?;
    script.shutdown()?;
    std::io::stdout().write_all(&bytes)?;
    Ok(())
}
```

It prints `mixed runtime`.

Write `libtmux::blocking::` or `libtmux::tokio::` paths in full when one
program holds both, because a blocking `sessions()?` also compiles inside an
`async fn`. The [mixed-client program](crates/libtmux/examples/api_mixed.rs)
hands over a creation receipt's pane key instead.

### Create a session with Tokio

The examples below use the normal Tokio client. Each creates a session with a
process-specific name and kills that session when its scoped body finishes.
Enable the capabilities they use, next to the default blocking client:

```console
$ cargo add libtmux --features tokio,plan,query,control-mode
```

```console
$ cargo add tokio --features rt-multi-thread,macros
```

Create a session and a window, type into the pane, and check what tmux holds:

```rust
use libtmux::tokio::{NewSession, Server};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Server::new()?;
    server
        .with_session(
            NewSession::new(format!("libtmux-create-{}", std::process::id()))
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let window = session.new_window("editor").await?;
                let pane = window.active_pane().await?.ok_or("window has no pane")?;
                pane.send_line("echo built").await?;
                assert_eq!(session.windows().await?.len(), 2);
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

`Server::new` uses `LIBTMUX_SOCKET_PATH`, then `LIBTMUX_SOCKET`, then lets
tmux choose its endpoint. Set a selector when you want a particular server. The
examples only kill their own scoped sessions; `Server::shutdown` closes the
client without killing the daemon. Tests can isolate that ordinary code by
setting its process environment before it starts.

The Tokio client awaits operations that contact tmux. Both clients can read
an existing creation receipt without another round trip.

## Is this for you?

Both clients expose live sessions, windows, window links, panes and attached
clients. Either can run plans, query snapshots and stream pane output. The
blocking client returns each result directly and exposes a blocking iterator
for output. The Tokio client lets you await those operations and poll an
asynchronous stream. [Public API comparison](crates/libtmux/docs/api-parity.md)

| You want to | Use |
| --- | --- |
| Drive tmux from synchronous Rust | [`libtmux`](crates/libtmux) with its default features |
| Await operations or consume an asynchronous output stream | [`libtmux`](crates/libtmux) with the `tokio` feature |
| Use both in one program | `libtmux` with both features, and `ServerConfig` to build each client |
| Filter sessions, windows or panes by their observed fields | Enable `query` for either client |
| Let an AI agent read and drive tmux | [`tmux-mcp`](crates/tmux-mcp) |
| Filter your own structs with the same grammar | [`libtmux-macros`](crates/libtmux-macros) |
| Load tmuxp workspaces from the command line, or build them from Rust | [`tmux-workspace`](crates/tmux-workspace) |

Not for you if you need Windows without WSL, because tmux does not run there.


## Work in panes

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
        .with_session(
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

                pane.send_line("echo $((6 * 7))").await?;
                assert_eq!(
                    pane.wait_for_text("42", Duration::from_secs(5)).await?,
                    PaneWait::Arrived
                );
                assert!(
                    pane.capture()
                        .await?
                        .iter()
                        .any(|line| line.as_bytes() == b"42")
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
    let server = Server::builder().config_file("/dev/null").build()?;
    let name = format!("libtmux-argv-{}", std::process::id());
    let seen = server.with_session(NewSession::new(name).program(program), |session| {
        let pane = session.panes()?.pop().ok_or("session has no pane")?;
        Ok::<_, Box<dyn std::error::Error>>(
            pane.wait_until(Duration::from_secs(5), |lines| {
                lines.iter().any(|line| line.as_bytes() == message.as_bytes())
            })?,
        )
    })?;
    server.shutdown()?;
    assert_eq!(seen, PaneWait::Arrived);
    Ok(())
}
```

Choose an absolute socket path in a fresh private directory. Run
`LIBTMUX_SOCKET_PATH="$socket" cargo run`. Remove the socket and directory
afterward. [Private socket setup and cleanup](crates/libtmux/README.md#create-and-clean-a-session)

Use `.program(program)` on `NewSession`, `NewWindow` and `SplitPane` in either
client. Plans accept it on `NewSession`, `NewWindow` and `SplitWindow`.
`Pane::respawn_program` and `Window::respawn_program` reuse the same builder.
Use `.command("…")` when the pane should interpret shell syntax.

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
                Ok::<_, Box<dyn std::error::Error>>(())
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
                            Ok::<_, libtmux::tokio::Error>(())
                        },
                    )
                    .await?;
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

With the `serde` feature an expression lowers to a [versioned JSON envelope], so
a CLI, a config file, or an MCP tool call can carry one.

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
                assert_eq!(editor.name().as_bytes(), b"editor");

                let later = editor.refreshed().await?;
                assert_eq!(later.name().as_bytes(), b"build");
                assert_eq!(editor.name().as_bytes(), b"editor");

                editor.refresh().await?;
                assert_eq!(editor.name().as_bytes(), b"build");
                Ok::<_, Box<dyn std::error::Error>>(())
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

A plan contains typed operations and references to objects that earlier steps
will create. The Tokio client submits the plan. Each acknowledged session
returns the same receipt as an immediate call.

### [`Planner::explain`]: chain commands, and see what each step costs

A plan, behind the `plan` feature, records commands without sending them. Ask a
planner how it would group them before anything runs:

- [`Planner::Sequential`] is one tmux process per command, and names the one
  that failed.
- [`Planner::Folding`] shares a process between neighbours that need no answer.
- [`Planner::Marked`] uses the same groups as [`Planner::Folding`]. A new pane
  supplies its ID before any input targets it.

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
                assert_eq!(Planner::Marked.steps(&plan).len(), 3);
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

                let result = server.run_plan(&plan, Planner::Marked).await?;
                assert!(result.is_complete());
                assert_eq!(result.dispatches(), Planner::Marked.steps(&plan).len());
                Ok::<_, Box<dyn std::error::Error>>(())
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
                        assert_eq!(name.as_bytes(), b"windows");
                        assert_eq!(value.as_bytes(), b"1");
                        println!("{} = {}", name.to_string_lossy(), value.to_string_lossy());
                        observed = true;
                        break;
                    }
                }

                assert!(observed, "the subscription ended before its first report");
                commands.unsubscribe("windows").await?;
                events.shutdown().await?;
                Ok::<_, Box<dyn std::error::Error>>(())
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

[`tmux-mcp`](crates/tmux-mcp) is a separate package: a Model Context Protocol
server over this API, read-biased, where every tool that changes state names
exactly what it changes.

```console
$ cargo install tmux-mcp --locked
```

See [its README](crates/tmux-mcp/README.md) for the tool list and for wiring
it into an MCP client.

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

A Model Context Protocol server over `libtmux`, read-biased: every tool that
changes state names what it changes.

[![tmux-mcp]][mcp-crate] [Tools][mcp-tools] · [API reference][mcp-api] ·
[docs.rs][mcp-docsrs] · [Connect a client][mcp-connect] · [Guide][mcp-guide]

Register it with Claude Code. [Its README][mcp-guide] covers the other
clients:

```console
$ claude mcp add tmux -- tmux-mcp
```

Offer only the read tools, on the tmux socket named `work`:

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
- **A refusal on two releases.** [`run_shell`] refuses on tmux 3.3a and 3.4,
  which drop the command's output.
- **Linux, including WSL.** macOS is best-effort.
- **Unix only.** Native Windows is unsupported, because tmux does not run
  there.

[Documentation](https://libtmux.org/en/rs/) ·
[API reference][libtmux-api] ·
[docs.rs][libtmux-docsrs] ·
[Design notes](crates/libtmux/docs/design.md) ·
[Changelog](CHANGELOG.md) ·
[Contributing](.github/CONTRIBUTING.md) ·
[AI policy](https://libtmux.org/en/meta/ai-policy/)

Licensed under [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT). Part of the
[libtmux.org](https://libtmux.org/) family alongside
[Python libtmux](https://github.com/tmux-python/libtmux).

[libtmux-api]: https://libtmux.org/en/rs/latest/reference/
[libtmux-docsrs]: https://docs.rs/libtmux/latest/libtmux/
[libtmux-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/README.md
[libtmux-examples]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux/examples
[macros-docsrs]: https://docs.rs/libtmux-macros/latest/libtmux_macros/derive.Filterable.html
[macros-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-macros/README.md#quick-start
[workspace-cli]: https://libtmux.org/en/rs/latest/workspace/cli/
[workspace-cli-load]: https://libtmux.org/en/rs/latest/workspace/cli/load/
[workspace-cli-freeze]: https://libtmux.org/en/rs/latest/workspace/cli/freeze/
[workspace-cli-import]: https://libtmux.org/en/rs/latest/workspace/cli/import/
[workspace-api]: https://libtmux.org/en/rs/latest/workspace/reference/
[workspace-docsrs]: https://docs.rs/tmux-workspace/latest/tmux_workspace/
[workspace-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-workspace/README.md
[mcp-tools]: https://libtmux.org/en/rs/latest/mcp/tools/
[mcp-api]: https://libtmux.org/en/rs/latest/mcp/reference/
[mcp-docsrs]: https://docs.rs/tmux-mcp/latest/tmux_mcp/
[mcp-connect]: https://libtmux.org/en/rs/latest/mcp/guides/connect-client/
[mcp-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/README.md
[tmux-support]: https://libtmux.org/en/tmux/guides/tmux-support/
[tmux-rc]: https://libtmux.org/en/tmux/guides/tmux-support/#release-candidates

[Typed field handles]: https://libtmux.org/en/rs/latest/reference/libtmux_core-query-filterable-filter_fields/
[versioned JSON envelope]: https://libtmux.org/en/rs/latest/reference/libtmux_core-query-filterexpr/
[Three switches]: https://libtmux.org/en/rs/latest/concepts/transports/
[Folding]: https://libtmux.org/en/rs/latest/reference/libtmux_core-plan-planner-folding/
[`Window::refresh`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-window-refresh/
[`Window::refreshed`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-window-refreshed/
[`Session`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-session/
[`Pane`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-pane/
[`Planner::explain`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-plan-planner-explain/
[`Planner::Sequential`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-plan-planner-sequential/
[`Planner::Folding`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-plan-planner-folding/
[`Planner::Marked`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-plan-planner-marked/
[`ControlMode::attach`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-control-controlmode-attach/
[`ControlSender::subscribe`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-control-controlsender-subscribe/
[`Server::over_control_mode`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-server-over_control_mode/
[Control mode]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-control-controlmode/
[`run_shell`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-server-run_shell/
[`Filterable`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-query-filterable/
[`libtmux::tokio::test::TestServer`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-test-testserver/
[`Filterable::filter_fields`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-query-filterable-filter_fields/
[`Pane::send_line`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-pane-send_line/
[`Window::split`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-window-split/
[`Pane::split`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-pane-split/
[`Pane::kill`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-pane-kill/
[`Pane::resize`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-pane-resize/
[`Window::resize`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-window-resize/
[`Pane::capture`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-pane-capture/
[`Pane::capture_with`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-pane-capture_with/
[`Window::kill`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-window-kill/
[`Session::kill`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-session-kill/
[`Server::kill`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-server-kill/
[`Session::set_option`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-session-set_option/
[`Session::typed_option`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-session-typed_option/
[`Session::set_hook`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-session-set_hook/
[`SessionTree`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-sessiontree/
[`WindowTree`]: https://libtmux.org/en/rs/latest/reference/libtmux_tokio-windowtree/
