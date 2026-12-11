<!-- libtmux-logo -->
<div align="center">
  <picture>
    <source srcset="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.svg" type="image/svg+xml">
    <img src="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.png" width="128" height="128" alt="libtmux for Rust">
  </picture>
</div>
<!-- /libtmux-logo -->

<div align="center">

# libtmux::tokio

[![CI]][actions] [![crates.io]][crate]
[![libtmux.org](https://img.shields.io/badge/docs-libtmux.org-0b7285)](https://libtmux.org/en/rs/)
[![License]][license] [![MSRV]][rust-1.85]

[CI]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml/badge.svg
[actions]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml
[crates.io]: https://img.shields.io/crates/v/libtmux.svg?label=libtmux
[crate]: https://crates.io/crates/libtmux
[MSRV]: https://img.shields.io/badge/rustc-1.85+-lightgray.svg
[rust-1.85]: https://blog.rust-lang.org/2025/02/20/Rust-1.85.0/
[License]: https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg
[license]: https://github.com/libtmux/libtmux-rs/blob/master/LICENSE-MIT

**Drive tmux from Rust: typed, async control over servers, sessions, windows,
and panes, with the `tokio` feature of `libtmux`.**

</div>

[Type into a pane][`Pane::send_line`] and [read what it printed][`Pane::capture`],
[wait][`Pane::wait_for_text`] for an answer instead of sleeping,
[find][`Server::hierarchy`] and [filter][`Filterable::filter_fields`] what a
server holds, and [hear about changes][`ControlSender::subscribe`] as tmux
makes them.

It suits tools that drive a terminal program, test suites that need a real
tmux, and agents that share a terminal.

> Before `1.0.0`, any release may change or remove exported identifiers.
> The changelog marks each break. Pin an exact version to keep using the
> release you tested.

See the [migration notes](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/migration.md) for the move from the retired
`libtmux-tokio` package. The `blocking` feature adds the synchronous client,
`libtmux::blocking`, without Tokio. [`libtmux-macros`][pkg-macros],
[`tmux-workspace`][pkg-workspace] and [`tmux-mcp`][pkg-mcp] are also in the
workspace, under [Packages](#packages).

**Contents** — [Quick start](#quick-start) ·
[Mixed-client checkout example](#run-the-mixed-example-on-an-isolated-socket) ·
[Where to start](#where-to-start) ·
[What tmux is made of](#what-tmux-is-made-of) ·
[Find things](#find-sessions-windows-and-panes) ·
[Type and wait](#type-into-a-pane-and-wait) ·
[Watch tmux](#watch-tmux-change) · [Filtering](#filtering) ·
[Failures](#failures-say-what-to-do-about-them) ·
[Choosing a transport](#choosing-how-commands-reach-tmux) ·
[Cancellation](#cancellation-and-shutdown) ·
[Raw commands](#when-the-typed-api-does-not-cover-it) ·
[Bytes](#text-from-tmux-is-bytes) · [Testing](#testing-against-real-tmux) ·
[Features](#features) · [Python libtmux](#if-you-know-the-python-libtmux) ·
[Packages](#packages) · [Leaves out](#what-it-leaves-out) ·
[Support](#support-and-status) · [Documentation](#documentation)

## Quick start

Connect to a running tmux server by passing its socket path. Add `libtmux`
with the `tokio` feature and without its default blocking client, then add a
Tokio runtime.

```console
$ cargo add libtmux --no-default-features --features tokio
```

```console
$ cargo add tokio --features rt,time
```

Without `blocking` there is no root `libtmux::Server`; name
`libtmux::tokio::Server`. Add `query` to the feature list to filter listings.

Save this as `src/main.rs`. It prints the session names and confirms client
cleanup. It borrows the daemon and leaves its sessions alone.

<!-- tokio-example -->

```rust,no_run
use std::io::{self, Write};
use libtmux::tokio::{Error, Server};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os().nth(1).ok_or("pass a socket path")?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let sessions = runtime.block_on(async {
        let server = Server::at(socket)?;
        Error::after_cleanup(server.sessions().await, server.shutdown().await)
    })?;
    let mut stdout = io::stdout().lock();
    for session in sessions {
        stdout.write_all(session.name().as_bytes())?;
        stdout.write_all(b"\n")?;
    }
    Ok(())
}
```

<!-- /tokio-example -->

Run `cargo run -- /path/to/socket` with an endpoint you already use. A
relative path is joined to the working directory. The program creates no daemon
or session and needs no `test-support` feature.

### Create a session

Save this service as `src/main.rs` and pass the same socket. It lists the
existing sessions, creates a session, waits for its pane to print `ready`
and captures the screen. The scope kills its session even if the wait fails.

Add these dependencies to `Cargo.toml`.

<!-- first-service-example -->

```toml
[dependencies]
libtmux = { version = "=0.2.0", default-features = false, features = ["tokio"] }
tokio = { version = "1.40", features = ["macros", "rt"] }
```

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
            let pane = session
                .panes()
                .await?
                .pop()
                .ok_or("the session has no pane")?;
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

With an existing session named `fixture`, it prints the following.

```text
existing: fixture
pane printed: ready
```

[The `first_service` example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/first_service.rs) runs the same
program from a checkout. To use a pane key from a blocking client, follow
[the mixed-client example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/README.md#use-both-clients).

[`Pane::send_line`] types a line and presses Enter, and [`Pane::capture`]
reads what the pane shows. Every method that reaches tmux is `async`. Reading a
snapshot you already hold is not, so walking it costs no round trips.

Commands run without a shell. Results keep stdout and stderr as raw bytes, so
decoding is your call.

It needs Rust 1.85 or newer and tmux 3.3a or newer, on a Unix host. [Release
candidates][tmux-rc] are not supported.

Against an older daemon, an operation returns
[`Error::UnsupportedTmuxVersion`] before it dispatches. Upgrade tmux and
restart its server.

Some operations need a newer tmux:

| Operation | tmux |
| --- | --- |
| Named-buffer deletion or rename | 3.4 |
| Capture flags `-T` and `-F` | 3.4 and 3.7 |
| Captured `run-shell` output | 3.5 |
| Control mode: attach, pane streams, subscriptions | 3.7 |

[The contract][contract-narrow] lists every operation a release refuses, and
what [a command nested in another command][contract-nested] can do to the
server. [The version check][contract-version] covers unrecognized versions and
failed probes.

Async operations need an entered Tokio runtime. The default executable is
`tmux`, found on the `PATH` captured when the [`Server`] is built; select
another with [`ServerBuilder::tmux_executable`].

## Run the mixed example on an isolated socket

Run `api_mixed` on a private socket. The shell records the daemon and session
IDs, checks that the program preserved them, then stops that daemon.

```sh
(
  set -eu
  mkdir -p /tmp/libtmux-rs-dev
  directory=$(mktemp -d /tmp/libtmux-rs-dev/mixed.XXXXXX)
  socket="$directory/socket"
  cleanup() {
    tmux -S "$socket" kill-server >/dev/null 2>&1 || return
    attempts=0
    while tmux -N -S "$socket" list-sessions >/dev/null 2>&1; do
      attempts=$((attempts + 1))
      [ "$attempts" -lt 100 ] || return 1
      sleep 0.01
    done
    rm -f "$socket"
    rmdir "$directory"
  }
  trap 'status=$?; cleanup || { echo "cleanup failed: $directory" >&2; exit 1; }; exit "$status"' EXIT
  tmux -S "$socket" -f /dev/null new-session -d -s fixture
  before=$(tmux -S "$socket" list-sessions -F '#{pid} #{start_time} #{session_id}')
  cargo run --quiet -p libtmux --example api_mixed --features tokio -- "$socket"
  [ "$(tmux -S "$socket" list-sessions -F '#{pid} #{start_time} #{session_id}')" = "$before" ]
)
```

It prints `mixed runtime`. The [standalone consumer manifest](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/api/consumer.toml)
selects only `blocking` and `tokio`; the reader needs no test fixture feature.

## Where to start

By what you came to do:

| I want to | Call | Shown in |
| --- | --- | --- |
| Make a session and tear it down | [`Server::with_session`] | `examples/scratch.rs` |
| Reach a session someone left running | [`Server::session`], [`Server::sessions`] | `examples/inspect.rs` |
| Find the pane my process is in | [`Pane::from_env`] | `examples/inspect.rs` |
| Add a window, split a pane | [`Session::new_window`], [`Pane::split`] | `examples/scratch.rs` |
| Type into a pane | [`Pane::send_line`], [`Pane::send_keys`], [`Pane::send_key_names`] | `examples/scratch.rs` |
| Read what a pane printed | [`Pane::capture`], [`Pane::capture_with`] | `examples/scratch.rs` |
| Wait for output rather than sleep | [`Pane::wait_for_text`], [`Pane::wait_for_quiet`] | `examples/scratch.rs` |
| Follow a pane as it writes | [`Pane::stream_output`] | [Pane output guide](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/pane-output.md#tokio) |
| Hear about changes as they happen | [`ControlMode::attach`], [`ControlSender::subscribe`] | `examples/watch.rs` |
| Select panes by a typed expression | [`Filterable::filter_fields`], [`QueryIteratorExt::matching`] | `examples/find.rs` |
| Send tmux something this crate has no method for | [`Server::cmd`] | below |
| Compare what each transport costs | [`plan::Plan`], [`plan::Planner`] | `examples/matrix.rs` |
| Clean up fixtures a killed run left | [`test::reap_abandoned_servers`] | `examples/sweep.rs` |
| Tell a gone object from a gone link | [`Error::is_object_gone`], [`Error::is_transient`] | `examples/recover.rs` |

Waiting needs no feature: [`Pane::wait_for_text`] and [`Pane::wait_for_quiet`]
are in the library. [`findings.md`][findings] records what they had to
survive.

## What tmux is made of

```text
Server ──┬── Session ──── Window ──── Pane
         └── Client ─────┘
```

| Type | Held by | Identified by | Notes |
| --- | --- | --- | --- |
| [`Server`] | a socket | its socket path | one daemon; [`Server::new`] passes tmux no socket unless one is named |
| [`Session`] | the server | `$0` | what a client attaches to |
| [`Window`] | *linked into* sessions | `@0` | one window can be linked into several sessions at once |
| [`Pane`] | exactly one window | `%0` | holds the process and the scrollback |
| [`Client`] | the server | its tty | attached to one session at a time |

[`Server::new`] and [`Server::builder`] choose the socket in this order:

1. The one you name in code: `Server::at(path)` or the builder. A relative path
   is joined to the working directory.
2. `LIBTMUX_SOCKET_PATH`, as `-S`.
3. `LIBTMUX_SOCKET`, as `-L`.
4. None: tmux picks, which is the server `TMUX` names inside tmux, else its
   default socket. `Server::from_env` names the `TMUX` socket as `-S` instead.

A window has one identity and several *links*:

- `window.link().unlink().await?` removes the placement at its observed
  session and index. The guard checks which window still occupies that index.
- [`Error::LinkGone`][error-linkgone] means the placement disappeared.
  [`Error::ObjectGone`][error-objectgone] means the window itself has gone.

## Find sessions, windows, and panes

### [`Server::hierarchy`]: the whole tree with three listings

[`Server::hierarchy`] first discovers the daemon generation, then gathers
sessions, windows, and panes with three listings fenced to it.

After the initial version check, an unbound handle uses four dispatches.
A bound handle reuses its generation and needs three. The count does not
grow with the number of objects.

A shared window appears at each linked session and index. Its panes carry
that placement and keep the same physical keys across links.

Use [`Server::sessions`] or [`Session::windows`][session-windows] for a
narrower listing. This example creates one session so the tree has something
to display even on a fresh socket. The snapshot remains readable after the
scope kills that session.

```rust
use libtmux::tokio::{NewSession, Server};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = format!("libtmux-hierarchy-{}", std::process::id());
    let server = Server::builder().socket_name(name.as_str()).build()?;
    let example = NewSession::new(name);
    let tree = server
        .with_session(example, async |_| server.hierarchy().await)
        .await?;
    for branch in tree {
        println!("{}", branch.session.name().to_string_lossy());
        for window in &branch.windows {
            println!("  {}", window.window.name().to_string_lossy());
            for pane in &window.panes {
                println!("    {pane}");
            }
        }
    }
    server.shutdown().await?;
    Ok(())
}
```

The accessors in the loop are not `async`: the result is a snapshot, so
reading names from it costs no round trips.

[`Server::sessions`] returns `Result<Vec<Session>>`:

- An unreachable tmux is an error. A running tmux with no sessions is an empty
  list.
- `sessions().await.unwrap_or_default()` suits a status line.
- A reconciler that reads "no sessions" from an outage would delete
  everything, so it should match on the error.

[The contract][contract-errors] has more.

## Type into a pane and wait

### [`Server::wait_for_channel`]: wait for work that announces itself

If the work can announce itself, [do not poll]. End it with
`tmux wait-for -S <channel>`, which [`Server::signal_channel`] sends, and wait
on that channel:

```rust
use libtmux::tokio::{ChannelWait, NewSession, Server};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = format!("libtmux-channel-{}", std::process::id());
    let server = Server::builder().socket_name(name.as_str()).build()?;
    server
        .with_session(
            NewSession::new(name)
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let channel = format!("build-done-{}", std::process::id());
                server.signal_channel(&channel).await?;
                match server
                    .wait_for_channel(&channel, Duration::from_secs(60))
                    .await?
                {
                    ChannelWait::Signalled => println!("the build ended"),
                    _ => println!("it is still going"),
                }
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

tmux keeps a signal nobody is waiting on, so the job finishing first does not
lose the race, and nothing polls. A wait that runs out of time keeps its client
on the channel, so the signal is there for the next wait.

It prints `the build ended`. Running out of time is an outcome
([`ChannelWait`]), and tmux being unreachable is an error.
[`examples/orchestrate.rs`][example-orchestrate] runs three jobs this way.

### [`Pane::wait_for_text`]: wait for text a pane prints

For a pane that was *not* written to announce itself, [`Pane::wait_for_text`]
does the same job without a channel:

```rust
use libtmux::tokio::{NewSession, PaneWait, Server};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = format!("libtmux-waiting-{}", std::process::id());
    let server = Server::builder().socket_name(name.as_str()).build()?;
    server
        .with_session(
            NewSession::new(name)
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let pane = session
                    .panes()
                    .await?
                    .into_iter()
                    .next()
                    .ok_or("session has no pane")?;
                // Input echo cannot satisfy the wait for the joined word.
                pane.send_line("printf '%s\\n' rea''dy").await?;
                assert_eq!(
                    pane.wait_for_text("ready", Duration::from_secs(10)).await?,
                    PaneWait::Arrived
                );
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

It prints nothing, and the assertion is the check: a wait that reached its
deadline still returns successfully, so [`PaneWait`] is the answer.

- **It looks before it sleeps,** so text already present is an answer rather
  than a wait.
- **It reads the scrollback with wrapped lines joined,** so output that
  scrolled away is still found and a needle spanning a wrap still matches.
- **It answers [`PaneWait::Dead`]** when the pane's process ends, rather than
  holding the deadline. The answer carries no text, and a pane whose process
  has ended is destroyed unless `remain-on-exit` is on, so there is usually
  nothing left to capture. Set `remain-on-exit` on the pane if you need its
  last output, then call [`Pane::capture`] after the `Dead` answer.

A tick is 120ms and costs a tmux process. The deadline above is for the
*condition*; the server's [`default_timeout`][default-timeout] bounds each
command.

[`Pane::wait_for_quiet`] waits for a pane to stop writing. `command_prompt` and
`display_menu` wait for a person, so the dispatch timeout is what ends them.

## Watch tmux change

### [`ControlSender::subscribe`]: have tmux watch a value

With `control-mode`, a subscription costs one connection rather than a process
per tick. tmux evaluates a format and reports it when its value changes. It
suits "how many windows are there now", not "did this line appear":

```rust
# #[cfg(feature = "control-mode")]
use libtmux::tokio::control::{ControlMode, Event, Subscription};
use libtmux::tokio::{NewSession, Server};

# #[cfg(not(feature = "control-mode"))]
# fn main() {}
# #[cfg(feature = "control-mode")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = format!("libtmux-watch-{}", std::process::id());
    let server = Server::builder().socket_name(name.as_str()).build()?;
    server
        .with_session(
            NewSession::new(name)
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

The first report arrives without anything having changed, so a subscription
reads the value as well as watching it. tmux coalesces reports to at most once
a second: a subscription says what a value became, and skips the steps between.

To follow a pane as it writes, use [`Pane::stream_output`].
[`examples/watch.rs`][example-watch] runs both.

## Filtering

### [`Filterable::filter_fields`]: a comparison that means nothing does not compile

[Typed field handles] build an expression without accepting an untyped field
name or value, so a comparison that has no meaning for a field does not
compile:

```rust
# #[cfg(feature = "query")]
use libtmux::tokio::query::{Filterable as _, QueryIteratorExt as _};
use libtmux::tokio::{NewSession, Pane, Server};

# #[cfg(not(feature = "query"))]
# fn main() {}
# #[cfg(feature = "query")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = format!("libtmux-query-{}", std::process::id());
    let server = Server::builder().socket_name(name.as_str()).build()?;
    server
        .with_session(
            NewSession::new(name)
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

A question about what a session *contains* needs the shape that holds its
windows, so [`SessionTree`] and [`WindowTree`] carry relations:

```rust
# #[cfg(feature = "query")]
use libtmux::tokio::query::{Filterable as _, QueryIteratorExt as _};
use libtmux::tokio::{NewSession, Server, SessionTree, WindowTree};

# #[cfg(not(feature = "query"))]
# fn main() {}
# #[cfg(feature = "query")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = format!("libtmux-relations-{}", std::process::id());
    let server = Server::builder().socket_name(name.as_str()).build()?;
    server
        .with_session(
            NewSession::new(name)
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

With `serde`, an expression lowers to a [versioned JSON envelope], so a CLI, an
MCP server, or a config file can carry one.

## Failures say what to do about them

### [`Error::kind`]: the decision a caller makes

[`Error`] has a variant per failure mode, and [`Error::kind`] reduces those to
the decision a caller makes:

- **[`Error::is_object_gone`]** is the branch most programs write, because an
  object disappearing is an ordinary race and the request was fine.
- **[`Error::is_transient`]** means the same call can be repeated without
  duplicating an effect. A timeout is `false`, because tmux may have completed
  the command before its caller stopped waiting.
- **[`Error::AfterEffect`]**, classified as [`ErrorKind::PartialEffect`], means
  tmux accepted one effect of a composed call before a later step failed.
  Replay may repeat the accepted effect.

```rust
use libtmux::tokio::{NewSession, Server};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = format!("libtmux-errors-{}", std::process::id());
    let server = Server::builder().socket_name(name.as_str()).build()?;
    server
        .with_session(
            NewSession::new(name)
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                match session.windows().await {
                    Ok(windows) => println!("{} windows", windows.len()),
                    Err(error) if error.is_object_gone() => println!("gone"),
                    Err(error) if error.is_transient() => println!("retry: {error}"),
                    Err(error) => return Err(error.into()),
                }
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

Against a healthy server the interesting arms do not run.
[`examples/recover.rs`][example-recover] compares `Server::window_links()`
before and after unlinking one index. The surviving links still reach the
same window and panes.
[The contract][contract-errors] has the details.

## Choosing how commands reach tmux

Control mode and chaining decide what a run costs and what it can prove.
The Tokio adapter can route a typed call through a subprocess or a control connection.

### What each one does

| Switch | Off (the default) | On |
| --- | --- | --- |
| **Control mode** | One tmux process per command | Eligible commands share a connection that also receives tmux notifications |
| **Chaining** | One tmux process per command | Neighbouring commands share one process, trading the ability to say which one failed |

The matrix runs six operations against a private tmux server, then counts the
panes and windows. This is one subprocess run. The wall times vary by machine.

<!-- example-output: matrix --package libtmux --all-features -- --baseline -->

```text
mode                     feature            dispatches processes      wall  attribution  query output
----------------------------------------------------------------------------------------------------------------------
async/sequential         plan                        6         7     19ms  per-command  2 panes, 2 windows, 2 active
async/folded             plan                        3         4     14ms  merged       2 panes, 2 windows, 2 active
async/marked-fold        plan                        3         4     13ms  merged       2 panes, 2 windows, 2 active

every mode built the same thing: true
dispatches ranged 3..6, processes ranged 4..7

the same failure, dispatched two ways:
  Sequential   1 dispatch(es) -> [Failed, Skipped]
  Folding      1 dispatch(es) -> [Unknown, Unknown]
  Sequential names the failing operation; Folding cannot, because tmux
  reports one status for the group whichever member failed.
```

Run `cargo run -p libtmux --all-features --example matrix` to include
control mode on a qualified daemon. The process count includes qualification
probes and the attached client.

### How to turn each one on

| Switch | Cargo feature | In code |
| --- | --- | --- |
| Async | none | already the default; every method is `async` |
| Control mode | `control-mode` | `ControlMode::attach(&server, session).await?` |
| Chaining, by hand | none | [`CommandChain::new(a).then(b)`], then `server.chain(chain).await?` |
| Chaining, by planner | `plan` | `server.run_plan(&plan, Planner::Folding).await?` |
| Never folding across your own work | `plan` | `Planner::steps_bounded(&plan, &boundaries)` |
| Per-command answers over one connection | `plan`, `control-mode` | `sender.run_plan(&plan).await?` |

### [`Server::over_control_mode`] shares an attached control client

The handle selects a transport before it submits a command. Numeric
projections and input commands can share the control client. Reading pane
contents or waiting on a channel uses an ordinary client on the same daemon.

```rust
# #[cfg(feature = "control-mode")]
use libtmux::tokio::control::ControlMode;
use libtmux::tokio::{NewSession, Server};

# #[cfg(not(feature = "control-mode"))]
# fn main() {}
# #[cfg(feature = "control-mode")]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = format!("libtmux-routed-{}", std::process::id());
    let server = Server::builder().socket_name(name.as_str()).build()?;
    server
        .with_session(
            NewSession::new(name)
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let version = server.daemon_version().await?;
                if !version.has_behavior(&libtmux::tokio::since::CONTROL_ACQUISITION) {
                    return Ok(());
                }
                let (commands, events) = ControlMode::attach(&server, session.id()).await?.split();
                let routed = server.over_control_mode(&commands).await?;
                let window = session.new_window("routed").await?;
                let pane = window.active_pane().await?.ok_or("window has no pane")?;
                let pane = routed.pane_by_id(pane.id()).await?.ok_or("pane has gone")?;
                pane.send_line("echo hello").await?;
                events.shutdown().await?;
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

An entire chain uses the ordinary route when any member can park the client,
return ambiguous text or require bytes outside a control line. Give it an
explicit target when it depends on the selected session or pane.

## Cancellation and shutdown

### [`ServerBuilder::default_timeout`]: every command is bounded

Each subprocess command runs in an isolated process group with a supervised
deadline, 30 seconds by default. Dropping the command future, reaching its
timeout, or shutting the server down signals the group.

The signal reaches the tmux client, and a command the server has already
received still runs. A dropped mutation may or may not have happened, and a
retry can repeat it.

### Dropping a future: a deadline for one call

Wrap a command in `tokio::time::timeout` to give its client a shorter deadline.
The example uses a named socket to keep its wait-for channel on a separate
daemon. Signalling the channel releases a wait that tmux has already received.

```rust
use libtmux::tokio::{Command, NewSession, Server};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = format!("libtmux-cancel-{}", std::process::id());
    let server = Server::builder()
        .socket_name(socket)
        .config_file("/dev/null")
        .build()?;
    server
        .with_session(
            NewSession::new("deadline")
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let bounded = tokio::time::timeout(
                    Duration::from_millis(400),
                    server.cmd(Command::new("wait-for").arg("ready")),
                )
                .await;
                server.signal_channel("ready").await?;
                assert!(bounded.is_err());
                assert_eq!(session.windows().await?.len(), 1);
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

### [`Server::shutdown()`]: end everything

It cancels active ordinary subprocess work and persistent control connections,
rejects later commands and attaches, and waits for [`Server::with_session`]
cleanup. Drop outstanding session scope futures or let their callbacks finish,
then await shutdown before tearing the runtime down.
[The contract][contract-cancellation] has the control-mode details.

## When the typed API does not cover it

### [`Server::cmd`]: any tmux command, through the same machinery

tmux has more commands than this crate has methods, and a method can be
narrower than the command behind it. [`Server::cmd`] uses the same transport
and timeout as typed calls. A tmux refusal remains a nonzero
[`CommandResult`], so check `success()`; version guards and transport failures
return `Err`:

```rust
use libtmux::tokio::{Command, NewSession, Server};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let name = format!("libtmux-command-{}", std::process::id());
    let server = Server::builder().socket_name(name.as_str()).build()?;
    server
        .with_session(
            NewSession::new(name)
                .size(120, 40)
                .command("exec /bin/sh"),
            async |session| {
                let pane = session
                    .panes()
                    .await?
                    .into_iter()
                    .next()
                    .ok_or("session has no pane")?;
                let result = server
                    .cmd(
                        Command::new("copy-mode")
                            .arg("-q")
                            .arg("-t")
                            .arg(pane.id().to_string()),
                    )
                    .await?;
                if let Some(error) = result.refusal_for("copy-mode") {
                    return Err(error.into());
                }
                let version = server
                    .cmd(Command::new("display-message").arg("-p").arg("#{version}"))
                    .await?;
                if let Some(error) = version.refusal_for("display-message") {
                    return Err(error.into());
                }
                assert!(!version.stdout().is_empty());
                Ok::<_, Box<dyn std::error::Error>>(())
            },
        )
        .await?;
    server.shutdown().await?;
    Ok(())
}
```

A command you needed here is worth reporting: `tmux-mcp` and `tmux-workspace`
use this crate from outside it, and when either reaches for `cmd` that counts
as a gap in the API.

## Text from tmux is bytes

### [`TmuxText`]: names, titles, and contents as bytes

tmux permits names, titles, and pane contents that are not valid UTF-8, so they
arrive as [`TmuxText`] rather than `String`. There is no implicit conversion:

```rust
use libtmux::tokio::TmuxText;

let text = TmuxText::from("editor");

assert_eq!(text.as_bytes(), b"editor");
assert_eq!(text.as_str(), Ok("editor"));
assert_eq!(text.to_string_lossy(), "editor");
```

## Testing against real tmux

### [`TestServer`]: a private tmux per test

`test-support` exports [`libtmux::tokio::test::TestServer`], the same guard this
crate's own suite uses. Enable the feature in your development dependencies.

```toml
[dev-dependencies]
libtmux = { version = "0.2.0", default-features = false, features = ["tokio", "test-support"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Each guard owns a tmux child on a private socket with an empty config, so tests
cannot reach your real server or each other.

The guard owns both the foreground daemon and its socket files. Explicit
shutdown confirms that both are gone:

```rust,ignore
use libtmux::tokio::test::TestServer;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let guard = TestServer::new().await?;
    let socket = guard.server().socket_path().to_path_buf();
    let session = guard.session("isolated").await?;
    assert_eq!(session.name().as_bytes(), b"isolated");
    guard.shutdown().await?;
    assert!(!socket.exists());
    Ok(())
}
```

- `shutdown().await` closes escaped clients, waits the daemon, and reports
  cleanup failures.
- `Drop` cleans up best-effort, even after the runtime has ended.

There is no mock and no replay mode: a test here talks to tmux, because what
tmux answers is the thing under test. CI needs tmux installed, which on a
GitHub Actions Ubuntu runner is one step:

```yaml
- run: sudo apt-get install -y --no-install-recommends tmux
```

[`LIBTMUX_TEST_TMUX`][contract-test-guard] points the guard at a specific
build when one release matters. [The contract][contract-test-guard] lists what
the guard isolates.

## Features

`libtmux` turns on `blocking` and `query` by default. A Tokio-only service
sets `default-features = false` and names `tokio`, plus `query` when it filters
listings. `full` turns on every capability below, so a caller who wants them
all does not have to list them.

| Feature | What it adds |
| --- | --- |
| `tokio` | This client, `libtmux::tokio`. Additive: the root `Server` stays the blocking one |
| `blocking` | The synchronous client, `libtmux::blocking`, and the root `Server`. On by default; it adds no Tokio |
| `query` | Typed filter expressions over listings. On by default |
| `plan` | Recording tmux work before running it, and choosing what it costs |
| `control-mode` | One persistent tmux connection, so the server reports changes as they happen rather than being polled |
| `derive` | `#[derive(Filterable)]`, for filtering your own structs with the same expressions |
| `serde` | Versioned serialization for [`FilterExpr<T>`], for sending expressions over a wire |
| `schema` | JSON Schema for serialized plans and portable filter expressions |
| `tracing` | Sanitized command instrumentation: a `tmux_command` span per dispatch |
| `test-support` | The real-tmux test guard, for your own tests |
| `full` | Every capability above, but not `test-support` |

A program that needs both clients enables `blocking` and `tokio` together and
builds them from one `ServerConfig`. Write `libtmux::blocking::` or
`libtmux::tokio::` in full there, because a blocking `sessions()?` also compiles
inside an `async fn`, where it blocks the runtime thread.

## If you know the Python libtmux

This is a port, with the same object model: a server holding sessions, windows
linked into them, and panes inside those. Four things differ:

| | Python `libtmux` | this crate |
| --- | --- | --- |
| Calling | synchronous throughout | `async` throughout on Tokio |
| Pane text | `capture_pane` returns `list[str]` | [`Pane::capture`] returns [`TmuxText`], which keeps bytes no `String` would hold |
| Filtering | `QueryList` lives in `_internal` | `query` is public, and field handles are generated per type |
| Transport | one tmux process per command | the same by default, plus control mode and command chaining |

Waiting differs too. Python keeps `retry_until` in a test helper, so production
code writes its own loop. [`Pane::wait_for_text`] and [`Pane::wait_for_quiet`]
are in this library and need no feature.

## Packages

### [`libtmux`](https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux)

This crate: the async tmux client and object model as `libtmux::tokio`, the
native blocking client as `libtmux::blocking`, and the shared domain types.
[`examples/`][libtmux-examples] holds longer programs.

[API reference][libtmux-api] · [Source examples][libtmux-examples]

### [`libtmux-macros`](https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux-macros)

`#[derive(Filterable)]`: your own structs take the same typed queries as tmux
objects. The `derive` feature re-exports it.

[API reference][macros-docsrs] · [Guide][macros-guide]

```rust
# // `derive` is an optional feature, so the example is compiled only when it
# // is on.
# #[cfg(feature = "derive")]
# {
use libtmux::tokio::query::{Filterable as _, QueryIteratorExt as _};

#[derive(libtmux::tokio::Filterable)]
#[filterable(target = "job")]
struct Job {
    name: String,
    attempts: u32,
}

let jobs = [
    Job { name: "build".into(), attempts: 3 },
    Job { name: "deploy".into(), attempts: 1 },
];

let fields = Job::filter_fields();
let retried = fields.name.starts_with("bui").and(fields.attempts.gt(2));

assert_eq!(jobs.iter().matching(&retried).count(), 1);
# }
```

### [`tmux-workspace`](https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-workspace)

A native tmuxp, as one binary with no Python: it loads workspace files, freezes
running sessions back into them, and imports tmuxinator and teamocil projects.

[Command reference][workspace-cli] · [API reference][workspace-api] ·
[docs.rs][workspace-docsrs] · [Guide][workspace-guide]

```console
$ cargo install tmux-workspace --locked
```

Build the session a workspace file describes, and attach to it:

```console
$ tmux-workspace load ./dev.yaml
```

Save a running session back to a file:

```console
$ tmux-workspace freeze dev -o dev.yaml
```

### [`tmux-mcp`](https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-mcp)

A Model Context Protocol server over this crate, read-biased: every tool that
changes state names what it changes.

[Tools][mcp-tools] · [API reference][mcp-api] · [docs.rs][mcp-docsrs] ·
[Connect a client][mcp-connect] · [Guide][mcp-guide]

```console
$ cargo install tmux-mcp --locked
```

Register it with Claude Code. [The guide][mcp-guide] covers the other clients:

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

- **A mock or a replay mode.** A test talks to a real tmux, because what tmux
  answers is the thing under test. [`TestServer`] makes that cheap.
- **Blocking calls on this client.** `libtmux::blocking` is the synchronous
  client, and the [`libtmux` README](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/README.md)
  shows both.
- **Text decoding.** Names, titles, and pane contents arrive as
  [`TmuxText`] bytes, and the caller decides how to decode them.
- **A default control-mode transport.** [Control mode][`Server::over_control_mode`]
  is a connection you attach and route through, and ordinary calls stay one
  process each.
- **Native Windows.** tmux is unavailable there; WSL works.

## Support and status

- **Rust 1.85 or newer.** A raise is a minor version, named in the changelog.
- **tmux 3.3a or newer.** See the [supported releases][tmux-support].
  [Release candidates][tmux-rc] are not supported.
- **Linux, including WSL.** macOS is best-effort.
- **Unix only.** Native Windows is unsupported, because tmux does not run
  there.

## Documentation

| | |
| --- | --- |
| `cargo doc --locked -p libtmux --all-features --open` | Browse the API and examples from this checkout |
| [Published Rust reference][libtmux-api] | Browse the released API and its guides on libtmux.org |
| [`tokio-design.md`][design] | Why the crate is shaped the way it is: the transport, the snapshot and format boundary, the query grammar, the test guard, and the compatibility lanes |
| [`findings.md`][findings] | Every tmux defect and platform surprise the crate works around, each with the tmux releases it holds for and what the crate does |
| [`contracts.md`][contracts] | What the crate promises: the version check, deadlines, errors, and the test guard |
| [`migration.md`](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/migration.md) | Moving from an earlier release |
| [`CHANGELOG.md`](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/CHANGELOG.md) | What each release of `libtmux` changed; the [main changelog](https://github.com/libtmux/libtmux-rs/blob/master/CHANGELOG.md) holds what spans crates |
| [`examples/`][libtmux-examples] | Programs that run and clean up after themselves |

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/LICENSE-APACHE)
or [MIT license](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/LICENSE-MIT) at your option.

[design]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/tokio-design.md
[findings]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/findings.md
[contracts]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/contracts.md
[contract-version]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/contracts.md#the-tmux-version-check
[contract-narrow]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/contracts.md#operations-with-narrower-requirements
[contract-nested]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/contracts.md#commands-nested-in-another-command
[tmux-support]: https://libtmux.org/en/tmux/guides/tmux-support/
[tmux-rc]: https://libtmux.org/en/tmux/guides/tmux-support/#release-candidates
[contract-cancellation]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/contracts.md#deadlines-cancellation-and-shutdown
[contract-errors]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/contracts.md#errors
[contract-test-guard]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/contracts.md#the-test-guard
[example-orchestrate]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/orchestrate.rs
[example-watch]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/watch.rs
[example-recover]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/recover.rs
[pkg-macros]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux-macros
[pkg-workspace]: https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-workspace
[pkg-mcp]: https://github.com/libtmux/libtmux-rs/tree/master/crates/tmux-mcp
[error-linkgone]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-linkgone/
[error-objectgone]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-objectgone/
[session-windows]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-session-windows/
[default-timeout]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-serverbuilder-default_timeout/
[libtmux-api]: https://libtmux.org/en/rs/latest/reference/
[libtmux-examples]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux/examples/
[macros-docsrs]: https://docs.rs/libtmux-macros/latest/libtmux_macros/derive.Filterable.html
[macros-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-macros/README.md
[workspace-cli]: https://libtmux.org/en/rs/latest/workspace/cli/
[workspace-api]: https://libtmux.org/en/rs/latest/workspace/reference/
[workspace-docsrs]: https://docs.rs/tmux-workspace/latest/tmux_workspace/
[workspace-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-workspace/README.md
[mcp-tools]: https://libtmux.org/en/rs/latest/mcp/tools/
[mcp-api]: https://libtmux.org/en/rs/latest/mcp/reference/
[mcp-docsrs]: https://docs.rs/tmux-mcp/latest/tmux_mcp/
[mcp-connect]: https://libtmux.org/en/rs/latest/mcp/guides/connect-client/
[mcp-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/tmux-mcp/README.md

[`Error::UnsupportedTmuxVersion`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-unsupportedtmuxversion/
[`Server`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server/
[`ServerBuilder::tmux_executable`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-serverbuilder-tmux_executable/
[`FilterExpr<T>`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-query-filterexpr/
[`Server::cmd`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-cmd/
[`Server::new`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-new/
[`Server::builder`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-builder/
[`Server::with_session`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-with_session/
[`Server::session`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-session/
[`Server::sessions`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-sessions/
[`Pane::from_env`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-from_env/
[`Session::new_window`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-session-new_window/
[`Pane::split`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-split/
[`Pane::send_line`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-send_line/
[`Pane::send_keys`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-send_keys/
[`Pane::send_key_names`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-send_key_names/
[`Pane::capture`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-capture/
[`Pane::capture_with`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-capture_with/
[`Pane::wait_for_text`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-wait_for_text/
[`Pane::wait_for_quiet`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-wait_for_quiet/
[`Pane::stream_output`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane-stream_output/
[`ControlMode::attach`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-control-controlmode-attach/
[`ControlSender::subscribe`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-control-controlsender-subscribe/
[`Filterable::filter_fields`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-query-filterable-filter_fields/
[`QueryIteratorExt::matching`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-query-queryiteratorext-matching/
[`plan::Plan`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-plan-plan/
[`plan::Planner`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-plan-planner/
[`test::reap_abandoned_servers`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-test-reap_abandoned_servers/
[`Error::is_object_gone`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-is_object_gone/
[`Error::is_transient`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-is_transient/
[`PaneWait`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-panewait/
[`PaneWait::Dead`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-panewait-dead/
[do not poll]: https://libtmux.org/en/rs/latest/topics/waiting-and-retry/
[`Server::over_control_mode`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-over_control_mode/
[`Server::wait_for_channel`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-wait_for_channel/
[`Server::signal_channel`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-signal_channel/
[`ChannelWait`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-channelwait/
[`Session`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-session/
[`Window`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-window/
[`Pane`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-pane/
[`Client`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-client/
[`Server::hierarchy`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-hierarchy/
[Typed field handles]: https://libtmux.org/en/rs/latest/concepts/queries/
[`SessionTree`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-sessiontree/
[`WindowTree`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-windowtree/
[versioned JSON envelope]: https://libtmux.org/en/rs/latest/reference/libtmux_core-query-filterexpr/
[`TmuxText`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-tmuxtext/
[`Error`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error/
[`Error::kind`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-kind/
[`Error::AfterEffect`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-aftereffect/
[`ErrorKind::PartialEffect`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-errorkind-partialeffect/
[`ServerBuilder::default_timeout`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-serverbuilder-default_timeout/
[`Server::shutdown()`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-shutdown/
[`libtmux::tokio::test::TestServer`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-test-testserver/
[`TestServer`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-test-testserver/
[`CommandChain::new(a).then(b)`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-commandchain/
[`CommandResult`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-commandresult/
