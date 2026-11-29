<!-- libtmux-logo -->
<div align="center">
  <picture>
    <source srcset="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.svg" type="image/svg+xml">
    <img src="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.png" width="128" height="128" alt="libtmux for Rust">
  </picture>
</div>
<!-- /libtmux-logo -->

<div align="center">

# libtmux-blocking

[![CI]][actions]
[![libtmux.org](https://img.shields.io/badge/docs-libtmux.org-0b7285)](https://libtmux.org/en/rs/)
[![License]][license] [![MSRV]][rust-1.85]

[CI]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml/badge.svg
[actions]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml
[MSRV]: https://img.shields.io/badge/rustc-1.85+-lightgray.svg
[rust-1.85]: https://blog.rust-lang.org/2025/02/20/Rust-1.85.0/
[License]: https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg
[license]: https://github.com/libtmux/libtmux-rs/blob/master/LICENSE-MIT

Drive tmux synchronously against an explicit Unix socket. The client uses
native pipes and deadlines. Its normal dependency graph contains no Tokio.

</div>

[`Server::at`] gives each request five seconds. The builder gives it 30 seconds.
Both collect up to 32 MiB of stdout and one MiB of stderr. Explicit
[`RequestOptions`] passed to methods such as [`Server::capture_with`] default
to five seconds and one MiB per stream.

> Releases are numbered `0.1.N`, and each release increments `N`. The API is
> not settled: any release may change or remove exported identifiers, and the
> changelog marks each break. Pin an exact version to avoid one.

## Create and clean a session

`libtmux-blocking` is unpublished. From a binary project next to this
checkout, add the client:

```console
$ cargo add libtmux-blocking --path ../libtmux-rs/crates/libtmux-blocking
```

Save this as `src/main.rs`. [`Server::at`] selects the endpoint;
[`Server::with_session`] creates the session, runs the body and kills only
that session. Its error retains both an operation failure and a cleanup
failure when both occur.

<!-- blocking-example -->

```rust,no_run
use libtmux_blocking::{NewSession, Server};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os().nth(1).ok_or("pass an absolute socket path")?;
    let server = Server::at(socket)?;
    server.with_session(
        NewSession::new("readme").command("exec sleep 30"),
        |session| {
            assert_eq!(session.name().as_bytes(), b"readme");
            assert_eq!(session.panes()?.len(), 1);
            Ok::<_, libtmux_blocking::Error>(())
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

## Confirm ordinary subprocess cleanup

[`Server::close_ordinary`] stops ordinary subprocess admission across every
clone and waits up to one second per call. Admitted requests keep their
existing deadlines and cancellation tokens. A successful close confirms that
their children have been reaped; it does not kill the tmux daemon.

After [`libtmux_core::Error::CleanupPending`], call it again to check completion.
The first cleanup failure is retained in a bounded
[`libtmux_core::Error::Shutdown`] summary, including after the original request
has returned. New ordinary requests return [`libtmux_core::Error::Closed`].

Persistent control connections stay open after `close_ordinary`.
[`Server::shutdown`] also stops parked channel waits and control clients owned
by this server. New attachments use ordinary subprocesses for qualification,
which cannot complete after close. Admitted workers retain ownership until
reaping, including after their caller has stopped waiting.

## Route commands and watch pane bytes

With `control-mode` enabled, `Server::over_control_mode` borrows a qualified
`control::ControlSender`. Safe commands use that connection; captures and
client waits use the source server's generation-bound ordinary pool.

Clones and related routed views share ordinary admission and request IDs.
Shutting a routed view seals that shared pool and stops its own clients. The
borrowed sender and event receiver keep their original owner's lifetime.

`Pane::stream_output` returns a blocking `control::PaneOutput` iterator.
It yields exact byte chunks, reports gaps without ending, then returns one
terminal error followed by exhaustion. `control::PaneOutput::snapshot`
passes buffered chunks to a callback before an independent capture; the grid
can overlap those chunks and does not establish output continuity.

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
the same socket. Use the `libtmux` facade for both namespaces.
The [runtime architecture decision](https://github.com/libtmux/libtmux-rs/pull/186)
describes the shared operations and separate driver lifetimes.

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

use libtmux_blocking::plan::{OperationValue, Plan, Planner, SendKeys, SplitWindow};
use libtmux_blocking::{
    CreatedPane, NewSession, NewWindow, ObjectError, PaneWait, Server, SplitDirection, SplitPane,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute socket path")?;
    let server = Server::at(socket)?;
    server.with_session(
        NewSession::new("native-workflow")
            .size(120, 40)
            .command("exec sleep 30"),
        |session| -> Result<(), ObjectError> {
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

Enable `test-support` in a development dependency to own a foreground daemon,
private socket and configuration. The fixture uses blocking process ownership:

```toml
[dev-dependencies]
libtmux-blocking = { path = "../libtmux-rs/crates/libtmux-blocking", features = ["test-support"] }
```

```rust,no_run
# #[cfg(feature = "test-support")]
# mod native_fixture_example {
use libtmux_blocking::test::TestServer;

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

[`Server::at`]: #create-and-clean-a-session
[`Server::with_session`]: #create-and-clean-a-session
[`RequestOptions`]: #libtmux-blocking
[`Server::capture_with`]: #read-pane-bytes-or-share-its-key
[`Server::capture`]: #read-pane-bytes-or-share-its-key
[`Server::close_ordinary`]: #confirm-ordinary-subprocess-cleanup
[`Server::shutdown`]: #confirm-ordinary-subprocess-cleanup
[`libtmux_core::Error::CleanupPending`]: #confirm-ordinary-subprocess-cleanup
[`libtmux_core::Error::Closed`]: #confirm-ordinary-subprocess-cleanup
[`libtmux_core::Error::Shutdown`]: #confirm-ordinary-subprocess-cleanup
