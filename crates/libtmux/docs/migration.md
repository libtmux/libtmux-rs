# Migration

## Move from 0.3.x to 0.4.0

### Unified errors and scoped helpers

Eleven `blocking::Server` methods (`close_ordinary`, `unlink_window`,
`find_or_create_session_with`, `new_session_with`, `new_window_with`,
`split_window_with`, `split_pane_with`, `generation_with`, `snapshots_with`,
`observe_pane_with`, and `capture_with`) now return `Result<_, Error>` rather
than `Result<_, OperationError>`; inspect the underlying shared failure with
`Error::operation_error()` and `Error::operation_effect()`.

`Server::temporary` and `Server::temporary_in` continue to return
`Result<TemporaryServer, TemporaryServerError>`, while `Error` now implements
`From<TemporaryServerError>` (via `Error::TemporaryServer`) so `?` converts
temporary-server failures directly into `Result<_, Error>`.

`with_temporary`, `with_session`, `with_window`, `with_pane`,
`with_channel_lock`, and `with_routed_control` in both clients flatten
creation, body, and cleanup failures into `Result<T, Error>`. Callers needing
custom error types or separate failure handling use `try_with_*`
(`try_with_temporary` returns `Result<T, ScopeError<T, E, TemporaryServerError>>`;
the other five return `Result<T, ScopeError<T, E>>`).

### Retired planner variant and non-allocating lossy display

- `Planner::Marked` was removed after folding identically to
  `Planner::Folding`; replace it with `Planner::Folding`.
- `TmuxText::display_lossy` borrows a zero-allocation `fmt::Display` view for
  lossy UTF-8 formatting (`TmuxText::to_string_lossy` remains when a
  `Cow<'_, str>` is required).

For Tokio-specific changes, see [the Tokio migration guide](tokio-migration.md).

## Move from 0.2.0 to one application crate

`libtmux-blocking` and `libtmux-tokio` are retired. Their code is now two
modules of `libtmux`: `libtmux::blocking`, behind the `blocking` feature that is
on by default, and `libtmux::tokio`, behind the additive `tokio` feature.

`libtmux-core`, `libtmux-macros`, `tmux-workspace` and `tmux-mcp` keep their
names. Neither retired package receives another release. Their history ends
at the 0.2.0 tags: the changelogs of [`libtmux-blocking`][blocking-tag] and
[`libtmux-tokio`][tokio-tag].

### Replace the dependency

| 0.2.0 dependency | Replace with |
| --- | --- |
| `libtmux-blocking` | `libtmux` |
| `libtmux-tokio` | `libtmux` with default features off and the `tokio` and `query` features on |
| `libtmux-blocking` and `libtmux-tokio` together | `libtmux` with the `tokio` feature, which keeps `blocking` on |
| `libtmux` with `features = ["tokio"]` | No change |

Each retired package enabled `query` by default, and `libtmux` enables
`blocking` and `query`. Turning default features off drops `query` with
`blocking`, so name it again when you filter listings. The other features keep
their names: `plan`, `control-mode`, `derive`, `serde`, `schema`, `tracing` and
`test-support`.

For a Tokio-only service, this replaces `libtmux-tokio`:

```console
$ cargo remove libtmux-tokio
```

```console
$ cargo add libtmux --no-default-features --features tokio,query
```

### Update the imports

| 0.2.0 import | Now |
| --- | --- |
| `libtmux_blocking::Server` | `libtmux::Server`, or `libtmux::blocking::Server` |
| `libtmux_tokio::Server` | `libtmux::tokio::Server` |
| `libtmux_blocking::test::TestServer` | `libtmux::blocking::test::TestServer` |
| `libtmux_tokio::test::TestServer` | `libtmux::tokio::test::TestServer` |
| `libtmux_core::NewSession`, `PaneKey` and the other shared values | `libtmux::NewSession`, `libtmux::PaneKey` and so on |
| `libtmux_core::plan`, `libtmux_core::query` | `libtmux::plan`, `libtmux::query` |

The crate root re-exports the shared values: keys, receipts, snapshots,
`NewSession`, `PaneWait`, `CaptureOptions`, the limits and the error kinds. Each
driver module still re-exports the ones it uses, so `libtmux::tokio::NewSession`
and `libtmux::NewSession` are the same type. A program that needs only the
shared values, such as an offline tool, can still depend on `libtmux-core`.

Before:

```rust,ignore
use libtmux_blocking::{PaneWait, Server};
use libtmux_core::NewSession;
```

After:

```rust
use libtmux::{NewSession, PaneWait, Server};
```

Before:

```rust,ignore
use libtmux_core::PaneKey;
use libtmux_tokio::Server;
```

After:

```rust
use libtmux::PaneKey;
use libtmux::tokio::Server;
```

