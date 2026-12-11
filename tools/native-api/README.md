# Native object model generation

`native-api` renders the runtime-neutral object methods in
`crates/libtmux/src/tokio/` as native blocking methods. The checked-in output
lives in `crates/libtmux/src/blocking/`; users building `libtmux` need no
generator.

Run this from the workspace after changing an object method:

```console
$ cargo run --locked -p native-api
```

The generator parses Rust syntax. It removes async function markers and
await expressions, turns scoped async blocks into lazy closures, and gives
the native object methods the shared `ObjectError` contract. Comments and
literal bytes retain their original spelling. Discovery lists run in order.

Paths into the Tokio module move to the blocking module: `crate::tokio` becomes
`crate::blocking` in code, imports, macro arguments and `pub(in ...)`
visibility, and `crate::tokio::Error` becomes `crate::blocking::ObjectError`.
Documentation examples and links that name `libtmux::tokio` or `crate::tokio`
name the blocking module instead. Any other `tokio` identifier is the runtime
crate: it needs a native adapter and stops generation, as does a `crate::tokio`
spelling left in a string or documentation attribute.

The contracts remain in their canonical source. Runtime-neutral examples
run for both adapters; async examples and unit tests stay with Tokio. Native
transport tests exercise the blocking driver separately. Neither the `blocking`
nor the `tokio` feature enables a test fixture dependency.

`just native-api-check`, included in `just check`, rejects output that differs
from a fresh rendering. The tool accepts individual relative source modules
as arguments for targeted regeneration.

Exit status is zero when generation or comparison succeeds, and one for
invalid input, stale output, parse failures, unsupported runtime calls or
filesystem errors. Summary counts go to stdout; failures go to stderr.
