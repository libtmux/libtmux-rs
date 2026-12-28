---
port: rs
route: topics/context-managers
title: Ownership and cleanup
description: Scope-based cleanup for tmux objects, and when your program must kill them explicitly.
sidebar:
  label: Ownership and cleanup
  group: Topics
  order: 4
tableOfContents: true
---

A tmux session, window or pane remains until tmux removes it. Dropping a Rust
handle does not stop that object. Give an application a normal `Server` client
and clean up only the resources it creates. See
[Workspaces](/concepts/workspaces/) for a temporary layout example.

<a id="rust-no-async-drop-so-cleanup-is-explicit-or-best-effort"></a>

## Explicit asynchronous cleanup

Rust's `Drop` is synchronous and cannot await an async tmux kill. Keep the
operation result, attempt cleanup, then report both results:

- **`kill(self)` consumes the handle.** Session, window, and pane kill methods
  take `self` by value, preventing subsequent use of that handle.
- **`Server::kill` stops the daemon.** Use it only for a private server that
  this program created. An application attached to another server should
  remove only its own sessions, windows or panes.
- **`Server::shutdown` closes the client executor.** It leaves the daemon
  running. Await it for deterministic client cleanup in the async driver;
  the blocking driver has a synchronous method.

[Capture pane output](../../examples/capture-pane-output/) has a complete
program with a normal `Server`, a private socket and explicit cleanup. It
records the operation result before calling `kill` and `shutdown`, so an
operation failure still reaches cleanup. The [attach
program](../../guides/attaching-to-tmux/) leaves the borrowed server running.

<a id="what-this-means-in-practice"></a>

## Testing cleanup

Test the operation and cleanup failure paths separately. A successful operation
does not prove that cleanup succeeded. Fixture ownership and teardown belong in
[Testing with libtmux](/guides/testing-with-libtmux/).