`libtmux::Server` is the blocking `Server`. A build with default features off
and `tokio` on has no root `Server`, and `use libtmux::Server;` fails with
E0432. Name `libtmux::tokio::Server` there. A program that enables both clients
should write `libtmux::blocking::` or `libtmux::tokio::` in full, because a
blocking `server.sessions()?` also compiles inside an `async fn`, where it
blocks the runtime thread.

### Handle the blocking `Server::at` changes

`Server::at(socket)` now behaves the same on both clients. It starts from the
builder defaults: a 30-second request deadline, 32 MiB of stdout and 1 MiB of
stderr per command. The 0.2.0 blocking shortcut differed in four ways.

- It returned `std::io::Error`. It returns `libtmux::Error`, so a caller that
  boxed the error needs no change, and a function that returned
  `std::io::Result` now returns `Result<_, libtmux::Error>` or maps the error.
- It gave each request five seconds. It gives each request 30. Set
  `default_timeout` on the builder to keep the shorter deadline.
- It refused a relative path. It joins a relative path to the working directory
  captured when the client is built.
- It set the dispatch admission timeout to zero, so a client with every
  dispatch slot busy returned `Error::Overloaded` at once. It now waits for a
  slot until the request deadline. Pass
  `DispatchLimits::default().acquire_timeout(Some(Duration::ZERO))` to the
  builder's `dispatch_limits` to restore that.

Before:

```rust,ignore
use libtmux_blocking::Server;

fn main() -> std::io::Result<()> {
    let server = Server::at("/tmp/work.sock")?;
    server.shutdown().map_err(std::io::Error::other)
}
```

After:

```rust
use libtmux::Server;

fn main() -> Result<(), libtmux::Error> {
    let server = Server::at("work.sock")?;
    server.shutdown()
}
```

To keep the five-second deadline of 0.2.0:

```rust
use libtmux::Server;
use std::time::Duration;

fn main() -> Result<(), libtmux::Error> {
    let server = Server::builder()
        .socket_path("work.sock")
        .default_timeout(Duration::from_secs(5))
        .build()?;
    server.shutdown()
}
```

