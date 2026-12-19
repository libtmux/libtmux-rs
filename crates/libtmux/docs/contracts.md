# Client contracts

Both native clients check daemon versions, supervise subprocesses and support
test fixtures. This guide describes the shared command and control guarantees
alongside the Tokio driver's futures, cancellation and shutdown behaviour.

The [Tokio guide](tokio.md) shows how to connect. The
[design guide](design.md) explains ownership, and the [tmux findings](findings.md)
describe the upstream behavior behind each workaround.

## The tmux version check

Every ordinary command checks the connected daemon before dispatch, including
raw commands, chains, and scoped handles. A missing daemon is checked against
the executable that would start it. Unknown versions and failed probes refuse
the operation.

The version probe shares the command's timeout, and a queue guard refuses a
daemon replacement with a different version. The daemon's version is cached.
Every dispatch checks it in tmux's queue. A failed result consistent with a
stale guard invalidates the cache for a fresh probe on the next operation.

An ordinary failed result remains available to the caller. Diagnostic text may
come from the requested commands or hooks, so it cannot prove that a mutation
did not run. No automatic retry follows a guard failure; inspect effects before
repeating a mutation.

A refusal prevents the requested operation from being dispatched. Version
probes and queue guards may still reach the daemon:

- A daemon older than 3.3a, including 3.1 and older, which cannot answer the
  probe at all, is refused as [`Error::UnsupportedTmuxVersion`].
- A report that names no release, such as a bare `master`, `openbsd-*` or
  `3.3a-dev`, is refused as [`Error::UnrecognizedTmuxVersion`].
- A failed probe is [`Error::VersionProbeFailed`], and output that is not a
  version report is [`Error::InvalidVersionOutput`].
- A deadline that passes during the check is [`Error::Timeout`] with
  `before_dispatch` set.

To fix any of them, upgrade tmux and restart the server, or pin the previous
release of libtmux.

The configured executable and the metadata and guard commands the library owns
must retain tmux's native built-in semantics. Owner-defined `command-alias`
redefinitions of those commands are outside this qualification; their contents
run with tmux's own semantics.

[`Server::capabilities`] reports the configured executable and caches that
result, including versions below the floor. Standalone [`Server::cmd`] calls
with `-V` or `-h` invoke the configured executable directly, including on
a handle that shares an attached control connection.

Async operations need an entered Tokio runtime. The default executable is
`tmux`, resolved through the `PATH` captured when the [`Server`] is built. Use
[`ServerBuilder::tmux_executable`] to select another.

## Operations with narrower requirements

Ordinary subprocess operations and polling waits need tmux 3.3a or newer.
Some operations need more, or are refused on particular releases:

| Operation | Qualified daemon |
| --- | --- |
| Ordinary subprocess operations and polling waits | 3.3a or newer |
| Named-buffer deletion or rename, including managed paste cleanup | 3.4 or newer |
| Captured `run-shell` output | 3.5 or newer |
| Control acquisition, pane streams and subscriptions | A daemon ranking at or above 3.7 final |
| Literal `break-pane` | Refused on exact 3.7; available again on 3.7a |
| Literal `split-window -p` | Refused on 3.4; typed percentages use `-l N%` |
| Literal `select-layout` with a layout operand | On 3.3a, a unique preset or standard serialized header; unsafe operands refuse |
| Capture flags `-T` / `-F` | 3.4 / 3.7 or newer |
| Literal `refresh-client -l` (clipboard query) | 3.6a or newer; earlier releases can stop the server |

Managed control acquisition accepts a daemon ranking at or above 3.7 final,
including `3.8` and `next-3.8`; `next-3.7` and 3.7 release candidates rank
below it and refuse. Eligibility comes from the checked daemon and assumes a
natively compatible client/daemon pair.

If your tmux executable is a wrapper script or a compiled launcher, give its
helper an absolute path. Before opening a control connection, both
`libtmux::tokio` and `libtmux::blocking` pin ELF binaries on Linux via
`/proc/self/fd` and pin scripts and non-Linux targets via a private copy
(`client`). Both clients pass the resolved launcher path as `argv[0]` so
multi-call shims such as `mise` identify the tool. A `#!` script whose helper is
found relative to `$0`, or a compiled launcher on non-Linux targets that
inspects `/proc/self/exe` rather than `argv[0]` when executing from a private
copy, can work for ordinary commands and lose its helper when pinned.
`Error::ControlWrapperFailed` names the original `#!` script and retains the
underlying error.

Direct literal argv commands and flat batches are checked before dispatch.
`Command::requires_tmux` carries a managed staging requirement across the whole
chain. Alias bodies are not read, and shell programs keep native semantics.

On the pinned Linux builds, 3.3a, 3.4 and 3.5 clients cannot register a control
connection to an exact 3.7 daemon. Native 3.6 and 3.7d clients can. The older clients exit without
changing the daemon, including on a plain native attachment. Use a compatible
client for control; this does not raise the 3.3a subprocess baseline.

## Pane capture and polling waits

