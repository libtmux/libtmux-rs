---
port: rs
route: topics/socket-and-servers
title: Socket and servers
description: Select a server socket, check liveness, and detect a replacement tmux server.
sidebar:
  label: Socket and servers
  group: Topics
  order: 10
tableOfContents: true
---

A tmux server is selected by its Unix-domain socket. Use different sockets for
independent servers, such as a development session and an isolated test server.
Choose the default socket, a named socket (`-L`), or an explicit path (`-S`).

## Naming a server

The examples use the Tokio client. Enable the
[`tokio` feature][tokio-feature] and import `libtmux::tokio::Server`. The crate
root's `libtmux::Server` is `blocking::Server`, whose calls block instead of
returning futures.

An explicit builder socket path or name wins over environment selection.
Without one, `Server::new()` uses `LIBTMUX_SOCKET_PATH`, then `LIBTMUX_SOCKET`;
empty or whitespace-only values count as unset. With neither set, tmux uses
the server named by `TMUX` inside a pane, or its default socket otherwise.
The [blocking builder][blocking-builder] and [Tokio builder][tokio-builder]
document the same order.

Use `Server::builder().socket_name("work").build()?` for a named socket or
`Server::builder().socket_path(path).build()?` for an explicit path.

```rust
let named = Server::builder().socket_name("work").build()?;
```

Choose either a socket name or a socket path. tmux uses `TMUX_TMPDIR` to
resolve the directory for default and named sockets.

## Is the server actually there?

A server handle does not prove that the target server is running. Use a liveness
check when your program needs to distinguish a live server from an unavailable
socket:

`Server.is_alive` returns a boolean. Use `Server.check_alive` when
you also need to distinguish a failed check from a server that is not alive.

```rust
if server.is_alive().await {
    server.sessions().await?;
}
```

`is_alive()` returns a boolean. Use `check_alive()` when you need failure details.

## Killing a server, and telling two apart

Killing a server ends all its sessions. Use this only for a server your program
owns; for narrower cleanup, kill the session or pane you created.

Call `server.kill().await?` and handle a cleanup failure before returning.

A restarted server can reuse a socket path while having different state. Do
not treat a matching path as proof that a cached object still exists.

[tokio-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L60-L62
[blocking-builder]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/blocking/server/builder.rs#L281-L293
[tokio-builder]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/src/tokio/server/builder.rs#L277-L289
