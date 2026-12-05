# check-doctests-run

Fails when a doctest shows lines it never runs. rustdoc supplies `fn main`
only when the block has none, so a body that is a hidden `async fn example`
compiles and then runs an empty `main`, and `cargo test --doc` still counts a
pass. The script asks whether each visible line is reached, and fails on a
block with unreached lines, a block of definitions only, and a block that
hides its whole body. `no_run`, `ignore` and `compile_fail` blocks are exempt.

It also lints ordinary examples for direct `TestServer` or `test` module
references, including hidden setup and literal included Rust sources. It
checks explicit `test-support` guards, Cargo target requirements, consumer
manifests and Markdown Cargo blocks. Cargo run/build commands cannot redirect
ordinary work through `reader_fixture` or enable `test-support`.
`no_run` exempts reachability, not fixture use.

This is a construction check over the published line-doc and Markdown fences,
literal `include_str!` paths and Cargo example declarations. It does not
resolve Rust names or Cargo feature aliases. Compilation and execution of the
readers without `test-support` check those dependencies.

The exceptions name the two `test` API modules, the `sweep` fixture cleanup
program and the three README sections that teach owning a test daemon.
Test and benchmark harnesses remain fixture users. Add an exception only when
fixture ownership or teardown is the example's subject.

Every repository or package README containing Rust must reach a `doc`
attribute. A constant that includes the file does not compile its examples.
This checks source wiring; the doctest run checks the selected features.

It reads Rust doc comments and the Markdown files `include_str!` pulls in.
`just doctests-run` scans the crates and the repository README's private
adapter, and so does `just check` in CI.

```console
$ uv run scripts/check-doctests-run/check_doctests_run.py \
    crates tools/readme-tests
```

Run its tests:

```console
$ uv run --project scripts pytest scripts/check-doctests-run
```
