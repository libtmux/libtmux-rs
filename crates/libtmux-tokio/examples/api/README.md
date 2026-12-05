# Complete API programs

Run one task from its imports through daemon cleanup. Each `api_*.rs` file
contains its own entrypoint and error handling; no Rustdoc setup or example
helper is added before execution.

You need a Unix environment, Rust 1.85 or newer, and tmux 3.3a or newer.
The capability programs use `Server::private()` to own an empty daemon and
reap it on exit. The construction example starts with a plain client to show
which operation starts tmux.

## Run from a checkout

Create the example project next to the `libtmux-rs` checkout. Its
[`Cargo.toml`](consumer.toml) resolves `libtmux-tokio` from that checkout.
The registry release `0.2.0-alpha.1` predates `Server::private()`.

Run these commands from the directory containing the `libtmux-rs` checkout.

```console
$ mkdir -p tmux-example/src
$ cd tmux-example
$ cp ../libtmux-rs/crates/libtmux-tokio/examples/api/consumer.toml Cargo.toml
$ cp ../libtmux-rs/rust-toolchain.toml .
$ cp ../libtmux-rs/crates/libtmux-tokio/examples/api_listings.rs src/main.rs
$ cargo run --quiet
```

To try another task, copy its `api_*.rs` from the same checkout to
`src/main.rs`.

[`watch.rs`](../watch.rs) needs tmux 3.7 or newer and the `control-mode`
feature. Run these commands in the example project.

```console
$ cp ../libtmux-rs/crates/libtmux-tokio/examples/watch.rs src/main.rs
$ cargo add --path ../libtmux-rs/crates/libtmux-tokio --features control-mode
$ cargo run --quiet
```

## Run a source example

From the repository root, construct a handle and start its private daemon:

```console
$ cargo run --locked -p libtmux-tokio --example api_construction
```

List sessions, windows and panes, then inspect their relations:

```console
$ cargo run --locked -p libtmux-tokio --example api_listings
```

Create windows and split from both a window and a pane:

```console
$ cargo run --locked -p libtmux-tokio --example api_creation
```

Watch tmux report a window rename on 3.7 or newer:

```console
$ cargo run --locked -p libtmux-tokio --example watch --features control-mode
```

Rename a window, move a window to another session, or arrange its panes:

```console
$ cargo run --locked -p libtmux-tokio --example api_rename
$ cargo run --locked -p libtmux-tokio --example api_move
$ cargo run --locked -p libtmux-tokio --example api_layout
```

Filter a session snapshot with a typed field expression:

```console
$ cargo run --locked -p libtmux-tokio --example api_query
```

Handle missing, unique and ambiguous matches:

```console
$ cargo run --locked -p libtmux-tokio --example api_cardinality
```

Send literal text and then a named Enter key:

```console
$ cargo run --locked -p libtmux-tokio --example api_input
```

Submit a shell command and capture its complete output lines:

```console
$ cargo run --locked -p libtmux-tokio --example api_capture
```

- `send_keys` sends literal text without Enter.
- `send_key_names` interprets tmux key names such as `Enter`.
- `send_line` submits literal text and Enter in one dispatch.

The input and capture programs wait for the shell prompt before sending, and
compare complete output lines, so the echoed command cannot satisfy the check.

## Results and cleanup

Success goes to stdout, as the task's result rather than process IDs or socket
paths. Errors go to stderr through Rust's `Result` entrypoint. The output
teaches the examples; it is not a format for other programs to parse.

| Exit status | Meaning |
| --- | --- |
| `0` | The task's result checks and cleanup succeeded. |
| nonzero | Setup, a tmux operation, a result check, the deadline or cleanup failed. |

- **Deadlines.** Each capability demonstration has ten seconds.
- **Cleanup.** The private owner waits for its daemon to exit and removes
  its socket directory. The programs call `shutdown` to report cleanup
  errors on success. Returning an error or unwinding a panic drops the owner.
- **Construction.** `api_construction` uses a cold socket to demonstrate
  that building a client leaves tmux stopped until `new_session`. Its
  main task stops tmux and closes the client even if the demonstration panics.

## Source mapping

`manifest.json` names each program, its expected output and the public API it
teaches. Check the mapping against the public API inventory:

```console
$ just api-examples
```

`just examples` also runs every program.
