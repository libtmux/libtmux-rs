<!-- libtmux-logo -->
<div align="center">
  <picture>
    <source srcset="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.svg" type="image/svg+xml">
    <img src="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.png" width="128" height="128" alt="libtmux for Rust">
  </picture>
</div>
<!-- /libtmux-logo -->

<div align="center">

# libtmux

[![crates.io]][crate] [![docs.rs]][docs] [![MSRV]][rust-1.85]
[![libtmux.org](https://img.shields.io/badge/docs-libtmux.org-0b7285)](https://libtmux.org/en/rs/)

[crates.io]: https://img.shields.io/crates/v/libtmux.svg?label=libtmux
[crate]: https://crates.io/crates/libtmux
[docs.rs]: https://img.shields.io/docsrs/libtmux
[docs]: https://docs.rs/libtmux
[MSRV]: https://img.shields.io/badge/rustc-1.85+-lightgray.svg
[rust-1.85]: https://blog.rust-lang.org/2025/02/20/Rust-1.85.0/

Drive tmux with a native blocking or Tokio client.

</div>

The default `libtmux::blocking::Server` creates sessions and windows, splits
panes, sends text and named keys, waits for output and captures pane contents.
Enable `plan` to run a plan through that client. For async applications, enable
`tokio` and use `libtmux::tokio::Server`. Both clients accept the same pane
keys and creation receipts. Disabling default features leaves the shared
domain types available on their own.

## Create and clean a session

Add `libtmux` to use the default blocking client.

```console
$ cargo add libtmux@0.2.0-alpha.1
```

[`blocking::Server::at`][server-at] binds the client to your socket. Save this
as `src/main.rs`; it creates a detached session, reads its panes and
kills the session. The reader code and its normal dependencies need no Tokio.

[server-at]: https://libtmux.org/en/rs/latest/reference/libtmux_blocking-server-at/

<!-- blocking-example -->

```rust,no_run
use libtmux::{NewSession, blocking::Server};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os().nth(1).ok_or("pass an absolute socket path")?;
    let server = Server::at(socket)?;
    server.with_session(
        NewSession::new("readme").command("exec sleep 30"),
        |session| {
            assert_eq!(session.name().as_bytes(), b"readme");
            assert_eq!(session.panes()?.len(), 1);
            Ok::<_, libtmux::Error>(())
        },
    )?;
    server.shutdown()?;
    println!("created and cleaned one session");
    Ok(())
}
```

<!-- /blocking-example -->

Pass an absolute socket path in a private directory you own. These commands
choose a separate endpoint for this program:

```console
$ mkdir -p /tmp/libtmux-rs-dev
```

```console
$ directory=$(mktemp -d /tmp/libtmux-rs-dev/readme.XXXXXX)
```

```console
$ cargo run -- "$directory/socket"
```

It prints `created and cleaned one session`. The scope kills its session even
if reading the panes fails. It also cleans up a verified creation receipt
when creation reports a later failure. After the example succeeds, remove
the socket left by tmux and its private directory:

```console
$ rm -f -- "$directory/socket" && rmdir -- "$directory"
```

### Capture with both clients

The [mixed-client program](examples/api_mixed.rs) creates a session with the
blocking client and passes its pane key to Tokio for capture. The program
accepts an absolute socket path and removes only its own verified session.
It also recovers a verified receipt from a creation error before cleanup.
It preserves an operation failure together with any cleanup failure.

Run the reader on a private socket. The shell records the daemon and session IDs,
checks that the reader preserved them, then stops that daemon.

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

It prints `mixed runtime`. The [standalone consumer manifest](examples/api/consumer.toml)
selects only `blocking` and `tokio`; the reader needs no test fixture feature.

## Run an owned terminal program

On a connected tmux 3.8 daemon, `Server::run_program` runs a literal
`PaneProgram` in a detached session and returns its exit and final visible
screen. Both clients use the same request, status and screen types.

Use `Server::spawn_program` to keep the owner while you type or resize the
terminal. A wait can time out or be cancelled without stopping the program.
Use the owner's `cleanup` method to confirm that tmux removed its terminal.
A replacement application or daemon fails the ownership checks. On Linux
the client needs access to the daemon's terminal through `/proc`.

The [owned program example][owned-program-example] collects status 7 and the
last UTF-8 line, then resizes another terminal and submits a line of input.
Run it with a private socket on which tmux 3.8 is already running.

```console
$ cargo run -p libtmux --features tokio --example owned_program -- "$socket"
```

Both output streams share a PTY. The final screen contains the visible rows,
subject to geometry and capture limits. Stream observation uses the existing
pane controls and can miss bytes under backpressure or at exit. A working
directory is resolved on the tmux host. A stopped caller or Tokio runtime
can leave its pane behind. Terminal ownership gives no filesystem or process
confinement, and detached descendants may survive a terminal hangup.

[owned-program-example]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/owned_program.rs

`run_application.rs` starts its own private server on tmux 3.8 or newer
and verifies a program's exit status and final screen.

```console
$ cargo run --locked -p libtmux --features tokio --example run_application
```

## Describe a session

`NewSession` describes what to create. Constructing it performs no I/O.
A plain name reaches tmux literally, including a `#` in a branch name.

```rust
use libtmux::NewSession;

let request = NewSession::new("issue#185").window_name("editor").size(120, 40);
let operands = request.operands(NewSession::RECEIPT_FORMAT);
assert!(operands.iter().any(|arg| arg.as_os_str() == "issue##185"));
```

Use `libtmux-core` directly when recording requests or decoding tmux output
offline. A blocking-only application can depend on `libtmux` with the
defaults. A Tokio application can enable only `tokio` or combine both
drivers in one process.

[Architecture decision](docs/adr/0001-native-blocking-and-tokio.md) ·
[Migration guide](docs/migration.md) ·
[Versioned Rust guide](https://libtmux.org/en/rs/)

> Before `1.0.0`, any release may change or remove exported identifiers.
> The changelog marks each break. Pin an exact version to keep using the
> release you tested.

## Create windows, wait and run a plan

Enable `plan` for the selected blocking client. This complete program takes
an absolute socket path, creates literal window names, waits for pane text,
and runs a marked plan. The session scope removes its session after success,
a failed operation or an unwinding body. The plan's typed pane receipt also
supports generation-guarded cleanup.

<!-- native-workflow-example -->

```rust,no_run
# #[cfg(feature = "plan")]
# mod native_example {
//! Create windows, wait for pane text and run a marked plan.

use std::time::Duration;

use libtmux::blocking::{PaneWait, Server};
use libtmux::plan::{OperationValue, Plan, Planner, SendKeys, SplitWindow};
use libtmux::{CreatedPane, Error, NewSession, NewWindow, SplitDirection, SplitPane};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute socket path")?;
    let server = Server::at(socket)?;
    server.with_session(
        NewSession::new("native-workflow")
            .size(120, 40)
            .command("exec sleep 30"),
        |session| -> Result<(), Error> {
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
            let result = server.run_plan(&plan, Planner::Marked)?;
            assert!(result.is_complete());
            let receipt = result.operations()[0].value();
            assert!(matches!(receipt, Some(OperationValue::CreatedPane(_))));
            if let Some(OperationValue::CreatedPane(receipt)) = receipt {
                let _ = server.capture(receipt.pane())?;
                server.kill_created_pane(receipt)?;
            }
            Ok(())
        },
    )?;
    server.shutdown()?;
    println!("native workflow");
    Ok(())
}
# }
# fn main() {}
```

<!-- /native-workflow-example -->

It prints `native workflow`. The reader has no Tokio or test-support dependency.

## Isolate a native test

Add `libtmux` as a development dependency.
Its `test-support` feature provides a private socket, configuration and foreground
daemon for each fixture.

```toml
[dev-dependencies]
libtmux = { version = "0.2.0-alpha.1", features = ["test-support"] }
```

Save this program as `examples/isolated.rs` and run `cargo run --example isolated`.

```rust,no_run
# #[cfg(feature = "test-support")]
# mod native_fixture_example {
use libtmux::blocking::test::TestServer;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let guard = TestServer::new()?;
    let session = guard.session("isolated")?;
    assert_eq!(session.name().as_bytes(), b"isolated");
    guard.shutdown()?;
    Ok(())
}
# }
# fn main() {}
```

`LIBTMUX_TEST_TMUX` selects the fixture binary. `TestServer::builder` can
set an executable, limits and lifecycle timeout for one fixture. Explicit
shutdown confirms child cleanup and removes the owned socket files; dropping
the guard forces cleanup without reporting its result.

[Changelog](CHANGELOG.md)
