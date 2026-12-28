---
port: rs
route: guides/control-mode
title: Send commands over control mode
description: Route typed Rust calls over a persistent tmux connection, read its notifications, and close it with explicit ownership.
sidebar:
  label: Control mode
  group: Guides
  order: 8
tableOfContents: true
---

Use [`ControlMode::attach`](../../reference/libtmux-tokio-control-controlmode-attach/) to open
a persistent connection to an existing session. Use
[`Server::over_control_mode`](../../reference/libtmux-tokio-server-over_control_mode/)
to obtain a handle that sends typed commands with bounded, unambiguous replies
over that connection. The original server handle keeps its subprocess route.

This program creates its own session, sends a line through a routed pane,
checks captured output, and observes the attached client. It reads events
alongside its commands to report a failed or closed connection, closes the
connection, verifies that tmux is still alive, and finally stops the tmux
server it started.

## Setup and run

Use an empty directory with rustup, the 1.97.1 toolchain installed, tmux
3.7 or newer, and a Unix environment. Control mode needs tmux 3.7; older
releases refuse it. Cargo installs `libtmux` 0.4.8 from crates.io. The
program creates a private socket in a temporary directory, starts `cat` in its
panes, and stops only the server it created. No existing session, socket, or
environment variable is required.

Save this file as `Cargo.toml`:

```toml title="Cargo.toml"
[package]
name = "libtmux-control-example"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
tempfile = "=3.27.0"
tokio = { version = "=1.53.1", features = ["macros", "rt", "time"] }

[dependencies.libtmux]
version = "=0.4.8"
default-features = false
features = ["tokio", "control-mode"]

[[bin]]
name = "control"
path = "control.rs"
```

Only the Tokio client and the [`control-mode`][control-mode-feature] feature
are enabled. It does not require [`plan`][plan-feature],
[`query`][query-feature], or [`test-support`][test-support-feature].

Save the complete program as `control.rs`:

```rust title="control.rs" height="24"
use std::error::Error;
use std::time::Duration;

use libtmux::tokio::control::ControlMode;
use libtmux::tokio::{NewSession, Server};

type ExampleError = Box<dyn Error>;

fn check(condition: bool, message: &str) -> Result<(), ExampleError> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

async fn demonstrate(server: &Server) -> Result<(), ExampleError> {
    let host = server
        .new_session_handle(NewSession::new("work").command("cat"))
        .await?;
    let control = ControlMode::attach(server, host.id())
        .await?
        .reply_timeout(Duration::from_secs(3));
    let (sender, mut events) = control.split();

    let operation = async {
        let routed = server.over_control_mode(&sender).await?;
        let sessions = routed.sessions().await?;
        check(sessions.len() == 1, "expected one session")?;
        let panes = sessions[0].panes().await?;
        let pane = panes.first().ok_or("the session has no pane")?;
        pane.send_line("hello from control").await?;

        loop {
            let lines = pane.capture().await?;
            if lines
                .iter()
                .any(|line| line.as_bytes() == b"hello from control")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        println!("captured: hello from control");

        // This original handle still uses subprocesses.
        check(
            server.clients().await?.len() == 1,
            "control client is missing",
        )?;
        println!("attached control clients: 1");
        Ok::<(), ExampleError>(())
    };

    // Read notifications while commands wait for their replies. A gap
    // only reports notifications the bounded queue discarded.
    let outcome = tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(10), operation) => {
            match result {
                Ok(result) => result,
                Err(error) => Err(Box::new(error) as ExampleError),
            }
        }
        error = async {
            loop {
                match events.next_event().await {
                    Some(Ok(_event)) => {}
                    Some(Err(libtmux::tokio::Error::ControlGap { .. })) => {}
                    Some(Err(error)) => break Box::new(error) as ExampleError,
                    None => break "control connection closed early".into(),
                }
            }
        } => Err(error),
    };

    let closed = events.shutdown().await;
    drop(sender);
    let mut failures = Vec::new();
    if let Err(error) = outcome {
        failures.push(format!("control operation: {error}"));
    }
    if let Err(error) = closed {
        failures.push(format!("control cleanup: {error}"));
    }
    if !failures.is_empty() {
        return Err(failures.join("; ").into());
    }

    server.check_alive().await?;
    check(
        server.clients().await?.is_empty(),
        "control client remained attached",
    )?;
    println!("connection closed; server still running");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ExampleError> {
    let directory = tempfile::Builder::new()
        .prefix("docs-control-")
        .tempdir()?;
    let server = Server::builder()
        .socket_path(directory.path().join("tmux.sock"))
        .config_file("/dev/null")
        .default_timeout(Duration::from_secs(5))
        .build()?;
    let outcome = tokio::time::timeout(Duration::from_secs(20), demonstrate(&server)).await;

    // Stop the tmux server this program started, then release the client.
    let killed = server.kill().await;
    let closed = server.shutdown().await;
    let cleanup_failed = killed.is_err() || closed.is_err();
    let mut failures = Vec::new();
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(error)) => failures.push(format!("example failed: {error}")),
        Err(error) => failures.push(format!("example deadline: {error}")),
    }
    if let Err(error) = killed {
        failures.push(format!("could not stop tmux: {error}"));
    }
    if let Err(error) = closed {
        failures.push(format!("could not close the client: {error}"));
    }
    if cleanup_failed {
        let retained = directory.keep();
        failures.push(format!(
            "left the temporary directory at {}",
            retained.display()
        ));
    } else if let Err(error) = directory.close() {
        failures.push(format!("could not remove the directory: {error}"));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; ").into())
    }
}
```

