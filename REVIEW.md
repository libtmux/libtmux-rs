# Code and architecture review (`libtmux/libtmux-rs`)

Posture: `experimental` (pre-1.0 Rust workspace for tmux; align observable
semantics, target resolution, capability contracts, and error taxonomy with the
libtmux ports documented at [libtmux.org](https://libtmux.org) while expressing
APIs in native Rust idioms).

[Posture](https://github.com/libtmux/.github/blob/HEAD/CONTRIBUTING.md#posture)
defines `experimental`, `stable` and `private`.

Review the complete change against `<base>`, including untracked files. Report
all findings in one pass without editing files. Follow
[writing rules](.github/WRITING.md) and the organization
[AI policy](https://github.com/libtmux/.github/blob/HEAD/AI_POLICY.md).

## 1. Layer ownership

The first four rows restate
[Where a change belongs](crates/libtmux/docs/design.md#where-a-change-belongs)
in the design notes, which govern if the two disagree. This table adds what each
layer must not own, and the crates outside the library.

| Layer | Crates and paths | Owns | Must not own |
| --- | --- | --- | --- |
| Pure domain and wire | `crates/libtmux-core` | IDs, byte-preserving text and arguments (`TmuxText`), command encoding, receipt decoding, version rules, offline plans and filters, and the format catalog (`src/formats/catalog.rs`) | Subprocess spawning, socket I/O, Tokio tasks, or CLI/MCP presentation |
| Blocking driver | `crates/libtmux/src/blocking` | Blocking subprocesses, persistent control, deadlines, cancellation and child cleanup | YAML workspace schemas, MCP tool descriptions, library `.unwrap()`/`.expect()`/`panic!`, fixed `sleep` polling, a Tokio dependency behind the `blocking` feature, or a path into `libtmux::tokio` |
| Tokio driver | `crates/libtmux/src/tokio` | Async process I/O, control connections, live handles and execution of shared plans | The same as the blocking driver, except that it may depend on Tokio, and a path into `libtmux::blocking` instead |
| Application crate | `crates/libtmux` | Runtime selection, root re-exports, both driver modules and their features, and private socket files in `owned_socket.rs` for both temporary servers and test fixtures | Operation, identity or wire rules that `libtmux-core` owns, or driver lifecycle code outside the two driver modules |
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
  extend `crates/libtmux-core` or `crates/libtmux` (its `blocking` and `tokio`
  modules) when downstream tools hit a library gap, and check sibling blocking
  and Tokio entry points together.
- **Control-mode and subprocess lifecycle hazards**: check split-frame reads,
  octal escape decoding, `%begin`/`%end`/`%error` pairing, and process-group
  signaling/reaping on drop or cancellation. Reject fixed `sleep` loops where
  `Pane::wait_for_text`, `Pane::wait_for_quiet`, format queries, or `%end`
  notifications provide deterministic readiness.
- **Ambient tmux server access or socket leaks**: live tmux integration tests
  must isolate state with `TestServer` or `tmux -L <socket> -f /dev/null` under
  `/tmp/libtmux-rs-test/` and leave `fixture-root` empty on exit.
- **Capability-claim drift or Python copy-paste**: `README.md`, crate READMEs,
  `capabilities.json`, and `crates/libtmux/docs/format-coverage.txt` may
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

## 3. Verdict

These rules decide which findings block.

- **Base run**: A finding that code misbehaves shows its check run on `<base>`
  and on the change, with one line of output from each.
- **Existing and separate**: Behavior `<base>` already has does not block.
  Report it as a `NOTE`, unless the change adds a promise the behavior breaks;
  then the broken promise is the finding.
- **Unverified**: A gate nobody ran is unverified. Name the command that would
  run it. It holds the merge until someone runs it, and it does not make the
  verdict `BLOCK`.
- **Behavior defects**: A behavior defect blocks when a caller can reach it in
  a supported environment, or when it breaks a promise in the pull request
  description, a docstring, help text or the changelog. Otherwise it is a
  `NOTE`.
- **Checks and claims**: A weakened check, a rule written in a second place and
  a behavior claimed as tested with no test that bites block whether or not a
  caller reaches them.