The Tokio client gains the same shortcut. `Server::at(path)?` replaces
`Server::builder().socket_path(path).build()?` where the builder set nothing
else. See [Request limits](#request-limits) to migrate a blocking call that
supplies `RequestOptions`.

### Configure both clients once

A program that held both clients on one socket configured each builder. A
`ServerConfig` collects the socket and budgets once, then builds either client.
`blocking` and `tokio` borrow the configuration, so one value builds both.
`ServerConfig` exists when `blocking` or `tokio` is on.

Before:

```rust,ignore
let blocking = libtmux_blocking::Server::builder().socket_path(&socket).build()?;
let service = libtmux_tokio::Server::builder().socket_path(&socket).build()?;
```

After:

```rust
use libtmux::ServerConfig;

fn main() -> Result<(), libtmux::Error> {
    let config = ServerConfig::at("work.sock");
    let blocking = config.blocking()?;
    let service = config.tokio()?;
    assert_eq!(blocking.socket_path(), service.socket_path());
    Ok(())
}
```

A `PaneKey` from either client reaches the other unchanged, so a script can
create a session and hand `created.pane()` to the Tokio client.

### Reuse a buffer name

Both clients take `Option<&[u8]>` for the name in `set_buffer`, `load_buffer`,
`save_buffer` and `paste_buffer`. Change `Some("notes")` to `Some(b"notes")`.
For a name from `buffer_names()`, pass `Some(name.as_bytes())`. This preserves
names that older versions of tmux accept even when they contain invalid
UTF-8. Calls with `None` stay the same.

### Derive

`#[derive(libtmux::Filterable)]` serves both clients, and
`libtmux::blocking::Filterable` and `libtmux::tokio::Filterable` name the same
derive. Replace `libtmux_tokio::Filterable` or `libtmux_blocking::Filterable`
with one of those paths. The hidden `BlockingFilterable` and `TokioFilterable`
derives in `libtmux-macros` are removed. They were not documented, so no
caller needs to act, and the derive no longer looks for `libtmux-blocking` or
`libtmux-tokio`.

### Capability identifiers

`capabilities.json` names each client API by its `libtmux` path, such as
`libtmux.blocking.Server.run_plan` and
`libtmux.tokio.control.ControlMode.attach`, in place of the `libtmux_blocking.`
and `libtmux_tokio.` identifiers. Match on the new identifiers if you read the
manifest.

## Move from 0.1.2 to the native drivers


The facade defaults to `libtmux::blocking::Server`. For async code, enable the
`tokio` feature and import `libtmux::tokio::Server`. A program using both
imports can pass a `libtmux::PaneKey` between them. Offline tools can depend on
`libtmux-core` alone.

| In 0.1.2 | In the native clients |
| --- | --- |
| Root `Server` with async methods | `libtmux::tokio::Server` |
| `blocking::Runtime::run` around session creation, listing or pane capture | `blocking::Server::new_session`, `snapshots`, `observe_pane` and `capture` |
| `blocking::Runtime::run` around pane input, a window split or a plan | Call blocking `Pane::send_keys`, `Window::split` or `Server::run_plan` directly. Enable `plan` for plan execution. |
| `NewSessionOptions` or `plan::NewSession` | Shared `NewSession` |
| Session handle returned by creation | `CreatedSession` with the three IDs and daemon generation |
| `plan.run(&server, planner)` | `server.run_plan(&plan, planner)` on either server. Await the Tokio call. |
| `plan.run_over_control_mode(&sender)` | `sender.run_plan(&plan)` on either control sender. Await the Tokio call. |

Use `libtmux::Error` as the return error when calling either live client with `?`.
The blocking and Tokio namespaces re-export that same Rust type. For low-level
operation failures, such as an unfinished cleanup from `close_ordinary()`,
inspect the nested `libtmux::OperationError` via `error.operation_error()`.

Use the pane key on the receipt for a capture. To read session metadata,
pass the receipt to either client's `inspect_session`. If session creation
fails, `error.creation_receipt()` can still identify the session a hook
left behind. Use that receipt for inspection or cleanup. An unknown effect
means the session may already exist, so replaying creation can duplicate
the action. [Architecture decision](adr/0001-native-blocking-and-tokio.md)

Window creation and pane splitting also return generation-bound receipts.
A failing hook can leave the object alive. Use the verified `CreatedWindow`
or `CreatedPane` on the error to inspect or remove that object. Without a
verified receipt the effect remains unknown.

To use a blocking session as a live handle, call `server.inspect_session(&receipt)?`.
Use `session.new_window("build")?` and `window.split(SplitDirection::Below)?`
to get a window and pane. `pane.send_keys("Space")?` sends five literal bytes.
`pane.send_key_names(["Enter"])?` sends the named key.
`pane.wait_for_text(needle, timeout)?` returns a `PaneWait` outcome.

`Planner::Marked` has been removed in favour of `Planner::Folding`. A creation
runs first to obtain its pane ID so later commands can share an invocation using
that exact target, leaving the operator's pane mark available. Read each
invocation's operation indices from `Planner::steps`. The planner returns
`false` from `Step::is_marked` and no longer emits `StepReason::MarkedFold`.

### Shared types and transport APIs

Application code can import shared types such as `NewSession`, `PaneKey` and
`PaneSnapshot` directly from `libtmux`. To validate a known option without opening a server,
look it up with `libtmux::options::option_schema` and call `check` on the
returned schema. Transport authors can import
`Operand`, `Capture`, `ObservePane`, `Reply`, receipt markers, version probes and
the control protocol from `libtmux::protocol`. The runtime-independent
`libtmux-core` crate also exposes those facilities directly.

### Pane capture

An ordinary full-screen capture launches two short-lived tmux clients. The
first reads the pane identity, daemon version and viewport. The second checks
the generation, pane and viewport in the same queue as `capture-pane`. The
decoder uses the observed height to separate screen bytes from text printed
by an `after-capture-pane` hook. If the viewport changes between the two
commands, the capture can return a read error and discard the bytes.
[Pane capture and polling waits](contracts.md#pane-capture-and-polling-waits)

### Request limits

| Configuration | Timeout per request | Stdout limit | Stderr limit |
| --- | ---: | ---: | ---: |
| Blocking or Tokio `Server::builder()` or `Server::at(socket)` | 30 seconds | 32 MiB | 1 MiB |

Both builders accept `default_timeout` and `output_limits`. Start a blocking
override with `RequestOptions::default()`. Omitted settings inherit the server's
policy, including an unbounded deadline. Replace the `cancellation` field with
`.cancellation(token)` and `bytes_per_stream` with `.max_stdout_bytes(bytes)`
and `.max_stderr_bytes(bytes)`.

Pass `RequestTimeout::After(duration)` to `.timeout(...)` to start a fresh
budget at call entry, or `RequestTimeout::At(deadline)` to share an absolute
deadline across calls. To keep the old explicit defaults, set the timeout to
five seconds and both limits to 1 MiB.

Earlier migrations accompany the source version they describe.
[0.1.2 migration notes](https://github.com/libtmux/libtmux-rs/blob/1027012583abdc8b07ea0fd071e0c6cacb051278/crates/libtmux/docs/migration.md)

[blocking-tag]: https://github.com/libtmux/libtmux-rs/blob/libtmux-blocking@v0.2.0/crates/libtmux-blocking/CHANGELOG.md
[tokio-tag]: https://github.com/libtmux/libtmux-rs/blob/libtmux-tokio@v0.2.0/crates/libtmux-tokio/CHANGELOG.md
