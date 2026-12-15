# Complete API programs

Run one task from its imports through daemon cleanup. Each `api_*.rs` file
contains its own entrypoint and error handling; no Rustdoc setup or example
helper is added before execution.

You need a Unix environment, Rust 1.85 or newer, and tmux 3.3a or newer.
Each program starts its own private server.

- Its socket is under `/tmp/libtmux-rs-dev/`, and its configuration is
  `/dev/null`.
- It never connects to the default server or the one `$TMUX` names.

## Run as a separate consumer

Create a binary project.

```console
$ cargo new tmux-example && cd tmux-example
```

Add the published client and the dependencies shared by the examples.

```console
$ cargo add libtmux@=0.3.0-alpha.1 --no-default-features --features tokio,query tempfile@3.20 &&
  cargo add tokio@1.40 --features macros,rt,time
```

Save `src/main.rs` with the contents of the crate's
[`api_construction.rs`](../api_construction.rs).

```console
$ cargo run --quiet
```

To try another task, save its `api_*.rs` from the same crate release as
`src/main.rs`.

## Run a source example

From the repository root, construct a handle and start its private daemon:

```console
$ cargo run --locked -p libtmux --features tokio --example api_construction
```

List sessions, windows and panes, then inspect their relations:

```console
$ cargo run --locked -p libtmux --features tokio --example api_listings
```

Create windows and split from both a window and a pane:

```console
$ cargo run --locked -p libtmux --features tokio --example api_creation
```

Filter a session snapshot with a typed field expression:

```console
$ cargo run --locked -p libtmux --features tokio --example api_query
```

Handle missing, unique and ambiguous matches:

```console
$ cargo run --locked -p libtmux --features tokio --example api_cardinality
```

Send literal text and then a named Enter key:

```console
$ cargo run --locked -p libtmux --features tokio --example api_input
```

Submit a shell command and capture its complete output lines:

```console
$ cargo run --locked -p libtmux --features tokio --example api_capture
```

- `send_keys` sends literal text without Enter.
- `send_key_names` interprets tmux key names such as `Enter`.
- `send_line` submits literal text and Enter in one dispatch.

The input and capture programs wait for the shell prompt before sending, and
compare complete output lines, so the echoed command cannot satisfy the check.

## Replay a documented source revision

Put a checkout of the revision recorded by the API documentation at
`libtmux-source` in an empty working directory. Copy its Cargo manifest,
Rust toolchain file and program, then run the example.

```console
$ mkdir src &&
  cp libtmux-source/crates/libtmux/examples/api-tokio/consumer.toml Cargo.toml &&
  cp libtmux-source/rust-toolchain.toml rust-toolchain.toml &&
  cp libtmux-source/crates/libtmux/examples/api_construction.rs src/main.rs &&
  cargo run --quiet
```

## Results and cleanup

Success goes to stdout, as the task's result rather than process IDs or socket
paths. Errors go to stderr through Rust's `Result` entrypoint. The output
teaches the examples; it is not a format for other programs to parse.

| Exit status | Meaning |
| --- | --- |
| `0` | The task's result checks and cleanup succeeded. |
| nonzero | Setup, a tmux operation, a result check, the deadline or cleanup failed. |

- **Deadlines.** A task has ten seconds, and each command five.
- **Cleanup.** Cancelling a task does not skip it. The program calls
  `Server::kill` to stop only its own daemon, then `Server::shutdown` to close
  the client executor, and reports task and cleanup errors alike.
- **Leftovers.** If cleanup fails, the diagnostic names the retained
  directory. Otherwise the directory is removed, even when the task failed.

## Source mapping

`manifest.json` names each program, its expected output and the public API it
teaches. Check the mapping against the public API inventory:

```console
$ just api-examples
```

`just examples` also runs every program.
