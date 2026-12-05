# Move from 0.1.2 to the native drivers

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
use `libtmux::OperationError`.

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

## Shared types and transport APIs

Application code can import shared types such as `NewSession`, `PaneKey` and
`PaneSnapshot` directly from `libtmux`. To validate a known option without opening a server,
look it up with `libtmux::options::option_schema` and call `check` on the
returned schema. Transport authors can import
`Operand`, `Capture`, `ObservePane`, `Reply`, receipt markers, version probes and
the control protocol from `libtmux::protocol`. The runtime-independent
`libtmux-core` crate also exposes those facilities directly.

## Pane capture

An ordinary full-screen capture launches two short-lived tmux clients. The
first reads the pane identity, daemon version and viewport. The second checks
the generation, pane and viewport in the same queue as `capture-pane`. The
decoder uses the observed height to separate screen bytes from text printed
by an `after-capture-pane` hook. If the viewport changes between the two
commands, the capture can return a read error and discard the bytes.
[Pane capture and polling waits](contracts.md#pane-capture-and-polling-waits)

## Plan receipts and previews

Both native results expose a shared `PlanReport` through `result.report()`.
Read a receipt with `result.report().created(slot)`, passing the slot from
`Plan::add`. For an interrupted run, `error.plan_report()` gives the completed
prefix and accepts the same slots. A skipped or foreign slot has no receipt.
The index-based `created(step)` accessor still returns the raw ID.

`plan.preview_with(planner)` shows the chosen invocation groups and the
earlier slot and receipt part each dependent operation needs. It runs
offline and omits argument values. Use `preview()` when you need to render
the operations whose targets are already concrete.

## Request limits

| Configuration | Timeout per request | Stdout limit | Stderr limit |
| --- | ---: | ---: | ---: |
| Blocking or Tokio `Server::builder()` | 30 seconds | 32 MiB | 1 MiB |
| Blocking `Server::at(socket)` | 5 seconds | 32 MiB | 1 MiB |
| Blocking `RequestOptions::default()` passed to a `_with` method | 5 seconds | 1 MiB | 1 MiB |

Both builders accept `default_timeout` and `output_limits`. Explicit blocking
request options apply to one call. Set `bytes_per_stream` to override both
pipe limits. `RequestTimeout::After` starts at call entry. `RequestTimeout::At`
shares an absolute deadline across calls.

Call `blocking::Server::close_ordinary` to close admission and drain ordinary
commands across clones. Call `Server::shutdown` to stop owned ordinary, parked
and persistent clients. A borrowed control connection keeps its own lifetime.
Each cleanup stage has a separate bounded allowance.

Earlier migrations accompany the source version they describe.
[0.1.2 migration notes](https://github.com/libtmux/libtmux-rs/blob/1027012583abdc8b07ea0fd071e0c6cacb051278/crates/libtmux/docs/migration.md)