A viewport capture returns the grid bytes and their native trailing newline.
`Pane::capture_with` splits the selected range into lines while preserving a
single blank row (`[""]`), returns an empty vector when `-P` has no pending
escape sequence, and preserves printed trailing spaces on `-J` captures without
adding unwritten blank-cell padding on tmux 3.3a and newer. Text waits inspect
scrollback and visible screen lines, so pre-existing scrollback or echoed shell
commands satisfy a wait unless distinct output is computed at runtime. A
message printed by an `after-capture-pane` hook cannot satisfy the wait. The
hook can still change tmux state.

For a fixed row range, the ordinary client checks the pane identity and
extent in the same queue as the capture. If a resize or a change to scrollback
invalidates the observed extent, the read fails. The caller can inspect the
same pane again. Pending escape sequences use tmux's octal encoding so a NUL
byte survives the client pipe. Joined rows have no
fixed count. A qualified one-shot control client can distinguish the capture
reply from later hook replies. On an unqualified client and daemon pairing,
the ordinary client checks the global and session hook settings in the capture
queue. A configured capture hook yields `Error::JoinedCaptureHook` from
`libtmux-core`. Using a matching tmux executable allows joined capture with
that hook. A failed observation returns no pane bytes.

The daemon can restart between choosing a client and starting the capture.
If the replacement answers the generation check, the old handle reports
`Error::ServerGenerationChanged` (receipt cleanup via `kill_created_session`
wraps it in `Error::OperationFailure` with `Effect::NotSubmitted`, so check
`is_object_gone()` or `kind()`). `Error::operation_error()` returns
`Option<&OperationError>`, distinct from the nested `driver::Error` in
`OperationFailure`. A 3.8 client already committed to one-shot
control mode can receive no reply from a 3.3a or 3.4 replacement. The request
then times out. A timeout alone cannot establish which daemon answered.

## Pane stream coverage

`Pane::stream_output` checks membership in its private control connection's
current session over that connection. Topology notices and subscriber gaps
repeat the check.
`list-panes -s` includes every window link in the session, including duplicate
links. A pane absent there but still listed server-wide ends the stream with
`PaneOutputEnd::PaneOutsideSession`, classified as `ErrorKind::Transport`.
`PaneOutputEnd::PaneGone` requires absence from the server-wide listing and is
classified as `ErrorKind::ObjectGone`. Opening uses the same checks.

These are sampled observations. A pane can leave and return between checks,
and notifications can be lost during a subscriber gap. A successful check
does not establish uninterrupted output coverage or recover missed bytes.
Reopen the stream after inspecting the pane's current location.

Muting another pane affects this connection's output. tmux can also stop
reading that pane's pty if all attached clients are control clients unable
to consume it. An attached human client keeps reads enabled. Resuming can
deliver pending pty bytes, but does not replay bytes tmux already read while
the connection was muted.

## Commands nested in another command

The guard reads the command it is given and nothing nested in it. A refused
command carried in the text of another command reaches the daemon as written:
inside `if-shell`, `run-shell -C`, `bind-key`, `set-hook`, `confirm-before`, a
menu, a prompt or `choose-*` template, or a brace block. What happens then
depends on the command and the release:

| Nested command | Releases | Result |
| --- | --- | --- |
| `break-pane` without `-n` | exactly 3.7 | The server exits. Fixed in 3.7a. |
| `select-layout` with an invalid string that has no checksum | 3.3 and 3.3a | The server exits. 3.2a and 3.4 answer with an error and stay up. |
| `refresh-client -l` | below 3.6a | The server exits when an attached client leaves or does not answer the clipboard query. |
| `delete-buffer -b NAME`, `set-buffer -b NAME -n` | below 3.4 | Silently acts on the most recent buffer when `NAME` does not exist. |
| `split-window -p` | exactly 3.4 | tmux reports an error and nothing changes. |
| `:` or `.` in a session or window name | exactly 3.7 | tmux reports an error and nothing changes. |

On exact tmux 3.7, name every `break-pane` you nest or bind with `-n NAME`,
including the one the `prefix !` binding runs, or upgrade to 3.7a or later. A
direct literal `break-pane` is refused on exact 3.7 whatever its flags.

Upstream sources:

