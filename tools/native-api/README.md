# Native object model generation

`native-api` renders the runtime-neutral object methods in `libtmux-tokio`
as native blocking methods. The checked-in output belongs to
`libtmux-blocking`; users building either package need no generator.

Run this from the workspace after changing an object method:

```console
$ cargo run --locked -p native-api
```

The generator parses Rust syntax. It removes async function markers and
await expressions, turns scoped async blocks into lazy closures, and gives
the native object methods the shared `ObjectError` contract. Comments and
literal bytes retain their original spelling. Discovery lists run in order.
Runtime-specific paths require a native adapter and stop generation.

The contracts remain in their canonical source. Runtime-neutral examples
run for both adapters; async examples and unit tests stay with Tokio. Native
transport tests exercise the blocking driver separately. No test fixture dependency enters either
package's normal dependency graph.

`just native-api-check`, included in `just check`, rejects output that differs
from a fresh rendering. The tool accepts individual relative source modules
as arguments for targeted regeneration.

Exit status is zero when generation or comparison succeeds, and one for
invalid input, stale output, parse failures, unsupported runtime calls or
filesystem errors. Summary counts go to stdout; failures go to stderr.
