# run-examples

Runs every shipped example to completion against a tmux server the script
owns, and fails when one exits nonzero, does not print what it exists to show,
or leaves a socket in `/tmp/libtmux-rs-dev`. `cargo test --all-targets`
compiles an example and never runs it, so an example that fails at runtime
passes every other gate.

After the build, each example and the sandbox check have two minutes to exit.
The deadline covers the MCP handshake, the last byte of output and process exit.
If a command times out, the runner names it, stops its process group and marks
the run as failed. The shared fixture stays up for the remaining examples.

The `readonly` example must return `serverInfo` in the result of the
`initialize` request. Notifications and replies to other requests leave
stdin open. An error reply closes stdin and fails the example.

`TABLE` in the script has one row for each example: its crate, features,
arguments, a driver for its standard input, the line it must print, what
it needs, and its arena artifact ID. The script checks the table against
`cargo metadata` in both directions, so an added example with no row fails and
so does a row naming an example that is gone. A `pane` example reads `$TMUX`
as a process inside a pane does, and is handed the fixture server by name.
A `socket` example receives the same private socket path as an argument.
The `native_workflow` program and the mixed reader run as copied binaries
against that socket. Their before-and-after session IDs and daemon generation
must match. Copying the binaries at build time also keeps a later build from
replacing the binary a reader is about to run.
Before running the table, the script points every server selector at the fixture
and starts `inspect` in the sandbox. It must report that the default socket
has no server and exit successfully.

## Documentation arena

Run the built `libtmux` examples `inspect` and `find`, which need the `tokio`
feature, directly when
the documentation supervisor lends them a server. A nonempty
`LIBTMUX_ARENA_DESCRIPTOR` requires `LIBTMUX_ARENA_ARTIFACT` to be
`rust-inspect` or `rust-find` for the respective binary. Supply the lent
socket in `LIBTMUX_SOCKET_PATH` and the tmux client in `LIBTMUX_TMUX_BIN`.
The named endpoint takes precedence over `$TMUX` and the default socket.
With the descriptor unset or empty, the examples use their ordinary socket
selection.

An arena run that succeeds exits zero and appends one
`LIBTMUX_ARENA_EVIDENCE=` line to its usual output. Its JSON has schema
`1` and contains `artifact`, `challenge`, `server_pid` and `socket_path`.
The client verifies the live socket and reads the daemon PID and
`@libtmux_arena_challenge` before listing objects. It checks the generation
again before emitting evidence. An incomplete loan, an unexpected daemon or
a failed read exits nonzero with a diagnostic on stderr. The supervisor owns
daemon cleanup.

`just examples` runs both modes for each reader. It withholds the loan's
socket while `$TMUX` names a live decoy and checks that a client redirected
to the decoy also fails. A daemon hook makes an otherwise valid loan refuse
the listing. `just check` runs the same gate in CI.

```console
$ uv run scripts/run-examples/run_examples.py
```

Run its tests, which need no tmux server:

```console
$ uv run --project scripts pytest scripts/run-examples
```
