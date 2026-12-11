# example-coverage

`just example-coverage-check` checks crate-root types and derive macros in
all five published packages, and the types directly under `libtmux::blocking`
and `libtmux::tokio` (`--module libtmux::blocking`), which hold what the two
native client crates' roots held before they became modules. It follows
reexports to the defining crate's rustdoc JSON and fails if that evidence is
missing. `just example-coverage`
also reports examples on types in nested public modules. Both commands use
nightly rustdoc and print counts for runnable Rust, compile-only snippets and
expected compiler failures. An ignored example or a non-Rust fence cannot
cover a type. Actual execution is measured by `just doctest` and the example
and installed-package gates. The public API CI job uploads `rust-type-examples`
with the public path, defining crate, source location and example classification
for every visible type, including aliases.

To inspect one crate from a directory containing the sibling rustdoc files:

```console
$ uv run scripts/example-coverage/example_coverage.py --nested target/doc/libtmux.json
```

Run its tests:

```console
$ uv run --project scripts pytest scripts/example-coverage
```
