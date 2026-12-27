---
port: rs
route: concepts/transports
title: Subprocesses, plans, and control mode
description: Choose how Rust commands reach tmux and understand completion, failures, cancellation, and connection ownership.
sidebar:
  label: Command transports
  group: Concepts
  order: 3
tableOfContents: true
---

Ordinary [`Server`](../../reference/libtmux-tokio-server/) calls use tmux subprocesses.
The Tokio client needs only its [`tokio`][tokio-feature] Cargo feature for that
route. Add [`plan`][plan-feature] to record and group commands, or
[`control-mode`][control-mode-feature] to use a persistent connection for
commands and notifications.

<a id="where-each-port-draws-the-line"></a>
<a id="what-this-costs-in-practice"></a>

## Available transports

| Your task | Rust API | Cargo feature |
| --- | --- | --- |
| List objects, create a session, send keys, or capture a pane | Ordinary `Server`, `Session`, `Window`, and `Pane` methods | [`tokio`][tokio-feature] |
| Send a known command sequence in one invocation | `Server::chain(CommandChain)` | [`tokio`][tokio-feature] |
| Describe operations, validate dependencies, and choose how to group them | `Plan` with `Planner::Sequential` or `Planner::Folding` | [`plan`][plan-feature] |
| Attach a persistent command and event connection | `ControlMode::attach` | [`control-mode`][control-mode-feature] |
| Route typed object methods through that connection | `Server::over_control_mode` | [`control-mode`][control-mode-feature] |

Choose based on whether your application needs occasional command results,
a known batch of changes, or an ongoing connection. Start with ordinary calls
unless another route solves a measured problem. Fewer process starts alone do
not establish an end-to-end latency improvement.

<a id="sending-a-command"></a>

## Ordinary calls and command results

A `Server` is a handle to a tmux endpoint. Constructing it does not start a
tmux server; creating the first session does. A typed call can dispatch more
than one command, for example to read the state of an object it just created.
Do not equate one Rust method call with exactly one subprocess.

Typed operations report their documented failures through `Result`. The lower
level [`Server::cmd`](../../reference/libtmux-tokio-server-cmd/) instead returns a
[`CommandResult`](../../reference/libtmux_core-driver-commandresult/): reaching tmux and
tmux accepting the command are separate outcomes. Check `success()` or the
exit status before treating its output as a successful operation.

