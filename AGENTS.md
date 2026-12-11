# AGENTS.md

Rules for this repository: `libtmux` for Rust, a port of the Python library of
the same name. Nothing here is Python except the support scripts under
`scripts/` and the embedded Python bridge and pseudo-terminal fixtures in `tmux-workspace`, which
use uv, ruff, ty and pytest as [`.github/SCRIPTS.md`](.github/SCRIPTS.md) says.
Any other convention you recognise from that project (mypy, for one) does not
apply unless a file here says so.

Follow the conventions already in the tree, and keep a change scoped to what
was asked for.

## What is here

One Cargo workspace with five publishable crates and three private packages:

| Crate | What it is |
| --- | --- |
| `crates/libtmux-core` | Pure operations, identities, plans, queries and reply decoding |
| `crates/libtmux` | The application crate: the native blocking client (`libtmux::blocking`, default) and the Tokio client (`libtmux::tokio`) as feature-gated modules |
| `crates/libtmux-macros` | `#[derive(Filterable)]`, for downstream structs |
| `crates/tmux-mcp` | A Model Context Protocol server over tmux |
| `crates/tmux-workspace` | A tmuxp-style YAML builder |
| `tools/mcp-swap` | A private agent-client configuration switcher (`publish = false`) |
| `tools/readme-tests` | Executes the Rust examples in the repository README |
| `tools/native-api` | Generates native blocking object methods from shared Rust source |

`tmux-mcp` carries its own `version` and `rust-version` rather than inheriting
the workspace's, because it moves at its own pace and its dependencies need a
newer compiler than the libraries promise. `fuzz/` is excluded from the
workspace: it needs nightly and a sanitizer.

`just` lists every recipe. Cargo is authoritative; the justfile only groups
Cargo commands.

## Which policy applies

- For changes to documentation or any user-facing text — `README.md`,
  `CHANGELOG.md` (the root file and the one in each crate), release notes,
  commit messages, CLI and help text, error messages, rustdoc, or source
  comments — follow
  [`.github/WRITING.md`](.github/WRITING.md).
- Support scripts: what may stay, their language, layout and checks:
  [`.github/SCRIPTS.md`](.github/SCRIPTS.md).
- For building, testing, the gates a change must pass, the language floor,
  dependencies, releases, or opening a pull request, follow
  [`.github/CONTRIBUTING.md`](.github/CONTRIBUTING.md).
- Design, planning, and pull request review decisions: [REVIEW.md](REVIEW.md).

Each is the single home for its subject. Where a rule appears to be stated
twice, the file named above governs.

## Change discipline

- Make the smallest coherent change that solves the verified problem, and keep
  unrelated cleanup out of it.
- Reuse an existing helper, type, or test before adding one.
- `tmux-mcp` and `tmux-workspace` exist to use `libtmux` from outside it. When
  either needs a workaround, that is a finding about `libtmux`, not about them.
- A passing gate is evidence only once it has been shown capable of failing.
  Pair a new test with a deliberate break that proves it bites.
- tmux sockets live under `/tmp/libtmux-rs-test/` for fixtures and
  `/tmp/libtmux-rs-dev/` for hand spikes, and never outside them. More than one
  libtmux runs on a developer's machine, and a socket collision reads as a bug
  in whatever ran next.

## Rust typing and error handling

Express contracts in idiomatic static Rust types while matching the observable
tmux semantics the ports document at [libtmux.org](https://libtmux.org). Accept
borrowed slices (`&str`, `&[u8]`) or narrow domain identifiers at input
boundaries, and cross raw tmux byte boundaries with `TmuxText` rather than
assuming valid UTF-8. Mark enums and field-carrying snapshots owned by tmux
`#[non_exhaustive]`, and keep handle fields private behind accessors.

Return `Result<T, Error>` from fallible operations so callers can branch on
`Error::kind` and `Error::is_object_gone`; do not collapse failed listings into
empty collections. Workspace lints forbid `unsafe_code` and deny `.unwrap()`,
`.expect()`, and `panic!` outside tests; do not discard fallible results with
`let _ =` on wire, byte, or subprocess paths. Fix `rustc`, `clippy`, and
`rustdoc` diagnostics at their cause rather than widening types or adding
`#[allow(...)]` suppressions.

## References

- [design.md](crates/libtmux/docs/design.md) — why the crate is shaped this
  way: shared domain, native clients, creation receipts and daemon identity
- [ADR 0002](crates/libtmux/docs/adr/0002-one-application-crate.md) — why one
  application crate holds both clients and `libtmux-core` stays separate
- [Tokio design.md](crates/libtmux/docs/tokio-design.md) — connections,
  creation-receipt recovery and parked clients in the Tokio module
- [findings.md](crates/libtmux/docs/findings.md) — every tmux defect and
  platform surprise worked around, and what each gate turned up
- [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/) — the
  documentation baseline `.github/WRITING.md` builds on
- [Python libtmux](https://libtmux.git-pull.com/) — the library this ports
- [tmux(1)](http://man.openbsd.org/OpenBSD-current/man1/tmux.1) — the manual
