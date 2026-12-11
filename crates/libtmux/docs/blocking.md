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

Drive tmux synchronously against an explicit Unix socket. The `libtmux`
client uses native pipes and deadlines. With the `blocking` feature on and
`tokio` off, its normal dependency graph contains no Tokio.

</div>

`libtmux::blocking` is the default client of `libtmux`, and `libtmux::Server`
is the same type as `libtmux::blocking::Server`. The default `query` feature
lets you [filter panes and session trees](#filter-panes-and-session-trees) with
typed fields.

[`Server::at`] and the builder give each request 30 seconds and collect up to
32 MiB of stdout and 1 MiB of stderr. [`RequestOptions`] passed to methods
such as [`Server::capture_with`] inherit the receiving server's deadline and
pipe limits. The caller can add a cancellation token or override each limit
independently. A relative socket path is joined to the working directory when
the client is built.

> Before `1.0.0`, any release may change or remove exported identifiers.
> The changelog marks each break. Pin an exact version to keep using the
> release you tested.

## Create and clean a session

```console
$ cargo add libtmux
```

Save this as `src/main.rs`. [`Server::at`] selects the endpoint;
[`Server::with_session`] creates the session, runs the body and kills only
that session. Its error retains both an operation failure and a cleanup
failure when both occur.

<!-- blocking-example -->

```rust,no_run
use libtmux::blocking::{NewSession, Server};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os().nth(1).ok_or("pass an absolute socket path")?;
    let server = Server::at(socket)?;
    server.with_session(
        NewSession::new("readme").command("exec sleep 30"),
        |session| {
            assert_eq!(session.name().as_bytes(), b"readme");
            assert_eq!(session.panes()?.len(), 1);
            Ok::<_, libtmux::blocking::Error>(())
        },
    )?;
    server.shutdown()?;
    println!("created and cleaned one session");
    Ok(())
}
```

<!-- /blocking-example -->

Pass a socket path in a private directory you own. These commands choose a
separate endpoint for this program:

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

## Filter panes and session trees

Use `Pane::filter_fields()` to select active panes at least 80 columns wide.
Use `SessionTree::filter_fields()` to ask which sessions contain a window
named `build`. Fetch the rows once with `session.panes()?` or
`server.hierarchy()?`. Calling `.matching()` on those rows evaluates the
predicate in memory and makes no further tmux requests.

Run this program with an absolute socket path as above. It creates a
120-column window, splits it into two full-width panes, and queries the
result. The session scope cleans up both panes.

<!-- blocking-query-example -->

```rust,no_run
# #[cfg(feature = "query")]
# mod example {
use libtmux::blocking::query::{Filterable as _, QueryIteratorExt as _};
use libtmux::blocking::{Error, NewSession, Pane, Server, SessionTree, SplitDirection, WindowTree};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute socket path")?;
    let server = Server::at(socket)?;
    server.with_session(
        NewSession::new("readme-query")
            .window_name("build")
            .size(120, 40),
        |session| -> Result<(), Error> {
            let window = session
                .active_window()?
                .expect("the new session has a window");
            window.split(SplitDirection::Below)?;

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
    )?;
    server.shutdown()?;
    Ok(())
}
# }
# fn main() {}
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

```rust
# #[cfg(feature = "derive")]
# {
use libtmux::blocking::query::{Filterable as _, QueryIteratorExt as _};

#[derive(libtmux::blocking::Filterable)]
#[filterable(target = "build")]
struct Build {
    branch: String,
    attempts: u32,
}

let builds = [
    Build { branch: "main".into(), attempts: 1 },
    Build { branch: "release".into(), attempts: 3 },
];
let fields = Build::filter_fields();
let retried = builds.iter().matching(fields.attempts.gt(1)).exactly_one()?;
assert_eq!(retried.branch, "release");
# }
# Ok::<(), Box<dyn std::error::Error>>(())
```

<!-- /blocking-derive-example -->

## Confirm ordinary subprocess cleanup

[`Server::close_ordinary`] stops ordinary subprocess admission across every
clone and waits up to one second per call. Admitted requests keep their
existing deadlines and cancellation tokens. A successful close confirms that
their children have been reaped; it does not kill the tmux daemon.

After [`OperationError::CleanupPending`], call it again to check completion.
The first cleanup failure is retained in a bounded
[`OperationError::Shutdown`] summary, including after the original request
has returned. New ordinary requests return [`OperationError::Closed`].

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
the same socket. Enable `tokio` beside the default features and build both
clients from one `ServerConfig`; the
[mixed-client program](../examples/api_mixed.rs) does so. The
[one application crate decision](adr/0002-one-application-crate.md)
and the [runtime architecture decision](adr/0001-native-blocking-and-tokio.md)
describe the shared operations and separate driver lifetimes.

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

Enable `test-support` in a development dependency to own a foreground daemon,
private socket and configuration. The fixture uses blocking process ownership:

```toml
[dev-dependencies]
libtmux = { version = "0.2.0", features = ["test-support"] }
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

`LIBTMUX_TEST_TMUX` selects the fixture binary. `TestServer::builder` can
set an executable, limits and lifecycle timeout for one fixture. Explicit
shutdown confirms child cleanup and removes the owned socket files; dropping
the guard forces cleanup without reporting its result.

[Changelog](../CHANGELOG.md)

[`Server::at`]: #create-and-clean-a-session
[`Server::with_session`]: #create-and-clean-a-session
[`RequestOptions`]: #libtmuxblocking
[`Server::capture_with`]: #read-pane-bytes-or-share-its-key
[`Server::capture`]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux/src/blocking/mod.rs
[`Server::close_ordinary`]: #confirm-ordinary-subprocess-cleanup
[`Server::shutdown`]: #confirm-ordinary-subprocess-cleanup
[`OperationError::CleanupPending`]: #confirm-ordinary-subprocess-cleanup
[`OperationError::Closed`]: #confirm-ordinary-subprocess-cleanup
[`OperationError::Shutdown`]: #confirm-ordinary-subprocess-cleanup