- the [`break-pane` fix](https://github.com/tmux/tmux/blob/3.7a/CHANGES#L3) in
  3.7a, and its
  [cause](https://github.com/tmux/tmux/blob/3.7/cmd-break-pane.c#L117-L124)
- the [`prefix !` binding](https://github.com/tmux/tmux/blob/3.7/key-bindings.c#L358)
- the [clipboard query](https://github.com/tmux/tmux/blob/3.6a/CHANGES#L21)

## Deadlines, cancellation, and shutdown

Each subprocess command runs in an isolated process group with a supervised
deadline, 30 seconds by default and configurable through
[`ServerBuilder::default_timeout`]. The deadline starts before the command
waits for dispatch capacity.

Parked channel clients use a separate `DispatchLimits::max_parked` budget,
16 by default, shared across clones and handles derived over control mode.
It covers clients through reaping and signals retained for later waits.
At capacity, `Error::ParkedLimitExceeded` refuses a new client immediately;
same-channel joins, signal and unlock can still proceed. Consuming a kept
signal returns its place. Fresh discovery of a different daemon retires
the prior generation's state and clients without delivering old signals.

Literal raw `wait-for` commands and flat chains use this budget while
retaining the ordinary request deadline. Alias bodies and nested scripts
keep native semantics, the ordinary deadline and ordinary capacity.

On timeout the subprocess supervisor signals the group and waits for the
direct child. An awaited command reports a cleanup failure alongside the
original error. If the one-second cleanup allowance expires, it returns
`Error::OperationCleanupPending`. Dropping the future leaves cleanup with
the supervisor while Tokio is running. The signal reaches the tmux client.
The daemon can still carry out a command it already received, so retrying a
mutation can repeat its effect.

A control-mode connection has its own isolated process group. Its attach
handshake and each command response use the same default timeout. A response's
deadline starts before its line is written and ends with the complete block.
Dropping both handles terminates and reaps the connection.

[`Server::shutdown()`] is shared by all clones. It cancels active subprocess
work, closes control connections the server owns, and rejects later commands
and attaches. A routed server shares its ordinary subprocess pool with the
source server and other routes. Shutdown drains that pool and ends dispatch
through the routed view. The borrowed sender and event receiver remain with
the owner of their connection.

Shutdown also drains cleanup for `Server::with_session` scopes, including
ones the caller dropped. Cleanup uses the existing subprocess limit and the
session's checked daemon generation. Let active callbacks finish or drop
their scope futures before awaiting shutdown.

If draining takes longer than one second, shutdown returns
`Error::ShutdownPending`. Keep Tokio running and call
`server.shutdown().await` again. Once cleanup finishes, successive calls
report the first ordinary child-cleanup failure and the first
`Error::ScopedCleanupFailed` from an abandoned session scope, if either
occurred. Closing an event or pane output stream uses the same allowance.
Its connection task continues reaping after the caller returns.

## Errors

[`Error`] has a variant per failure mode, and [`Error::kind`] reduces those to
the decision a caller makes. [`Error::is_object_gone`] is the branch most
programs write, because an object disappearing is an ordinary race and the
request was fine.

[`Error::is_transient`] answers the narrower replay question: `true` means the
same call can be repeated without duplicating an effect and may work after the
condition clears. A timeout is `false` even when the server handle remains
usable, because tmux may have completed the command before its caller stopped
waiting.

[`ErrorKind::PartialEffect`] means tmux accepted an effect before a later
step failed. This includes [`Error::AfterEffect`] and a failed read after
`new_session_handle` created a session. In the latter case, pass the receipt
from `error.creation_receipt()` to `inspect_session` or `kill_created_session`.
The source explains the later failure. `is_transient` is `false` for the
whole call because replay may repeat the accepted effect.

A listing keeps the reason it failed. [`Server::sessions`] returns
`Result<Vec<Session>>`, so an unreachable tmux is an error and a running tmux
with no sessions is an empty list.

A caller that would rather show nothing writes
`sessions().await.unwrap_or_default()`, which suits a status line. A
reconciler that reads "no sessions" from an outage will delete everything, so
it should match on the error.

## The test guard

`test-support` exports [`TestServer`], the same guard this crate's own suite
uses. Each guard runs a tmux child on its own socket. Its config sets
`default-shell` and `default-command` to `/bin/sh`.

The child inherits `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `LANG`, `LC_ALL`,
`LC_CTYPE` and `TMUX_TMPDIR` when set. The guard sets `TERM` itself.

`shutdown().await` closes clients owned by the shared server, waits for the
daemon and reports cleanup failures. A separate control client in the same
process can still hold a socket link. Close it first to let shutdown confirm
removal. On drop, the last client releases the directory after the daemon
has stopped. Cleanup on drop is best effort, even after runtime teardown.
On Linux, cleanup also sweeps processes by an exact environment marker
through pidfds, so PID reuse cannot redirect a signal.

`LIBTMUX_TEST_TMUX` points the guard at a specific build when one release
matters.

[`Error`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error/
[`Error::kind`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-kind/
[`Error::is_object_gone`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-is_object_gone/
[`Error::is_transient`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-is_transient/
[`Error::AfterEffect`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-aftereffect/
[`ErrorKind::PartialEffect`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-errorkind-partialeffect/
[`Error::UnsupportedTmuxVersion`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-unsupportedtmuxversion/
[`Error::UnrecognizedTmuxVersion`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-unrecognizedtmuxversion/
[`Error::VersionProbeFailed`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-versionprobefailed/
[`Error::InvalidVersionOutput`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-invalidversionoutput/
[`Error::Timeout`]: https://libtmux.org/en/rs/latest/reference/libtmux_core-driver-error-timeout/
[`Server`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server/
[`Server::capabilities`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-capabilities/
[`Server::cmd`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-cmd/
[`Server::sessions`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-sessions/
[`Server::shutdown()`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-server-shutdown/
[`ServerBuilder::tmux_executable`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-serverbuilder-tmux_executable/
[`ServerBuilder::default_timeout`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-serverbuilder-default_timeout/
[`TestServer`]: https://libtmux.org/en/rs/latest/reference/libtmux-tokio-test-testserver/
