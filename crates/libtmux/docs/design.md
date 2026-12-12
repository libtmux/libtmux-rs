# Rust client design

`libtmux` offers native blocking and Tokio clients as modules of one crate.
[Architecture decision](adr/0001-native-blocking-and-tokio.md) ·
[One application crate](adr/0002-one-application-crate.md)

## Contents

- [Where a change belongs](#where-a-change-belongs)
- [Identity and effects](#identity-and-effects)
- [Verification](#verification)

## Where a change belongs

| Owner | Owns |
| --- | --- |
| `libtmux-core` | IDs, byte-preserving text and arguments, command encoding, receipt decoding, version rules, offline plans and filters |
| `libtmux::blocking` (`crates/libtmux/src/blocking`) | Blocking subprocesses, persistent control, deadlines, cancellation and child cleanup |
| `libtmux::tokio` (`crates/libtmux/src/tokio`) | Async process I/O, control connections, live handles and execution of shared plans |
| `libtmux` | Runtime selection (the root `Server` and `ServerConfig`), root re-exports and the two driver modules |

Neither module names the other: a key from one is accepted by the other
because both take it from `libtmux-core`.

## Identity and effects

A tmux ID belongs to the daemon that issued it. The socket path identifies
the endpoint. The daemon PID and whole-second start time identify the
observed generation. A PID reused in the same second is indistinguishable.
A dependent command checks its expected generation in the tmux queue before
using an ID. A window can occupy several session indexes. Operations that
remove a link also need its observed session and index.

When an ordinary client refreshes a session, window or pane, tmux checks the
generation before running the listing. Pane metadata and capture each check
it again in their own command queue. A reply that identifies a different
daemon yields `Error::ServerGenerationChanged`. Use `Error::is_object_gone`
to decide when to discard the handle and look up the object again. A syntax
error from a raw command does not identify a replacement.

`NewSession` defines the command, literal and format operands, and receipt
decoder for both drivers. An ordinary subprocess must preserve the receipt
even if a later hook fails. Failure before submission, acknowledged creation
and a lost acknowledgement have different replay consequences. Read the
receipt and effect classification before deciding whether to issue another
mutation. [Failure and control contracts](adr/0001-native-blocking-and-tokio.md)

`find_or_create_session` asks tmux to choose between an exact name lookup
and a detached creation in one command queue. Only `SessionOutcome::Created`
carries a cleanup receipt. Both outcomes supply a key for `session_by_key`.
If the session disappears, that key no longer resolves, even when someone
else creates a new session with the same name.

## Verification

CI checks the normal dependency graph of external programs, runs private
real-tmux fixtures and exercises the examples from the packaged crates.
The release gate also runs the examples copied from rendered HTML and
Markdown. A successful preview applies to the source revision it built.

The published 0.1.2 design explains the original Tokio executor, format
dialects, query grammar and test fixtures. [0.1.2 design](https://github.com/libtmux/libtmux-rs/blob/1027012583abdc8b07ea0fd071e0c6cacb051278/crates/libtmux/docs/design.md)
