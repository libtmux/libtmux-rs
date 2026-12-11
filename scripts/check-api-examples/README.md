# check-api-examples

Checks the complete API programs in `crates/libtmux/examples/` against each
target's defining crate inventory. The package owns two version 1 manifests:
`examples/api-tokio/manifest.json` for the Tokio guide programs and
`examples/api/manifest.json` for the mixed-client reader. Both name
`crates/libtmux/docs/public-api.txt` as their inventory and their own
`consumer.toml`. A target such as `libtmux::tokio::Server::builder` is checked
in the `libtmux` inventory; `libtmux_core::CreatedSession::pane` is checked in
`libtmux-core`, even when its program uses the `libtmux` facade.

The check fails on a missing, duplicate or unknown native target, a program
that hides a source helper, a truncated source file, or manifests that
disagree with the `api_*.rs` programs on disk. The two manifests share one
directory of programs, so the programs they name together must be exactly the
programs shipped. The mixed program may own its runtime from a synchronous
`main`; an asynchronous `main` needs `#[tokio::main]`.

Tokio examples keep `cargo run --quiet`. The mixed reader's external-fixture
recipe must match the shell block in the [Tokio guide](../../crates/libtmux/docs/tokio.md#run-the-mixed-example-on-an-isolated-socket).
Only the Cargo invocation changes between the checkout and the standalone program.

`just api-examples` runs it, and so does `just check` in CI. The documentation
build reads the payload that `--output` writes.

```console
$ uv run scripts/check-api-examples/check_api_examples.py
```

Write the exact source payload and hashes:

```console
$ uv run scripts/check-api-examples/check_api_examples.py --output payload.json
```

Run its tests:

```console
$ uv run --project scripts pytest scripts/check-api-examples
```
