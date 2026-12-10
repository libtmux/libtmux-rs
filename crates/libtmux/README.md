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

`libtmux::Server` is the native blocking client. It creates sessions and
windows, splits panes, sends text and named keys, waits for output and captures
pane contents. Enable `plan` to run a plan through it. For async applications,
enable `tokio` and use `libtmux::tokio::Server`. Both clients accept the same
pane keys and creation receipts, and one `ServerConfig` builds either.
Disabling default features leaves the shared domain types available on their
own.

## Inspect a running server

Add `libtmux` to use the default blocking client. It needs no async runtime.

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

## Create a session and read its pane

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

Run it as above, or on a private socket as the next section does. With one
existing session named `fixture`, it prints:

```text
existing: fixture
pane printed: ready
```

## Test an interactive CLI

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

## Use the Tokio client

For an async application, enable `tokio`. A service that does not need the
blocking client can turn the default features off, and then has no root
`libtmux::Server`:

```console
$ cargo add libtmux --no-default-features --features tokio
```

```console
$ cargo add tokio --features macros,rt
```

<!-- first-service-example -->

```rust,no_run
# #[cfg(feature = "tokio")]
# mod service {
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
# }
# fn main() {}
```

<!-- /first-service-example -->

With one existing session named `fixture`, the program prints the same two
lines as the blocking one.

`libtmux::tokio::Server::at` has the blocking client's defaults: a 30-second
request deadline, 32 MiB of stdout and 1 MiB of stderr per command. It returns
`libtmux::Error`.

## Use both clients

`ServerConfig::at(socket)` collects the socket and limits once. `.blocking()?`
and `.tokio()?` each build a client from it.

This program creates a session with the blocking client and hands the pane's
`PaneKey` to the Tokio client, which waits for the pane and reads it. The
blocking scope kills the session afterwards, on success or failure.

```rust,no_run
# #[cfg(feature = "tokio")]
# mod mixed {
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
# }
# fn main() {}
```

It prints `mixed runtime`.

Write `libtmux::blocking::` or `libtmux::tokio::` paths in full when one
program holds both, because a blocking `sessions()?` also compiles inside an
`async fn`. The [mixed-client program](examples/api_mixed.rs) hands over a
creation receipt's pane key instead.

| Task | Blocking | Tokio |
| --- | --- | --- |
| Capture the screen | `server.capture(key)?` | `server.capture(key).await?` |
| Get a pane handle | `server.pane_by_key(key)?` | `server.pane_by_key(key).await?` |

Both calls check the daemon that supplied the key.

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

It prints `mixed runtime`. The [standalone consumer manifest](examples/api/consumer.toml)
selects only `blocking` and `tokio`; the reader needs no test fixture feature.

## Read output as it arrives

`Pane::stream_output` needs the `control-mode` feature and tmux 3.7 or newer.
The blocking client returns an iterator of byte chunks:

```rust,no_run
# #[cfg(feature = "control-mode")]
# mod stream {
//! Read a pane's output as it arrives, through a blocking iterator.
//!
//! Needs the `control-mode` feature and tmux 3.7 or newer.

use std::error::Error;

use libtmux::{NewSession, Server};

fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    let request = NewSession::new("stream-output").command("exec cat");
    let received = server.with_session(request, |session| -> Result<_, Box<dyn Error>> {
        let pane = session.panes()?.pop().ok_or("the session has no pane")?;
        let mut output = pane.stream_output()?;
        pane.send_line("streamed")?;
        let mut received = Vec::new();
        for chunk in output.by_ref() {
            received.extend_from_slice(&chunk?);
            if received.windows(8).any(|window| window == b"streamed") {
                break;
            }
        }
        output.shutdown()?;
        Ok(received)
    })?;

    println!("received {} bytes", received.len());
    server.shutdown()?;
    Ok(())
}
# }
# fn main() {}
```

The Tokio client returns a stream. Add `tokio-stream` for `StreamExt::next`:

```rust,no_run
# #[cfg(all(feature = "tokio", feature = "control-mode"))]
# mod stream_tokio {
//! Read a pane's output as it arrives, through an async stream.
//!
//! Needs the `control-mode` feature and tmux 3.7 or newer.

use std::error::Error;

use libtmux::NewSession;
use libtmux::tokio::Server;
use tokio_stream::StreamExt as _;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    let request = NewSession::new("stream-output").command("exec cat");
    let received = server
        .with_session(request, async |session| -> Result<_, Box<dyn Error>> {
            let pane = session.panes().await?.pop().ok_or("the session has no pane")?;
            let mut output = pane.stream_output().await?;
            pane.send_line("streamed").await?;
            let mut received = Vec::new();
            while let Some(chunk) = output.next().await {
                received.extend_from_slice(&chunk?);
                if received.windows(8).any(|window| window == b"streamed") {
                    break;
                }
            }
            output.shutdown().await?;
            Ok(received)
        })
        .await?;

    println!("received {} bytes", received.len());
    server.shutdown().await?;
    Ok(())
}
# }
# fn main() {}
```

Each program prints `received N bytes` once the line it sent has arrived. They
are the [`stream_output`](examples/stream_output.rs) and
[`stream_output_tokio`](examples/stream_output_tokio.rs) examples.

## Run commands over one attached client

Enable `control-mode` with the blocking or Tokio client. On tmux 3.7 and
newer, `server.with_routed_control(session.key(), …)` attaches to that
session for the callback. It waits for the connection to close on return,
so you can kill the session through the original server. Use
`ControlMode::attach` directly when an event stream must outlive the callback.
The [scoped control example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/scoped_control.rs)
reads the build session and window IDs through the same attached client.
The original server still owns its ordinary client.

In the private-socket example above, replace the `cargo run` line with:

```sh
cargo run -p libtmux --features control-mode --example scoped_control -- "$socket"
```

It prints `read the build session over control`.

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
clients in one process.

[Architecture decisions](docs/adr/0002-one-application-crate.md) ·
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

## Preview a session palette

Run [the session palette example](examples/session_palette.rs) with the name
and absolute socket path of an existing session.

```console
$ cargo run -p libtmux --example session_palette -- work "$socket"
```

The example changes the status bar on that session. Press Enter or close
stdin to restore it. The example prints `Session palette restored` once
restoration succeeds. A failed operation exits with status 1.

Both clients expose `Session::effective_option`. The example saves the
values and their origins before applying the palette. It writes back each
local value, including empty strings, and unsets each option that inherited.
An unset option follows the global value in effect at restore time.
Restoring a local override overwrites edits to that same option made during
the preview. Use a session where you control these two settings.

The example runs `tmux` from `PATH`. The prompt and errors go to stderr.
Terminating the process during the preview can leave the palette in place.

## Find a feature's tmux version

Look up a release rule offline or ask either native client for the rules that
apply to its running daemon. `Server::daemon_capabilities` returns `None` on
an empty socket. On an ordinary handle, `Server::capabilities` reports the
configured executable's version.

```rust
use libtmux::{CapabilityDefinition, CapabilitySupport, TmuxVersion};

let release = TmuxVersion::parse_output(b"tmux 3.3a\n")?;
let feature = CapabilityDefinition::find("buffer-delete-named")
    .ok_or("unknown feature")?;
assert_eq!(feature.support(&release), CapabilitySupport::Unavailable);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Share a build pane between sessions

A tmux window can appear at different indexes in two independent sessions. The
[shared-window example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/shared_window.rs)
links a build window into a review session, moves that link to the next
index, then unlinks it. The reviewer stays on their original window. The
build pane keeps running in the work session after the unlink. The example
then cleans up both of its sessions.

Session groups share a window list. When a member stays open after a move
or unlink, its group shares the removal of the old placement.

From a checkout, run it on a private socket:

```sh
(
set -eu
mkdir -p /tmp/libtmux-rs-dev
directory=$(mktemp -d /tmp/libtmux-rs-dev/shared.XXXXXX)
socket="$directory/socket"
trap 'tmux -N -S "$socket" kill-server >/dev/null 2>&1 || :; rm -f -- "$socket"; rmdir "$directory"' EXIT
cargo run -p libtmux --example shared_window -- "$socket"
)
```

## Isolate a native test

Add `libtmux` as a development dependency.
Its `test-support` feature provides a private socket, configuration and foreground
daemon for each fixture.

```toml
[dev-dependencies]
libtmux = { version = "0.2.0", features = ["test-support"] }
```

Save this program as `examples/isolated.rs` and run `cargo run --example isolated`.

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

`LIBTMUX_TEST_TMUX` selects the fixture binary. `TestServer::builder` can
set an executable, limits and lifecycle timeout for one fixture. Explicit
shutdown confirms child cleanup and removes the owned socket files; dropping
the guard forces cleanup without reporting its result.

[Changelog](CHANGELOG.md)
