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

## Choose a client

- [Blocking guide](docs/blocking.md) for scoped sessions and interactive
  CLI tests.
- [Tokio guide](docs/tokio.md#quick-start) for an async project and a scoped
  service.
- [Use both clients](#use-both-clients) to pass a pane key between them.
- [Pane output guide](docs/pane-output.md) for reading output as either client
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

In the [blocking guide's private-socket example](docs/blocking.md#test-an-interactive-cli),
replace the `cargo run` line with the following command from a checkout.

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

## Use both clients

Select both client features explicitly, including when switching from a
Tokio-only installation. Add these dependencies to `Cargo.toml` and save
the Rust program as `src/main.rs`.

<!-- mixed-example -->

```toml
[dependencies]
libtmux = { version = "=0.2.0", default-features = false, features = ["blocking", "tokio"] }
tokio = { version = "1.40", features = ["rt", "time"] }
```

```rust,no_run,ignore
use std::io::Write as _;
use std::time::Duration;

use libtmux::{Error, NewSession, PaneWait, ServerConfig};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass a tmux socket path")?;
    let config = ServerConfig::at(socket);
    let blocking = config.blocking()?;
    let service = config.tokio()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    let request = NewSession::new("mixed")
        .size(40, 1)
        .command("printf 'mixed runtime'; exec cat");
    let capture = blocking.with_session(request, |session| {
        let pane = session.panes()?.pop().ok_or("the session has no pane")?;
        let key = pane.key();
        runtime.block_on(async {
            let pane = service.pane_by_key(key).await?.ok_or("the pane is gone")?;
            let readiness = pane
                .wait_for_text("mixed runtime", Duration::from_secs(5))
                .await?;
            if readiness != PaneWait::Arrived {
                return Err(format!("pane readiness returned {readiness:?}").into());
            }
            Ok::<_, Box<dyn std::error::Error>>(service.capture(key).await?)
        })
    });
    let shutdown = Error::after_cleanup(blocking.shutdown(), runtime.block_on(service.shutdown()));
    let bytes = match (capture, shutdown) {
        (Ok(bytes), Ok(())) => bytes,
        (Err(error), Ok(())) => return Err(error.into()),
        (Ok(_), Err(error)) => return Err(error.into()),
        (Err(error), Err(shutdown)) => {
            return Err(format!("{error}; client shutdown failed: {shutdown}").into());
        }
    };
    std::io::stdout().write_all(&bytes)?;
    Ok(())
}
```

<!-- /mixed-example -->

Run it against a server you already use, as in the quick start. It prints
`mixed runtime` after the marker arrives. The wait reports `Dead` or
`TimedOut` when a pane exits or remains silent. The session scope handles
cleanup in each case.

The [mixed-client example](examples/api_mixed.rs) shows the same handoff using
the pane key in a creation receipt.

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
