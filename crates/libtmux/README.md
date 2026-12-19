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
pane contents. For async applications, enable `tokio` and use
`libtmux::tokio::Server`. Use `libtmux-core` directly when recording requests
or decoding tmux output offline.

**Contents** — [Choose a server method](#choose-a-server-method) ·
[Inspect a running server](#inspect-a-running-server) ·
[Choose a client](#choose-a-client) ·
[Control client](#run-commands-over-one-attached-client) ·
[Describe a session](#describe-a-session) ·
[Windows, waits, and plans](#create-windows-wait-and-run-a-plan) ·
[Preview a palette](#preview-a-session-palette) ·
[Feature versions](#find-a-features-tmux-version) ·
[Share a build pane](#share-a-build-pane-between-sessions) ·
[Use both clients](#use-both-clients) ·
[Optional features](#optional-features) ·
[Isolate a native test](#isolate-a-native-test)

## Choose a server method

These methods work on [`libtmux::blocking::Server`][blocking-server] and
[`libtmux::tokio::Server`][tokio-server]. With Tokio, add `.await` before `?`.

| Task | Which method to call |
| --- | --- |
| Keep a session running | `new_session_handle` returns a `Session`. Dropping the handle leaves the session running. |
| Get IDs now and a handle later | `new_session` returns a `CreatedSession` receipt. Pass it to `inspect_session(&receipt)` for a live handle. |
| Run a task and kill the session afterwards | `with_session` runs your callback and attempts cleanup even if the callback returns an error. |
| List windows across sessions | `windows()` lists each window once. `window_links()` lists every session and index where it appears. |
| Send input to each pane once | `unique_panes()` lists each pane once. `panes()` repeats it for each link to its window. |
| Check a raw command | `cmd` can return `Ok` with a nonzero exit status. Check `result.success()` or call `result.refusal_for("list-sessions")` with the command name. |

If `new_session_handle` creates the session but inspection fails, use
`error.creation_receipt()` to identify the session for cleanup.
With Tokio, cancelling the combined call can leave a running session
without returning a receipt. Save the result of `new_session` before
awaiting `inspect_session` when you need that checkpoint.

[blocking-server]: https://docs.rs/libtmux/latest/libtmux/blocking/struct.Server.html
[tokio-server]: https://docs.rs/libtmux/latest/libtmux/tokio/struct.Server.html

## Inspect a running server

Add `libtmux` to use the default blocking client. It needs no async runtime.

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
Names and subscription values are [`TmuxText`] values that preserve raw bytes
without implementing `Display`: print with `.display_lossy()`, compare UTF-8
literals with `== "..."`, validate UTF-8 with `.as_str()`, or write exact
bytes with `.as_bytes()`.

## Choose a client

- [Blocking guide][blocking-guide] to start a private server, scope
  a session or test an interactive CLI.
- [Tokio guide][tokio-guide] for an async project and a scoped service.
- [Use both clients](#use-both-clients) to pass a pane key between them.
- [Pane output guide][pane-output-guide] for reading output as either client
  receives it.

## Run commands over one attached client

Enable `control-mode` with the blocking or Tokio client. On tmux 3.7 and
newer, `server.with_routed_control(session.key(), …)` attaches to that
session for the callback. It waits for the connection to close on return,
so you can kill the session through the original server. Use
`ControlMode::attach` directly when an event stream must outlive the callback.
The [scoped control example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/scoped_control.rs)
reads the build session and window IDs through the same attached client.
The original server still owns its ordinary client.

From a checkout, run the self-contained example directly.

```console
$ cargo run -p libtmux --features control-mode --example scoped_control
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

When two callers may start the same named session, use
`Server::find_or_create_session`. It checks the exact name and creates the
session only if absent. `SessionOutcome::Created` carries the cleanup
receipt. `SessionOutcome::Reused` carries the existing session's key.
Both clients accept either result's `session_key()` in `Server::session_by_key`.

[Architecture decisions](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/adr/0002-one-application-crate.md) ·
[Migration guide](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/migration.md) ·
[Versioned Rust guide](https://libtmux.org/en/rs/)

> Before `1.0.0`, breaking changes land only on minor releases (`0.x.0`);
> patch releases (`0.x.N`) stay backwards-compatible within the same minor
> series. The changelog marks each break.

## Create windows, wait and run a plan

The [blocking guide](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/blocking.md#create-windows-wait-and-run-a-plan)
uses typed window names and pane receipts to run a folded plan and clean up
the session. It shows the dependencies and a complete program.

## Preview a session palette

From the repository root, build [the session palette example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/session_palette.rs).
Run the binary inside tmux with the name of an existing session on your
server. The checkout's Cargo runner clears `TMUX`, which `Server::from_env`
needs to find that server.

```console
$ cargo build -p libtmux --example session_palette
$ "${CARGO_TARGET_DIR:-target}/debug/examples/session_palette" work
```

The example changes the status bar on that session. Press Enter or close
stdin to restore it. The example prints `Session palette restored` once
restoration succeeds. A failed operation exits with status 1.

Use `session.typed_option(MOUSE)` with `libtmux::options::names::MOUSE` to
read a local override. `Some(OptionValue::Flag(false))` disables the mouse
locally. `None` means the session follows the global setting. To restore
that behaviour, call `session.unset_option(MOUSE)`.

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
apply to its running daemon.

```rust
use libtmux::{CapabilityDefinition, CapabilitySupport, TmuxVersion};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let release = TmuxVersion::parse_output(b"tmux 3.3a\n")?;
    let feature = CapabilityDefinition::find("buffer-delete-named")
        .ok_or("unknown feature")?;
    assert_eq!(feature.support(&release), CapabilitySupport::Unavailable);
    Ok(())
}
```

## Share a build pane between sessions

A tmux window can appear at different indexes in two independent sessions. The
[shared-window example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/examples/shared_window.rs)
links a build window into a review session, moves that link to the next
index, then unlinks it. The reviewer stays on their original window. The
build pane keeps running in the work session after the unlink. The example
then cleans up both of its sessions.

From a checkout, run it directly:

```console
$ cargo run -p libtmux --example shared_window
```

## Use both clients

Select both client features explicitly, including when switching from a
Tokio-only installation. Add these dependencies to `Cargo.toml` and save
the Rust program as `src/main.rs`.

<!-- mixed-example -->

```toml
[dependencies]
libtmux = { version = "0.4.7", default-features = false, features = ["blocking", "tokio"] }
tokio = { version = "1.40", features = ["rt", "time"] }
```

```rust,no_run,ignore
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

The [mixed-client checkout example](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/tokio.md#run-the-mixed-example-on-an-isolated-socket)
uses the pane key from a creation receipt and runs on an isolated socket.

## Optional features

`blocking` and `query` are on by default with no Tokio dependency.

| Feature | What it adds |
| --- | --- |
| `blocking` | Synchronous client (`libtmux::blocking` and root `Server`) |
| `tokio` | Async client (`libtmux::tokio`); additive beside `blocking` |
| `query` | Typed filter expressions over listings |
| `control-mode` | Persistent connection for subscriptions and streaming output |
| `plan` | Record tmux work before running it and pick execution cost |
| `derive` | `#[derive(Filterable)]` for downstream structs |
| `serde` | Serialization for filter expressions and plans |
| `schema` | JSON Schema for serialized plans and filters |
| `tracing` | Sanitized `tmux_command` span per dispatch |
| `test-support` | Private real-tmux test guard (dev-dependency only) |
| `full` | Every capability above except `test-support` |

## Isolate a native test

Add `libtmux` as a development dependency.
Its `test-support` feature provides a private socket, configuration and foreground
daemon for each fixture.

```toml
[dev-dependencies]
libtmux = { version = "0.4.7", features = ["test-support"] }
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

Explicit shutdown confirms child cleanup and removes the owned socket files;
dropping the guard forces cleanup without reporting its result.

[Changelog](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/CHANGELOG.md)

[blocking-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/blocking.md
[tokio-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/tokio.md#quick-start
[pane-output-guide]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/docs/pane-output.md
[`TmuxText`]: https://docs.rs/libtmux/latest/libtmux/struct.TmuxText.html
