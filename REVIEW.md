# Code and architecture review (`libtmux/libtmux-rs`)

Posture: `experimental` (pre-1.0 Rust workspace for tmux; align observable
semantics, target resolution, capability contracts, and error taxonomy with
`libtmux/central` while expressing APIs in native Rust idioms).

Review the complete change against `<base>`, including untracked files. Report
all findings in one pass without editing files. Follow
[writing rules](.github/WRITING.md) and the organization
[AI policy](https://github.com/libtmux/.github/blob/HEAD/AI_POLICY.md).

## 1. Layer ownership

| Layer | Crates and paths | Owns | Must not own |
| --- | --- | --- | --- |
| Pure domain and wire | `crates/libtmux-core` | Object identities, target formatting, format catalog (`src/formats/catalog.rs`), query plans, capability metadata, and wire/control-mode reply decoding | Subprocess spawning, socket I/O, Tokio tasks, or CLI/MCP presentation |
| Native clients and facade | `crates/libtmux-blocking`, `crates/libtmux-tokio`, `crates/libtmux` | Blocking and Tokio clients, `-C` control-mode session and supervisor lifecycles, `TmuxText` byte boundaries, and shared domain operations | YAML workspace schemas, MCP tool descriptions, library `.unwrap()`/`.expect()`/`panic!`, or fixed `sleep` polling |
| Derive macro | `crates/libtmux-macros` | `#[derive(Filterable)]` expansion for downstream structs | Becoming a dependency of `crates/libtmux` itself |
| Outer adapters | `crates/tmux-mcp`, `crates/tmux-workspace` | MCP server tools/resources and tmuxp-style YAML workspace CLI/library consuming `libtmux` from outside | Raw `tmux` subprocess workarounds for missing `libtmux` capabilities or duplicated wire parsing |
| Harness, tools, and fuzzing | `scripts/sandbox/`, `tools/readme-tests`, `tools/native-api`, `tools/mcp-swap`, `fuzz/` | Isolated `/tmp/libtmux-rs-test/` (`tmux -L <socket> -f /dev/null`) execution, README/doctest checks, blocking codegen, and parser fuzz targets | Touching sockets outside `/tmp/libtmux-rs-test/` and `/tmp/libtmux-rs-dev/` or leaking live tmux servers |

### Changing the map

Do not `BLOCK` against `<base>:REVIEW.md`'s prior owner row when a pull request
migrates an invariant cleanly to a single owner, updates callers,
`docs/public-api.txt` (when public items change), tests, and `REVIEW.md` in the
same diff, and states the old and new owner in the pull request description.
Weigh any boundary-adapter or ownership-transfer counter-case before blocking
on placement.

### Rejected here

- **Adapter workarounds in `crates/tmux-mcp` or `crates/tmux-workspace`**:
  extend `crates/libtmux-core`, `crates/libtmux-blocking`,
  `crates/libtmux-tokio`, or `crates/libtmux` when downstream tools hit a
  library gap, and check sibling blocking and Tokio entry points together.
- **Control-mode and subprocess lifecycle hazards**: check split-frame reads,
  octal escape decoding, `%begin`/`%end`/`%error` pairing, and process-group
  signaling/reaping on drop or cancellation. Reject fixed `sleep` loops where
  `Pane::wait_for_text`, `Pane::wait_for_quiet`, format queries, or `%end`
  notifications provide deterministic readiness.
- **Ambient tmux server access or socket leaks**: live tmux integration tests
  must isolate state with `TestServer` or `tmux -L <socket> -f /dev/null` under
  `/tmp/libtmux-rs-test/` and leave `fixture-root` empty on exit.
- **Capability-claim drift or Python copy-paste**: `README.md`, crate READMEs,
  `capabilities.json`, and `crates/libtmux-tokio/docs/format-coverage.txt` may
  claim only implemented, tested behaviour. Reject Python-era instructions on
  Rust crates (`mypy`, `## Python typing`), UTF-8 assumptions over `TmuxText`
  bytes, and unchecked `.unwrap()`, `.expect()`, `let _ =`, or
  `.unwrap_or_default()` on fallible tmux output in library code.
- **Silent partial multi-step failure**: when a plan, workspace build, or
  control sequence spans multiple side effects, verify what state persisted if
  step `N` fails and what `Error` reports to callers before retry.

## 2. Regression baseline and decision

1. For bug fixes and behavioural changes, reproduce the failure on `<base>`
   against a real isolated tmux server rather than a mocked owner, and pin
   version-specific tmux wording with a `real_tmux_compat_…` test and
   `libtmux_core::since`. When a follow-up commit fixes a defect introduced
   earlier in the same open pull request that did not exist on `<base>`, cite
   `<pre_fix_head>` and prove the regression test fails there.
2. Verify that restoring modified non-test production files and removing newly
   added production files makes the new test fail for the expected reason, then
   restore production files and pass the workspace gates (`cargo fmt`,
   `clippy`, `test`, `doctest`, `docs`, and `scripts`). Track any temporary
   upstream workaround in `.github/workarounds.toml` when introduced.
3. Emit `BLOCK` or `NO FINDINGS` (plus optional non-blocking `NOTE` items).
   Every `BLOCK` must cite the file and broken rule or failing input, and state
   a concrete test, command, or code observation that would prove the finding
   wrong.