```console
$ cargo +1.97.1 run --quiet --bin control
```

Expected output:

```text
captured: hello from control
attached control clients: 1
connection closed; server still running
```

## Route the handles you use

`attach()` returns after the control client has attached. A successfully
started child process alone would not establish that the connection is ready.
The session must already exist; this program creates it through the ordinary
subprocess server first.

The routed `Server`, sessions it lists, and panes obtained from those sessions
send their commands over the connection. The routed server sends a command
through an ordinary tmux client instead when the connection cannot carry it:
one that waits, such as `wait-for` or a foreground `run-shell`, one that
prints arbitrary text, or one whose arguments hold bytes the UTF-8 control
command protocol cannot represent. `pane.capture()` is a guarded observation:
it first confirms that the tmux server answering is the one the pane came
from, then reads the pane, and it runs both steps through an ordinary tmux
client on every route. Each `pane.capture()` in this program therefore leaves
the connection.

An older `Session` or `Pane` from the original server keeps its original
route. Opening a control connection does not rewrite all existing handles. The
routing method checks that sender and server refer to the same endpoint and
can probe the tmux version during setup.

<a id="drain-events-while-awaiting-replies"></a>

## Read events alongside commands

`split()` separates a command sender from an event receiver. The program uses
[`tokio::select!`](https://docs.rs/tokio/1.53.1/tokio/macro.select.html) to keep polling [`next_event()`](../../reference/libtmux-tokio-control-controlevents-next_event/)
while the command future runs. It discards ordinary notifications because its
task only needs command results, but it reports a terminal event error or
unexpected closure.

The notification queue is bounded by count and bytes. The connection keeps
reading tmux while nothing consumes the queue, so commands still progress;
notifications that don't fit are discarded, and `next_event()` reports them
as a nonterminal `Error::ControlGap`. The program skips gaps, since it needs
no notifications. Dropping the event receiver also works when no
notifications are needed; keeping it, as here, gives explicit shutdown and
terminal error reporting.

For an observer application, handle the event variants your task needs.
Pane output is byte data, not necessarily UTF-8 or complete lines. A
notification stream does not by itself supply a prior screen snapshot; obtain
one explicitly when needed. `watch_only()` can narrow pane output, but muting
can affect tmux's reading of a pane's pseudo-terminal, so it is not merely a
local filter over received events.

## What a successful reply proves

Typed object methods interpret the command result for their documented task.
The lower-level [`ControlSender::send`](../../reference/libtmux-tokio-control-controlsender-send/)
returns a `BlockResult`. A tmux `%error` block is a received result, not a
transport [`Err`](https://doc.rust-lang.org/std/result/enum.Result.html#variant.Err); inspect `succeeded()` before using its output.

A reply marks a command boundary, not arbitrary work completing inside a pane.
The example explicitly waits for the captured line.

## Timeouts and shutdown

The server's five-second default bounds subprocess commands and attaching.
The connected sender's three-second `reply_timeout` bounds an entire command
round trip, including time spent queued or writing. The program also gives
its routed operation ten seconds and its overall demonstration twenty seconds.
A timeout may follow a committed command; inspect state before retrying a
mutation.

[`ControlEvents::shutdown`](../../reference/libtmux-tokio-control-controlevents-shutdown/)
stops the connection even while sender handles remain, discards unread
notifications so cleanup cannot wait on a full buffer, and reports a terminal
error the stream has not already delivered. The program records both an
operation error and any shutdown error, then verifies the client detached
without killing the tmux server.

The outer cleanup kills this program's private server and releases the
client. An application connected to someone else's server should close its
clients and leave that server running. A failed cleanup here reports the
socket directory and leaves it in place.

See [Command transports](../../concepts/transports/) for the default process
route and [Batching commands](../batching-commands/) for recorded plans.
The [control connection contract](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/tokio/control.rs)
and [typed routing contract](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/tokio/server.rs)
describe the `libtmux` 0.4.8 source used by the program.

[control-mode-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L63
[plan-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L68
[query-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L69
[test-support-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L74
