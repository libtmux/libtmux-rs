---
port: rs
route: guides/capturing-output
title: Capturing output
description: Read pane output with an explicit completion condition.
sidebar:
  label: Capturing output
  group: Guides
  order: 5
tableOfContents: true
---

`Pane::capture` returns the visible screen as a list of lines. Wait for the
output you expect before you capture it. The blocking client uses
[`pane.capture()?`](../../reference/libtmux-blocking-pane-capture/) and the
Tokio client uses `pane.capture().await?`.

## Capture with the blocking client

[libtmux 0.4.8](https://crates.io/crates/libtmux/0.4.8) enables the blocking
client by default. On Unix with Rust 1.85 or newer, Cargo and tmux 3.3a or
newer, create a project in an empty directory:

```console
$ cargo init --name libtmux-capture
```

Add libtmux as an exact requirement on the release this guide uses:

```console
$ cargo add libtmux@=0.4.8
```

Save this program as `src/main.rs`. The blocking client connects to the
socket you pass on the command line. It checks the `PaneWait` result and
captures the screen only if `ready` appears within five seconds.
[`try_with_session`](../../reference/libtmux-blocking-server-try_with_session/)
removes the session when the closure returns, including on error, and keeps
the closure's own error type.

```rust title="src/main.rs"
use std::error::Error;
use std::time::Duration;

use libtmux::NewSession;
use libtmux::blocking::{PaneWait, Server};

fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args_os()
        .nth(1)
        .ok_or("pass an absolute tmux socket path")?;
    let server = Server::at(socket)?;

    for session in server.sessions()? {
        println!("existing: {}", session.name().to_string_lossy());
    }

    let request =
        NewSession::new("first-script").command("printf 'ready\\n'; exec cat");
    let lines = server.try_with_session(
        request,
        |session| -> Result<_, Box<dyn Error>> {
            let pane =
                session.panes()?.pop().ok_or("the session has no pane")?;
            let seen = pane.wait_for_text("ready", Duration::from_secs(5))?;
            if seen != PaneWait::Arrived {
                return Err(
                    format!("waiting for output returned {seen:?}").into()
                );
            }
            Ok(pane.capture()?)
        },
    )?;

    let first = lines.first().ok_or("the pane printed nothing")?;
    println!("pane printed: {}", first.to_string_lossy());
    server.shutdown()?;
    Ok(())
}
```

Run the program on a private server. The shell stops the server on exit.

```console
$ (
  set -eu
  dir=$(mktemp -d /tmp/capture.XXXXXXXX)
  socket="$dir/tmux"
  trap 'tmux -S "$socket" kill-server; unlink "$socket"; rmdir "$dir"' EXIT
  tmux -S "$socket" -f /dev/null new-session -ds fixture
  cargo run --quiet -- "$socket"
)
```

Expected output

```text
existing: fixture
pane printed: ready
```

<a id="run-the-complete-program"></a>

## Capture with Tokio

Enable the [`tokio` feature](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L60-L62)
and import `Server` from [`libtmux::tokio`](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/lib.rs#L136-L137). The
[Tokio capture example](../../examples/capture-pane-output/) calls
`pane.capture().await?` and uses [`tokio::time::timeout`](https://docs.rs/tokio/1.53.1/tokio/time/fn.timeout.html)
to bound the wait. It matches `libtmux capture ready` as a complete line so
the echoed command cannot satisfy the check. It starts and stops its own
tmux server.

## Visible pane vs. scrollback

A capture reads terminal state. Lines that have scrolled beyond retained history
are unavailable, and repeated captures can miss intermediate output. Choose the
range your task needs and use a stream or completion signal when every output
event matters.

<a id="dont-poll-wait-for-the-text-instead"></a>

## Wait for the expected text

Use a deadline and a specific output predicate. The example's short polling
pause limits work between checks; it is the observed line that determines
completion. [Sending keys](../sending-keys/) explains why returning from the
input call is not a completion signal.

<a id="when-the-pane-can-announce-itself-wait-for-not-scraping"></a>

## Wait for a completion signal

A program can also signal a dedicated tmux channel. Use the same server endpoint
for the sender and waiter and a new channel name per task.
[Waiting and retrying](/topics/waiting-and-retry/) documents this port's waiting
APIs and failure handling.