The complete program below lists its session, then asks whether a missing
session exists. `cmd()` returns [`Ok`](https://doc.rust-lang.org/std/result/enum.Result.html#variant.Ok) with an unsuccessful command result for
the refused `has-session`; a missing executable, timeout, or capture failure
would return [`Err`](https://doc.rust-lang.org/std/result/enum.Result.html#variant.Err) instead.

## Setup and run

Use an empty directory with rustup, the 1.97.1 toolchain installed, tmux
3.3a or newer, and a Unix environment. Cargo installs `libtmux` 0.4.8 from
crates.io. The program creates a private socket in a temporary directory,
starts `cat` in its panes, and stops only the server it created. No existing
session, socket, or environment variable is required.

Save this file as `Cargo.toml`:

```toml title="Cargo.toml"
[package]
name = "libtmux-subprocess-example"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
libtmux = { version = "=0.4.8", default-features = false, features = ["tokio"] }
tempfile = "=3.27.0"
tokio = { version = "=1.53.1", features = ["macros", "rt", "time"] }

[[bin]]
name = "subprocess"
path = "subprocess.rs"
```

This dependency disables the default features, including the blocking
client, and enables only the Tokio client in [`libtmux::tokio`][tokio-module].
Subprocess calls do not depend on [`query`][query-feature],
[`plan`][plan-feature], or [`control-mode`][control-mode-feature].

Save the complete program as `subprocess.rs`:

```rust title="subprocess.rs"
use std::error::Error;
use std::time::Duration;

use libtmux::tokio::{Command, NewSession, Server};

type ExampleError = Box<dyn Error>;

async fn demonstrate(server: &Server) -> Result<(), ExampleError> {
    server
        .new_session(NewSession::new("work").command("cat"))
        .await?;

    let sessions = server.sessions().await?;
    if sessions.len() != 1 || sessions[0].name().as_bytes() != b"work" {
        return Err("expected only the work session".into());
    }
    println!("sessions: work");

    // Transport success and a successful tmux command are separate results.
    let missing = server
        .cmd(Command::new("has-session").arg("-t").arg("missing"))
        .await?;
    if missing.success() {
        return Err("the missing session unexpectedly exists".into());
    }
    println!("missing session: tmux refused the command");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ExampleError> {
    let directory = tempfile::Builder::new()
        .prefix("docs-subprocess-")
        .tempdir()?;
    let server = Server::builder()
        .socket_path(directory.path().join("tmux.sock"))
        .config_file("/dev/null")
        .default_timeout(Duration::from_secs(5))
        .build()?;
    let outcome = tokio::time::timeout(Duration::from_secs(10), demonstrate(&server)).await;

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
$ cargo +1.97.1 run --quiet --bin subprocess
```

Expected output:

```text
sessions: work
missing session: tmux refused the command
```

<a id="why-fold-several-commands-into-one-invocation"></a>

## Group a known sequence

[`Server::chain`](../../reference/libtmux-tokio-server-chain/) sends a `CommandChain`
as one invocation. It gives the group one exit status and merged output. tmux
stops at the first refused command; it does not undo earlier commands.

A [`Plan`](../../reference/libtmux_core-plan-plan/) adds recorded operations, typed references
to objects created earlier in the plan, validation, and per-operation reports.
The planner can retain separate invocations or combine compatible neighbors.
A failed combined invocation may leave individual outcomes `Unknown`.
[`Ok(PlanResult)`](../../reference/libtmux-tokio-plan-planresult/) therefore does not mean every operation succeeded.

[Batch commands with a plan](../../guides/batching-commands/) runs one workload
with each planner, checks the resulting pane output, and handles a refused
operation. It explains which counts and failure details the result can prove.

<a id="a-control-client-is-a-real-client"></a>

## Notifications and commands are separable

Attaching [`ControlMode`](../../reference/libtmux-tokio-control-controlmode/) opens another
real tmux client. It appears in `list-clients` and affects attachment counts,
client hooks, and options such as `destroy-unattached`.

The original `Server` continues to use subprocesses. Calling
[`over_control_mode()`](../../reference/libtmux-tokio-server-over_control_mode/) returns
another handle; typed objects obtained through that handle inherit its route.
The sender must address the same endpoint. Setup may probe the tmux version
through the process route. Later routed calls use the connection for commands
with bounded replies; a command that waits, prints arbitrary text, or cannot be
encoded as a control line still runs through an ordinary tmux client.

[Send commands over control mode](../../guides/control-mode/) provides a
complete program that sends input, captures output, reads notifications, and
closes the connection while keeping the tmux server alive until final cleanup.

## Deadlines, partial effects, and cleanup

`ServerBuilder::default_timeout` bounds ordinary subprocess commands and the
opening control handshake. A connected sender has its own
[`reply_timeout`](../../reference/libtmux-tokio-control-controlsender-reply_timeout/), initially
copied from that server limit. The control guide sets it explicitly.

A timeout or cancelled future does not roll back an accepted mutation. Inspect
the server before repeating a creation or another operation that is unsafe to
run twice. A plan can be partly applied, and dropping its future also loses the
returned report of which steps completed.

[`Server::shutdown`](../../reference/libtmux-tokio-server-shutdown/) closes the client
executor and its connections; it does not kill the tmux server. Use
[`Server::kill`](../../reference/libtmux-tokio-server-kill/) only when your application
owns that tmux server. The example bounds each command to five seconds and its
work to ten seconds, then stops the tmux server and releases the client. A
cleanup failure reports the private directory and leaves it in place.

<a id="choosing-a-lane"></a>

## Read the implementation contract

These examples use the public APIs of `libtmux` 0.4.8 ([source](https://github.com/libtmux/libtmux-rs/tree/7927ba91d7566a7613fa2910993ac7a46c9f73db)).
The [Server contract](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/tokio/server.rs)
describes command outcomes, shutdown, and routing. The guides above explain
plans and persistent connections as separate application workflows.

[control-mode-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L63
[plan-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L68
[query-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L69
[tokio-module]: https://github.com/libtmux/libtmux-rs/tree/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/tokio
[tokio-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L60-L62
