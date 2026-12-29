---
port: rs
route: topics/architecture
title: Architecture
description: Locate operations, distinguish snapshots from live commands, and find their implementation.
sidebar:
  label: Architecture
  group: Topics
  order: 2
tableOfContents: true
---

A server handle selects a tmux server. Object IDs select sessions, windows, and
panes within it. For the object hierarchy and stable IDs, start with [Server,
session, window, pane](/concepts/server-session-window-pane/).

<a id="where-behavior-lives-on-the-object-or-through-the-server"></a>

## Calling operations

Session, window, and pane handles carry their ID and server context. Call an
operation on the object you want to change. The examples below send input and
kill that pane.

```rust
pane.send_line("echo hi").await?;
pane.kill().await?; // consumes the handle: see Context managers
```

<a id="a-generated-data-table-under-a-hand-written-surface"></a>

## Reading tmux fields

Object IDs become tmux targets (`-t`). Format variables (`#{...}`) provide
the state returned by tmux.

The format catalogue records each token's tmux name, required context, first
supported release, decoder, and handling of empty values. The blocking and
Tokio clients share the [catalogue][core-formats] and the
[`snapshot` decoders][core-snapshots] in `libtmux-core`.

Handle accessors such as `Pane.current_command` return `Option<T>` when a
value can be absent. Typed field queries return `Availability`, which also
distinguishes an unsupported field from an absent value. See
[Format-token fields](../format-tokens/) for field availability.

<a id="module-layout-by-port"></a>

## Source layout

`libtmux` builds its two clients on [`libtmux-core`][core], which owns
shared values, snapshots, [option schemas][core-options], and
[hook values][core-hooks]. The [`libtmux` crate][libtmux-source] holds the
[`libtmux::blocking`][blocking] and [`libtmux::tokio`][tokio] clients. Each
owns its I/O and [options and hooks](../options-and-hooks/), and defines its
own server, session, window, and pane handles, with additional operations in
each object's subdirectory.

The blocking client is on by default through the
[`blocking` feature][blocking-feature], and the crate root's `libtmux::Server`
is its `blocking::Server`. Enable the [`tokio` feature][tokio-feature] for the
asynchronous calls above. That client's handles are `tokio::Server`,
`tokio::Session`, `tokio::Window`, and `tokio::Pane`. The
[migration guide][migration] maps imports from 0.1.2, and from the 0.2.0
`libtmux-blocking` and `libtmux-tokio` packages, to these modules.

Workspaces and the MCP server are separate crates under
`crates/tmux-workspace/` and `crates/tmux-mcp/`.

[core-formats]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux-core/src/formats/catalog.rs
[core-snapshots]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux-core/src/snapshot.rs
[core]: https://github.com/libtmux/libtmux-rs/tree/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux-core/src
[core-options]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux-core/src/options.rs
[core-hooks]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux-core/src/hooks.rs
[libtmux-source]: https://github.com/libtmux/libtmux-rs/tree/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src
[blocking]: https://github.com/libtmux/libtmux-rs/tree/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/blocking
[tokio]: https://github.com/libtmux/libtmux-rs/tree/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/tokio
[blocking-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L52-L59
[tokio-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L60-L62
[migration]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/docs/migration.md
