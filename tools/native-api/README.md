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
Rust examples and links that name `libtmux::tokio` or `crate::tokio` refer
to the blocking module in generated docs. A remaining `tokio` identifier
names the runtime crate and stops generation. The generator also rejects
`crate::tokio` in a string or documentation attribute.

The generator reads doc attributes and comments together. In a fenced
Rust example it edits expressions, including the arguments of assertions
and `matches!`. It leaves other macro inputs, strings and non-Rust fences
alone. If an example cannot be parsed as Rust, the generator leaves it
unchanged. Run the doctests for both clients after changing an example.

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
