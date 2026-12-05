<!-- libtmux-logo -->
<div align="center">
  <picture>
    <source srcset="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.svg" type="image/svg+xml">
    <img src="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.png" width="128" height="128" alt="libtmux for Rust">
  </picture>
</div>
<!-- /libtmux-logo -->

<div align="center">

# libtmux-core

[![CI]][actions] [![crates.io]][crate]
[![libtmux.org](https://img.shields.io/badge/docs-libtmux.org-0b7285)](https://libtmux.org/en/rs/)
[![License][license-badge]][license] [![MSRV]][rust-1.85]

[CI]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml/badge.svg
[actions]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml
[crates.io]: https://img.shields.io/crates/v/libtmux-core.svg?label=libtmux-core
[crate]: https://crates.io/crates/libtmux-core
[MSRV]: https://img.shields.io/badge/rustc-1.85+-lightgray.svg
[rust-1.85]: https://blog.rust-lang.org/2025/02/20/Rust-1.85.0/
[license-badge]: https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg
[license]: https://github.com/libtmux/libtmux-rs/blob/master/LICENSE-MIT

`libtmux-core` is the common code used by the blocking and Tokio tmux clients.
Both clients use its IDs, snapshots, options and commands.

Use [`libtmux-blocking`][blocking] or [`libtmux-tokio`][tokio] to inspect or
change a running server. The [`libtmux` facade][facade] provides
`libtmux::blocking` by default. Enable its `tokio` feature to add
`libtmux::tokio`.

Use core directly to check a configuration's option values before connecting
to tmux. Its values and checks need no server connection or async runtime.

</div>

```console
$ cargo add libtmux-core@0.2.0-alpha.1
```

> Before `1.0.0`, any release may change or remove exported identifiers.
> The changelog marks each break. Pin an exact version to keep using the
> release you tested.

## Recognise the tmux objects

The blocking and Tokio clients give you a handle for each tmux object.

| Handle | What it represents |
| --- | --- |
| [`Server`][server-source] | The daemon at a socket, holding sessions, windows, panes and attached clients. |
| [`Session`][session-source] | A named set of window links, with one active window. |
| [`Window`][window-source] | A window's identity, pane layout and panes, shared by every link to it. |
| [`Pane`][pane-source] | A pseudo-terminal and its screen within a window. |
| [`WindowLink`][window-link-source] | A window's placement at one index in one session. |
| [`Client`][client-source] | A process attached to a session through a terminal or control mode. |

Linking a window into another session shares the same panes and layout.
`WindowLink` selects, moves or unlinks that placement. `Window::kill` kills
the window through all its links.

The drivers read the live objects and build their `SessionTree` and
`WindowTree` with [`Server::hierarchy`][hierarchy-source]. Each driver owns
the connections and processes used to do that work.

Follow the [blocking hierarchy example][blocking-hierarchy] or the
[Tokio hierarchy example][tokio-hierarchy] to walk a running server.

## Keep data from tmux

Both clients return the same [session, window, pane and client snapshots][snapshots-source].
They keep the fields read from tmux, including names with non-UTF-8 bytes.

You can keep a snapshot after its session ends, compare it with a later
listing, or read its fields without another tmux command. For a recorded
listing, [`SnapshotList`][list-source] can decode the original reply.

`pane.snapshot().clone()` keeps a `PaneSnapshot` from the last listing.
Use the live pane's `send_line` to type into it and `capture` to read its screen.

The [Tokio example][tokio-pane] types into a live pane and waits for text.
The [blocking example][blocking-pane] passes a saved pane key to
`Server::capture` to read the screen as bytes.

A `WindowKey` identifies one window on one daemon, independent of its links.
`WindowSnapshot` keeps that window's fields. `WindowLinkSnapshot` keeps its
key and the session and index where it was listed.

The same window might be at index 1 in `work` and index 4 in `review`.
Those placements share a `WindowKey` and have different link snapshots.
Renumbering a session can make a saved placement stale.

## Prepare a session

[`NewSession`][new-session-source] describes the session you want. Building
the value takes no I/O.

```rust
use libtmux_core::NewSession;

let request = NewSession::new("work")
    .window_name("editor")
    .start_directory("/tmp")
    .size(120, 40);
```

Pass `request` to either client's `Server::new_session` when you want to
create it. `NewWindow` and `SplitPane` describe window and pane creation in
the same way.

## Keep the IDs of what you created

A new tmux session starts with a window and a pane. The clients'
`Server::new_session` returns core's [`CreatedSession`][creation-source],
which keeps all three IDs.

`created.session()` gives the `SessionId` (`$…`), and `created.window()` gives
the first `WindowId` (`@…`). `created.pane()` borrows the `PaneKey` containing the
first `PaneId` (`%…`) and the daemon it came from.

`created.session_key()` and `created.window_key()` bind the other IDs to
that daemon too. The keys keep its endpoint and generation, because tmux can
reuse an ID after a restart.

Keep this result to capture the pane, find the session again or kill what
you created. A client's `Server::inspect_session` reads the session's current
fields and gives you its live `Session` handle.

If a hook fails after creating the session, the client error’s
`creation_receipt()` can still give you the created objects' IDs so you can inspect or clean them up.

## Use core without a daemon

`libtmux-core` builds for `wasm32-unknown-unknown` and provides identifiers,
snapshots and wire decoding without a tmux process. Enable `query` for typed
filters. The native clients require Unix and a tmux executable.

## Check an option offline

The shared [option definitions][options-source] say where an option belongs
and what values it accepts. Here `history-limit` is a session option that
takes a number.

```rust
use libtmux_core::OptionScope;
use libtmux_core::options::{OptionValue, option_schema};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let history = option_schema("history-limit").ok_or("option is missing")?;
    assert!(history.accepts(OptionScope::Session));
    history.check(&OptionValue::Number(2_000))
        .map_err(|refusal| refusal.to_string())?;
    assert!(history.check(&OptionValue::Flag(true)).is_err());
    println!("history-limit: 2000 accepted, flag rejected");
    Ok(())
}
```

It prints `history-limit: 2000 accepted, flag rejected`. The clients use
those same definitions when reading or setting options.

## Keep hook commands and format values

Core's [`IndexedHooks`][hooks-source] keeps one hook's commands at their
numbered positions. For `after-new-window`, entries at indices 0 and 4 stay
at 0 and 4.

```rust
use std::collections::BTreeMap;
use libtmux_core::{IndexedHooks, TmuxText};

let hooks = IndexedHooks::from(BTreeMap::from([
    (0, TmuxText::from("display-message created")),
    (4, TmuxText::from("display-message ready")),
]));
assert_eq!(hooks.indices().copied().collect::<Vec<_>>(), [0, 4]);
assert!(hooks.get(1).is_none());
```

The clients read and set the hooks held by tmux. Keeping the commands in core
does not install them.

Formats such as `#{pane_current_path}` read tmux's fields; options such as
`history-limit` configure its behaviour. The shared
[format catalogue][formats-source] describes each field's value type and the
versions that provide it.

Core decodes the returned values. The drivers ask tmux to expand the formats
when listing objects or reading a field.

[Ordinary creation receipts for driver authors][encoding-notes] ·
[Changelog](https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-core/CHANGELOG.md)

[blocking]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux-blocking
[tokio]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux-tokio
[facade]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux
[blocking-hierarchy]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux-blocking#filter-panes-and-session-trees
[tokio-hierarchy]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux-tokio#find-sessions-windows-and-panes
[blocking-pane]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux-blocking#read-pane-bytes-or-share-its-key
[tokio-pane]: https://github.com/libtmux/libtmux-rs/tree/master/crates/libtmux-tokio#type-into-a-pane-and-wait
[server-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-tokio/src/server.rs
[session-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-tokio/src/session.rs
[window-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-tokio/src/window.rs
[pane-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-tokio/src/pane.rs
[window-link-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-tokio/src/window/link.rs
[client-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-tokio/src/client.rs
[list-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-core/src/snapshot/list.rs
[snapshots-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-core/src/snapshot.rs
[hierarchy-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-tokio/src/server/discovery.rs
[options-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-core/src/options.rs
[hooks-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-core/src/hooks.rs
[formats-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-core/src/formats/catalog.rs
[new-session-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-core/src/new_session.rs
[creation-source]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-core/src/receipt.rs
[encoding-notes]: https://github.com/libtmux/libtmux-rs/blob/master/crates/libtmux-core/docs/ordinary-creation.md
