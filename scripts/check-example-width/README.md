# check-example-width

`just example-width` checks example programs and their Cargo snippets,
Markdown code blocks, and Rust examples written within one doc comment
block or literal `doc` attribute. The source check reads physical newlines.
It counts the entire line, including its indent and comment marker. It
skips hidden Rust setup, console output, and standalone URLs.

The exceptions in [`example-width.toml`](../../.github/example-width.toml)
name a file or an exact line and give a reason. An unused exception fails
the gate. Each example directory's `rustfmt.toml` matches the repository
settings with an 80-column width.

```console
$ uv run --project scripts pytest scripts/check-example-width
```
