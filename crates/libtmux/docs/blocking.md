<!-- libtmux-logo -->
<div align="center">
  <picture>
    <source srcset="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.svg" type="image/svg+xml">
    <img src="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.png" width="128" height="128" alt="libtmux for Rust">
  </picture>
</div>
<!-- /libtmux-logo -->

<div align="center">

# libtmux::blocking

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

Drive tmux synchronously against an explicit Unix socket.

</div>

`libtmux::blocking` is the default client of `libtmux`, and `libtmux::Server`
is the same type as `libtmux::blocking::Server`. The default `query` feature
lets you [filter panes and session trees](#filter-panes-and-session-trees) with
typed fields. It is subprocess-based and does not panic inside a Tokio runtime,
but calling it directly from an `async fn` blocks a runtime worker thread; use
`spawn_blocking` or `libtmux::tokio` there.

> Before `1.0.0`, breaking changes land only on minor releases (`0.x.0`);
> patch releases (`0.x.N`) stay backwards-compatible within the same minor
> series. The changelog marks each break.

**Contents** — [Create and clean a session](#create-and-clean-a-session) ·
[Test an interactive CLI](#test-an-interactive-cli) ·
[Filter panes and session trees](#filter-panes-and-session-trees) ·
[Subprocess cleanup](#confirm-ordinary-subprocess-cleanup) ·
[Watch pane bytes](#watch-pane-bytes) ·
[Read bytes or share a key](#read-pane-bytes-or-share-its-key) ·
[Windows, waits, and plans](#create-windows-wait-and-run-a-plan) ·
[Isolate a native test](#isolate-a-native-test)

## Create and clean a session

```console
$ cargo add libtmux
```

### Start a private server

`Server::temporary` starts a private daemon without sessions under `TMUX_TMPDIR`
(or the system temporary directory) and stops it when the guard shuts down or
drops. Use `Server::temporary_in` to pick a shorter directory when needed. The
server skips your tmux configuration, and its panes inherit your environment.

Save this as `src/main.rs`.

```rust,no_run
use libtmux::Server;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let guard = Server::temporary()?;
    let created = guard.server().new_session("build")?;
    println!("created session {}", created.session());
    guard.shutdown()?;
    Ok(())
}
```

```console
$ cargo run
```

`guard.shutdown()` stops the daemon and all its sessions, removes the socket
and reports any cleanup failure. Dropping the guard attempts the same cleanup
without reporting errors. Keep the root path short so the socket name fits.

### Keep a session running

On an existing server, `let session = server.new_session_handle("build")?;`
creates a detached session and reads its snapshot. Dropping the handle
leaves the session running. Call `session.kill()?` when you want it gone.

If you only need the IDs, `server.new_session("build")?` returns a receipt
without reading the snapshot. Keep it and call `server.inspect_session(&receipt)?`
later. If creation succeeded but inspection failed in `new_session_handle`,
use `error.creation_receipt()` to recover the session before creating another.

### Scope a session

[`Server::temporary`] owns a daemon for the duration of your program, and
[`Server::with_session`] creates a session, runs your code and kills only that
session. Its error retains both an operation failure and a cleanup failure
when both occur. (Use [`Server::at`] or [`Server::from_env`] when attaching to
a server that should outlive your program.)

<!-- blocking-example -->

```rust,no_run
use libtmux::blocking::{NewSession, Server};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    Server::with_temporary(|server| {
        server.with_session(
            NewSession::new("readme").command("exec sleep 30"),
            |session| {
                assert_eq!(session.name().as_bytes(), b"readme");
                assert_eq!(session.panes()?.len(), 1);
                Ok(())
            },
        )
    })?;
    println!("created and cleaned one session");
    Ok(())
}
```

<!-- /blocking-example -->

Run it directly:

```console
$ cargo run
```

It prints `created and cleaned one session`. `session.name()` returns a
byte-preserving [`TmuxText`] value: compare UTF-8 literals with `== "readme"`,
print it with `.display_lossy()`, or read exact bytes with `.as_bytes()`.
The scope kills its session and
private daemon even if reading the panes fails. When attaching to a shared
server where the session may already exist or creation receipts need manual
recovery, use [`Server::find_or_create_session`] (shown in
[the crate README](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/README.md));
for stale IDs, gone objects, and linked-window recovery, see
[the recover example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/recover.rs).

The [first script](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/first_script.rs) also waits for its pane to
print `ready` and captures the screen. Run it directly from a checkout.

```console
$ cargo run -p libtmux --example first_script
```

## Test an interactive CLI

Save this as `src/main.rs`. The test waits for the greeter to ask for a
name, types `Ada $HOME` and checks the whole reply. It presses Enter once the
reply appears, then checks the greeter's exit status.

<!-- blocking-cli-example -->

```rust,no_run
use libtmux::{NewSession, PaneExit, PaneProgram, PaneWait, Server};
use std::error::Error;
use std::time::Duration;

fn main() -> Result<(), Box<dyn Error>> {
    let timeout = Duration::from_secs(5);
    let guard = Server::temporary()?;
    let server = guard.server();
    let greeter = PaneProgram::new("/bin/sh")?.args([
        "-c",
        r#"
            printf 'Name?\n'
            IFS= read -r name || exit 1
            printf 'Hello, %s! Press Enter to exit.\n' "$name"
            read -r done || exit 1
            exit 37
        "#,
    ]);
    let request = NewSession::new("greeting-test").program(greeter);
    let test = server.try_with_session(request, |session| {
        let pane = session.panes()?.pop().ok_or("session has no pane")?;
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

        Ok::<_, Box<dyn Error>>(pane.wait_for_exit(timeout)?)
    });

    let status = match (test, guard.shutdown()) {
        (Ok(status), Ok(())) => status,
        failures => return Err(format!("CLI test and server shutdown {failures:?}").into()),
    };
    assert_eq!(status, PaneExit::Exited(37));
    println!("greeting test passed");
    Ok(())
}
```

<!-- /blocking-cli-example -->

Run it directly. `Server::temporary` starts an empty daemon with a private
socket and waits until it is ready, then stops and removes it on shutdown.

```console
$ cargo run
```

It prints `greeting test passed`. `with_session` handles session cleanup, and
`remain-on-exit` keeps the pane until the test reads its exit status.
`wait_for_exit` can also report a signal, a removed pane or an expired
deadline. The wait follows the pane ID. Respawning the pane between reads
can replace the exit report.

## Filter panes and session trees

Use `Pane::filter_fields()` to select active panes at least 80 columns wide.
Use `SessionTree::filter_fields()` to ask which sessions contain a window
named `build`. Fetch the rows once with `session.panes()?` or
`server.hierarchy()?`. Calling `.matching()` on those rows evaluates the
predicate in memory and makes no further tmux requests.

Run this program directly. It starts a private server, creates a
120-column window, splits it into two full-width panes, and queries the
result. The temporary scope stops the server and cleans up both panes.

<!-- blocking-query-example -->

```rust,no_run,ignore
use libtmux::blocking::query::{Filterable as _, QueryIteratorExt as _};
use libtmux::blocking::{NewSession, Pane, Server, SessionTree, SplitDirection, WindowTree};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    Server::with_temporary(|server| {
        server.with_session(
            NewSession::new("readme-query")
                .window_name("build")
                .size(120, 40),
            |session| {
                if let Some(window) = session.active_window()? {
                    window.split(SplitDirection::Below)?;
                }

                let panes = session.panes()?;
                let fields = Pane::filter_fields();
                let wide_active = fields.pane_active.eq(true).and(fields.pane_width.gte(80));
                let count = panes.iter().matching(&wide_active).count();
                println!("wide active panes: {count} of {}", panes.len());

                let tree = server.hierarchy()?;
                let sessions = SessionTree::filter_fields();
                let windows = WindowTree::filter_fields();
                let has_build = sessions.windows.any(windows.window.window_name.eq("build"));
                let found = tree
                    .iter()
                    .matching(&has_build)
                    .any(|row| row.session.id() == session.id());
                println!("session contains build: {found}");
                Ok(())
            },
        )
    })?;
    Ok(())
}
```

<!-- /blocking-query-example -->

```text
wide active panes: 1 of 2
session contains build: true
```

Turning off the default features of `libtmux` removes `query` along with
`blocking`, so enable both to use these traits. The imports live under
`libtmux::blocking::query`.

### Query application records

Enable `derive` to use the same predicates on your own records. This example
selects builds that needed another attempt. It runs without a tmux server.

<!-- blocking-derive-example -->

```rust,ignore
use libtmux::blocking::query::{Filterable as _, QueryIteratorExt as _};

#[derive(libtmux::blocking::Filterable)]
#[filterable(target = "build")]
struct Build {
    branch: String,
    attempts: u32,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let builds = [
        Build { branch: "main".into(), attempts: 1 },
        Build { branch: "release".into(), attempts: 3 },
    ];
    let fields = Build::filter_fields();
    let retried = builds.iter().matching(fields.attempts.gt(1)).exactly_one()?;
    assert_eq!(retried.branch, "release");
    Ok(())
}
```

<!-- /blocking-derive-example -->

## Confirm ordinary subprocess cleanup

[`Server::close_ordinary`] stops ordinary subprocess admission across every
clone and waits up to one second per call. Admitted requests keep their
existing deadlines and cancellation tokens. A successful close confirms that
their children have been reaped; it does not kill the tmux daemon.

After [`OperationError::CleanupPending`] (exposed via `Error::operation_error`),
call it again to check completion. The first cleanup failure is retained in a
bounded [`OperationError::Shutdown`] summary, including after the original
request has returned. New ordinary requests wrap [`OperationError::Closed`].

## Watch a tmux value

Enable `control-mode` and check
`server.daemon_version()?.has_behavior(&since::CONTROL_ACQUISITION)`
before attaching. Import `since` from `libtmux::blocking`. Call
`ControlMode::attach(server, session.id())?.split()` for a sender and a
reader, then subscribe with
`sender.subscribe("windows", &Subscription::Session, "#{session_windows}")`.
The first `SubscriptionChanged` event reports the current count.
Later events report changes. Both `name` and `value` are byte-preserving
[`TmuxText`] values without `Display`: print them with `value.display_lossy()`,
compare literals with `value == "1"`, or read raw bytes with
`value.as_bytes()`. Reading an event can block while the count stays the same.
Call `events.shutdown()?` to close the connection and check cleanup.

## Watch pane bytes

`Pane::stream_output` returns a blocking `control::PaneOutput` iterator.
It yields exact byte chunks, reports gaps without ending, then returns one
terminal error followed by exhaustion. `control::PaneOutput::snapshot`
passes buffered chunks to a callback before an independent capture; the grid
can overlap those chunks and does not establish output continuity.

Iteration waits while the pane is silent. Use `next_chunk_timeout` when a
CLI needs to return to its event loop. `PaneRead::TimedOut` leaves the
reader open. Pass `Duration::ZERO` to check buffered output without waiting.
The [pane output guide](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/pane-output.md#blocking)
shows how to apply one deadline across several reads.

## Read pane bytes or share its key

[`Server::capture`] takes the observed pane key and returns the viewport as
`Vec<u8>`. Write those bytes with `std::io::Write::write_all` to preserve them.
A key from another socket or a replaced daemon is refused.

The complete example on [`Server::capture`] takes an existing socket and
pane ID, observes the key and writes exact bytes without Tokio or mutation.
Save it as `src/main.rs` and pass the socket and pane to read:

```console
$ cargo run -- /absolute/path/to/socket '%0'
```

A pane key from this client can be passed directly to a Tokio capture on
the same socket. The [mixed-client program][mixed-client-program] enables
both client features and builds them from one `ServerConfig`.

[mixed-client-program]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/api_mixed.rs

## Create windows, wait and run a plan

Enable `plan` for the selected blocking client. This complete program starts
a private server, creates literal window names, waits for pane text,
and runs a folded plan. The temporary scope retires its session and server after success,
a failed operation or an unwinding body.

```console
$ cargo add libtmux --features plan
```

<!-- native-workflow-example -->

```rust,no_run,ignore
//! Start a private server, create windows, wait for pane text and run a folded plan.

use std::time::Duration;

use libtmux::blocking::{PaneWait, Server};
use libtmux::plan::{OperationValue, Plan, Planner, SendKeys, SplitWindow};
use libtmux::{CreatedPane, NewSession, NewWindow, SplitDirection, SplitPane};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    Server::with_temporary(|server| {
        server.with_session(
            NewSession::new("native-workflow")
                .size(120, 40)
                .command("exec sleep 30"),
            |session| {
                let window = session
                    .new_window(NewWindow::new("literal#{window_id}").command("exec sleep 30"))?;
                assert_eq!(window.name().as_bytes(), b"literal#{window_id}");
                let pane = window.split(
                    SplitPane::new(SplitDirection::Right)
                        .command("printf 'typed pane ready\\n'; exec sleep 30"),
                )?;
                assert_eq!(
                    pane.wait_for_text("typed pane ready", Duration::from_secs(5))?,
                    PaneWait::Arrived
                );
                assert_eq!(
                    pane.creation_receipt().map(CreatedPane::pane),
                    Some(pane.key())
                );

                let mut plan = Plan::new();
                let planned = plan.add(
                    SplitWindow::new(window.id().clone())
                        .direction(SplitDirection::Below)
                        .focus()
                        .command("exec sleep 30"),
                );
                plan.add(SendKeys::new(planned).text("literal#{pane_id}"));
                let result = server.run_plan(&plan, Planner::Folding)?;
                assert!(result.is_complete());
                let receipt = result.operations()[0].value();
                assert!(matches!(receipt, Some(OperationValue::CreatedPane(_))));
                if let Some(OperationValue::CreatedPane(receipt)) = receipt {
                    let bytes = server.capture(receipt.pane())?;
                    assert!(!bytes.is_empty());
                    server.kill_created_pane(receipt)?;
                }
                Ok(())
            },
        )
    })?;
    println!("native workflow");
    Ok(())
}
```

<!-- /native-workflow-example -->

Save it as `src/main.rs` and run it directly.
It prints `native workflow`.

```console
$ cargo run
```

The [standalone example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/native_workflow.rs) runs the same program
from a checkout.

## Isolate a native test

Enable `test-support` in a development dependency to own a foreground daemon,
private socket and configuration. The fixture sets `default-shell` and
`default-command` to `/bin/sh`. Close control clients opened through a separate
`Server` before shutting down the fixture.

```toml
[dev-dependencies]
libtmux = { version = "0.4.7", features = ["test-support"] }
```

```rust,ignore
use libtmux::blocking::test::TestServer;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let guard = TestServer::new()?;
    let session = guard.session("isolated")?;
    assert_eq!(session.name().as_bytes(), b"isolated");
    guard.shutdown()?;
    Ok(())
}
```

Explicit shutdown confirms child cleanup and removes the owned socket files;
dropping the guard forces cleanup without reporting its result.

[Changelog](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/CHANGELOG.md)

[`Server::at`]: #create-and-clean-a-session
[`Server::temporary`]: https://docs.rs/libtmux/latest/libtmux/blocking/struct.Server.html#method.temporary
[`Server::from_env`]: https://docs.rs/libtmux/latest/libtmux/blocking/struct.Server.html#method.from_env
[`Server::find_or_create_session`]: https://docs.rs/libtmux/latest/libtmux/blocking/struct.Server.html#method.find_or_create_session
[`Server::with_session`]: #create-and-clean-a-session
[`Server::capture`]: https://docs.rs/libtmux/latest/libtmux/blocking/struct.Server.html#method.capture
[`Server::close_ordinary`]: #confirm-ordinary-subprocess-cleanup
[`OperationError::CleanupPending`]: #confirm-ordinary-subprocess-cleanup
[`OperationError::Closed`]: #confirm-ordinary-subprocess-cleanup
[`OperationError::Shutdown`]: #confirm-ordinary-subprocess-cleanup
[`TmuxText`]: https://docs.rs/libtmux/latest/libtmux/struct.TmuxText.html
