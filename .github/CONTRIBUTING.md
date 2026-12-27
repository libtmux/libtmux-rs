# Contributing

This repository is a Cargo workspace of five publishable crates and three
private packages. The gates below are what a change has to pass. It was
extracted from the Python libtmux repository; its `mypy` convention does not
apply here, and its `uv`, `pytest` and `ruff` conventions apply only to the
support scripts under `scripts/`.

For how the prose reads — README, changelog, release notes, commit messages,
rustdoc, and source comments — see [`WRITING.md`](WRITING.md). For crate
ownership, boundaries, and review decisions, see [`REVIEW.md`](../REVIEW.md).

## Getting set up

You need tmux 3.3a or newer on `PATH`, [uv](https://docs.astral.sh/uv/) and a
Unix target. `uv` runs the support scripts under `scripts/` and the Cargo
runner. Native Windows is unsupported because tmux is unavailable there; WSL
works.
The CLI's captured-child support has a narrower binding boundary; see
[Bootstrap scripts](../crates/tmux-workspace/docs/cli.md#bootstrap-scripts).

`rust-toolchain.toml` pins the toolchain, so rustup installs it on the first
cargo command. The gate also needs the two MSRV floors and three Cargo tools:

```console
$ rustup toolchain install 1.85.0 1.88.0
```

```console
$ cargo install just cargo-hack cargo-deny
```

Nightly is needed only for `just api-check`, `just example-coverage-check`,
and `just fuzz`, none of which are part of the local gate.

`just` with no argument lists every recipe. Cargo is authoritative; the
justfile only groups Cargo commands.

## Building

```console
$ cargo build --workspace --all-features
```

Five crates ship. The last three packages in the table are for development.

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

`tools/mcp-swap` is for a maintainer who wants an agent CLI to run the
checkout's `tmux-mcp`. Preview what it would change, then switch:

```console
$ cargo run --locked --package mcp-swap -- use --dry-run
```

```console
$ cargo run --locked --package mcp-swap -- use --source debug
```

Its [README](../tools/mcp-swap/README.md) lists the other sources and
`revert`. `just swap-test` runs its tests, and `just check` includes it.

`tmux-mcp` carries its own `version` and `rust-version` rather than inheriting
the workspace's: it moves at its own pace, and `rmcp` and `darling` require a
newer compiler than the libraries promise. `fuzz/` is excluded from the
workspace because it needs nightly and a sanitizer.

`tmux-mcp` and `tmux-workspace` exist to use `libtmux` from outside it, and
being genuinely published is part of that job — a crate built only inside its
own workspace never proves its dependency requirements resolve.
`tmux-workspace` could not be published at all until `libtmux` shipped the
`plan` feature it asks for, which is not visible from inside the tree. When
either needs a workaround, that is a finding about `libtmux`.

## Running the tests

```console
$ just test
```

Tests run against real tmux. There are no mocks; a test that would need one is
usually asking for a design change. `libtmux::tokio::test::TestServer` and
`libtmux::blocking::test::TestServer`, behind the `test-support` feature, give
each test an isolated socket and deterministic cleanup. Tests are functions,
not methods on a struct.

Every test runs against whatever `tmux` resolves to, unless
`LIBTMUX_TEST_TMUX` names one:

```console
$ LIBTMUX_TEST_TMUX=/path/to/tmux-3.5a just test
```

To install local tmux matrix releases (`3.0a` through `3.8`, `preview`, or git
refs) on Linux or macOS, use
[libtmux/mise-tmux](https://github.com/libtmux/mise-tmux) (`v0.1.0`) with
`mise`, for example:

```console
$ mise use vfox:libtmux/mise-tmux@3.8
```

When running the suite with `mise` shims on `PATH`, `LIBTMUX_TEST_TMUX` can
point directly at the resolved binary (for example, `$(mise which tmux)`) to
skip shim startup overhead in tight test deadlines.

Fixture deadlines bound a tmux that starts with a core to spare. On a machine
running several times its cores in work -- a shared runner, or a laptop with
another suite on it -- five seconds stops bounding startup and starts deciding
results, and tests that wait on a fixture fail in a set that moves between
runs. `LIBTMUX_TEST_TIMEOUT_SCALE` widens every fixture deadline by a factor,
read once and never below `1`:

```console
$ LIBTMUX_TEST_TIMEOUT_SCALE=4 just test
```

Unset, deadlines are what they always were. It is not a fix for a test that
waits on the wrong thing: it moves the ceiling, so a hung fixture takes that
much longer to say so.

The compatibility matrix sets the selector for each pinned release. Gate
version-specific behaviour with `libtmux_core::since::*`. See
[the harness environment](#nothing-selects-a-server) for socket isolation
and how ordinary programs find the selected binary.

Doctests are a separate target and are part of the gate:

```console
$ just doctest
```

These pages are compiled along with them, so their Rust examples are tests:

- `crates/libtmux/README.md`, by `#![doc = include_str!(…)]` at the top of
  `crates/libtmux/src/lib.rs`: that README is the crate documentation.
- `crates/libtmux-core/README.md`, by the same include in
  `crates/libtmux-core/src/lib.rs`.
- `crates/libtmux/docs/blocking.md` and `crates/libtmux/docs/tokio.md`, by the
  same include at the top of `crates/libtmux/src/blocking/mod.rs` and
  `crates/libtmux/src/tokio/mod.rs`: each guide is its module's documentation.
- `crates/libtmux/docs/pane-output.md` is included in the facade documentation
  when both clients and `control-mode` are enabled. The mixed-client example
  on the package README compiles in the all-features pass with
  `--include-ignored`. The staged reader checks compile the raw Markdown
  with each program's documented feature selection.
- The three native fixture programs, one in the `libtmux` README and one in
  each driver guide, require `test-support`. The all-features doctest pass runs
  them with `--include-ignored`. Minimal builds skip those programs. A reader
  can copy each complete program.
- The root `README.md` runs as doctests in the private `readme-tests` package.
- `crates/tmux-workspace/docs/library.md`, by the same top-of-crate include
  in `crates/tmux-workspace/src/lib.rs`: that page is the library's
  documentation.
- `crates/tmux-workspace/README.md`, by `Readme` in the same file. It is the
  command's page on crates.io, so it is compiled without being rendered.
- `libtmux` compiles `crates/libtmux-macros/README.md` with its `derive`
  feature. Its package includes the README through a symlink. The integration
  test `crates/libtmux/tests/tokio_integration/macros_readme.rs` exercises the
  derive through the Tokio module's path.

`crates/tmux-mcp/README.md` has no Rust to compile. Its commands and its JSON
client configurations are checked instead by `crates/tmux-mcp/tests/docs.rs`,
which passes each one, here and on the `libtmux` and `tmux-workspace` READMEs
and the repository README, through the binary's own argument and setting
validation. `every_documented_command_parses` does the same for
`tmux-workspace` commands on those pages, and
`crates/tmux-workspace/tests/readme.rs` loads the workspace YAML on the
`tmux-workspace` and repository READMEs.

`just doctests-run` rejects a repository or package README containing Rust
without a `doc` include. It also checks ordinary Rust programs, hidden setup,
Cargo feature requirements and README commands for fixture dependencies.
`TestServer` belongs in the fixture API, ownership and teardown examples;
ordinary operations use public clients and scoped cleanup.

### Where a test goes

- **Beside the code**, in an inline `#[cfg(test)] mod tests`, when it reaches
  an unexported identifier.
- **In the crate's `tests/` directory** otherwise. Each file there is its own
  binary, named for the surface it covers — `control.rs`, `query.rs`,
  `mutations.rs`.
- **Named `real_tmux_compat_…`** when it pins behavior or wording against real
  tmux releases rather than against our own expectations. These are the tests
  the compatibility lane exists to run, and the prefix is how they are found.
  Version-specific behavior belongs in one of these, not in a comment.

A passing gate is evidence only once it has been shown capable of failing.
Pair a new test with a deliberate break that proves it bites.

For bug fixes and behavioural changes (against `origin/master`, or
`<pre_fix_head>` when fixing a defect introduced earlier in the same pull
request), temporarily restore modified non-test Rust sources and remove newly
added production sources while keeping `tests/` and `*_tests.rs` files intact:

```console
$ : "${BITE_TEST:?set BITE_TEST to the regression test}" && \
  wt=$(mktemp -d) && \
  git worktree add --quiet --detach "$wt" HEAD && \
  ( cd "$wt" && \
    base=${BITE_BASE:-origin/master} && \
    git diff --name-only --no-renames "$base" HEAD | \
    grep -E '^crates/.*\.rs$' | \
    grep -Ev '(^|/)tests/|(^|/)([^/]*_)?tests\.rs$' \
      > bite.files && \
    git restore --source="$base" --worktree \
      --pathspec-from-file=bite.files && \
    { { cargo test --locked --workspace --tests \
          --all-features "$BITE_TEST"; } 2>&1 | \
      tee bite.log; \
      grep -E '^test .* \.\.\. FAILED' bite.log | \
        grep -F -- "$BITE_TEST"; } ); \
  bite=$?; \
  git worktree remove --force "$wt"; \
  test "$bite" -eq 0
```

This runs in a disposable `git worktree` at `HEAD`, so the checkout and any
uncommitted edit stay untouched; commit the change first. Set `BITE_TEST` to
the test function's name. `BITE_BASE` defaults to `origin/master`; set it to
the pre-fix commit when the defect was introduced earlier in the same pull
request. The command succeeds only when the runner reports that test as failed,
and it prints the failure line. A missing runner, a build error or an import
error prints no such line, so it is not a bite. Check that the printed failure
is the assertion that describes the defect.

### The fixture root

**This workspace owns `/tmp/libtmux-rs-test/` and nothing outside it.** More
than one libtmux lives on a developer's machine, and the Python suites put
their sockets in `/tmp` too. Sharing the root makes "whose leftover is this"
unanswerable, and a stray reaper or a socket collision then reads as a bug in
whatever ran next: one such session ended with 3,023 of 4,096 pseudo-terminals
held and `fork` failing with `No space left on device` in an unrelated build.

- Fixtures go under `/tmp/libtmux-rs-test/`. `TestServer` puts them there; do
  not pass a socket path outside it.
- Throwaway sockets for hand spikes go under `/tmp/libtmux-rs-dev/`, so they
  are as obviously ours as the fixtures are and can be swept without thinking.
- `reap_abandoned_servers` only ever looks inside the fixture root, so it
  cannot reach another workspace's server however abandoned that server looks.
  Keep it that way.
- Socket paths are bounded by `sun_path` at about 108 bytes, which is why the
  root is short. A scratch directory deep under `$TMPDIR` fails to bind with
  "File name too long".
- **tmux does not unlink its socket when the server exits**, so whatever named
  the socket owns removing it. `TestServer` does; a test that reaches for
  `Server::builder().socket_path(...)` and starts a server there does not, and
  the file it leaves is invisible until the root fills up. `just fixture-root`
  fails when anything is left behind, and runs as part of `just check`.

### Nothing selects a server

Run one suite against an installed tmux by naming its executable:

```console
$ LIBTMUX_TEST_TMUX=/opt/tmux/bin/tmux cargo test -p libtmux --all-features
```

The test harness reads `LIBTMUX_TEST_TMUX` first. An empty or
whitespace-only value uses `tmux` from `PATH`. The harness puts the selected
executable on the program's `PATH` as well, so code copied from the public
guides runs against the same version. Applications use their normal executable
selection. The [proposed harness contract][harness-env] defines these names
across ports.

[harness-env]: https://github.com/libtmux/central/blob/aa06634f3781f858c63249a5227543e62e40679e/docs/decisions/0006-test-harness-environment.md

A tmux command that names no socket follows an inherited `TMUX` to the server
its caller is inside, and otherwise lands on the default socket under
`TMUX_TMPDIR`. A suite started from a tmux pane could drive, or `kill-server`,
the session it was started from.

`.cargo/config.toml` therefore names a runner,
`scripts/sandbox/sandbox_runner.py`, which Cargo puts in front of every test,
example and bench binary it starts. It is a typed Python script that `uv` runs,
so `cargo test`, `cargo run` and `cargo bench` need `uv` on `PATH`. `uv` puts
its own environment first in `PATH` and exports `VIRTUAL_ENV`, `UV` and
`UV_RUN_RECURSION_DEPTH`, which the runner removes again so the binary sees the
caller's environment. Before the binary runs, the runner:

- unsets `TMUX`, `TMUX_PANE`, `LIBTMUX_SOCKET`, `LIBTMUX_SOCKET_PATH` and the legacy
  `LIBTMUX_SOCKET_NAME` for the program and its tmux clients;
- makes a fresh owner-only directory under `/tmp/libtmux-rs-test/` (or under
  an explicit alternate `TMPDIR`), exits 78
  when it cannot, or when `TMPDIR` is relative, missing or so long that the
  default socket path would pass 100 bytes once links are resolved (`sun_path`
  holds 104 on macOS and 108 on Linux), and sets `TMUX_TMPDIR` and
  `LIBTMUX_TEST_SANDBOX` to it.

Before starting or stopping a default or named (`-L`) server, a harness
checks that the nonempty `LIBTMUX_TEST_SANDBOX` equals `TMUX_TMPDIR` and
that the directory is private (mode `0700`). An explicit `-S` fixture may
omit both markers when it owns a fresh `0700` directory and clears the five
ambient selectors. The owner removes the directory at teardown.

After the binary exits, the runner searches the whole directory for sockets,
without following links, since a test can start a server with `-S` on a path of
its own. A socket file nothing answers on is not a server, because tmux never
unlinks one. It stops each server that answers with `tmux -S <path>
kill-server`, then checks that a connection fails, retrying for about three
seconds. A server that still answers keeps the directory, and so does a
directory that could not be searched, or that holds a socket when no tmux can
be found to ask, or that could not be removed; otherwise it is removed. The
runner exits with the binary's own status, with 130 when it was interrupted and
the binary passed, or with 70 when the binary passed and left a server: a test
that starts a bare `tmux new-session -d` fails the run that started it and
leaves nothing for the next one. Its messages give socket paths relative to the
directory.

The runner also looks, and only looks, at the `default` socket a bare client
would use outside the sandbox: under `/tmp`, where tmux goes when `TMUX_TMPDIR`
names no directory, and under the `TMUX_TMPDIR` the runner received. Under
Cargo that is the checkout's `[env]` fallback, which is skipped, so the
caller's own `TMUX_TMPDIR` is seen only when the runner is run by hand and by
`just doctest-sandbox`. It never connects to those sockets or removes one. A
socket there made after the run began fails the run with 70, whoever made it,
since nothing says the server is the run's to stop. A run that reuses a server
already on that socket, one that makes a socket and removes it, and an `-L`
name are not seen. `LIBTMUX_SANDBOX_FALLBACK_ROOT` names another directory in
place of `/tmp`, for the runner's own tests, and the runner says so on stderr.
`just doctest-sandbox` does the same around its runs, some of which have no
runner. The window is the whole run, so a tmux server the developer starts in
another terminal while a long `cargo run` or the doctest check is going fails
it.

Cargo empties the five selectors before invoking tools and supplies a checkout
fallback directory. The per-binary runner removes the selectors and replaces
the fallback with a private directory. Older Cargo versions (1.85 and 1.88)
start doctests directly through rustdoc. `scripts/sandbox/sandbox_rustdoc.py`
runs those rustdoc invocations inside the same sandbox. On the pinned
toolchain Cargo supplies the runner to rustdoc itself. Rustdoc can merge live
examples into one program. They run in sequence and share its default socket.
A live example that needs a session must create one.
The first Tokio quickstart exercises the default socket. Give each other
live session example its own socket name, including the process ID so two
runs can overlap. Killing the last session can leave its daemon exiting
when the next example starts. Release server-side waits and jobs before
returning, including when an example cancels the client.

- `cargo test` and `cargo run` get the runner and `[env]` when their working
  directory is inside the checkout: Cargo reads `.cargo/config.toml` from the
  working directory, not from `--manifest-path`. The libtmux canary,
  `tmux-workspace`'s `kept_environment` helper and `tmux-mcp`'s `base_command`
  refuse to run from outside it; the other test binaries do not. To reach a
  real server on purpose, run the built binary.
- The runner holds `INT`, `TERM` and `HUP` until the binary exits, so the sweep
  still runs. A signal sent to the runner alone waits for the binary; signal the
  process group, as a terminal's Ctrl-C does.
- The runner has one way back to a server, and it names the server. When
  `LIBTMUX_SANDBOX_TMUX` is set and not empty, the binary gets its value as
  `TMUX`, and the runner says `LIBTMUX_SANDBOX_TMUX is set: true` on stderr. The
  `TMUX` the runner received is never kept, so a shell that exports a server it
  is inside cannot pass it on by accident. `TMUX_PANE` stays unset.
  `scripts/run-examples/run_examples.py` uses it for `inspect` and `find`, which read
  `$TMUX` as a process inside a pane does, and for no other example. It also
  runs `inspect` with every variable aimed at its fixture server and none
  handed over by name, and requires that the example finds no server on the
  sandbox's default socket. The name is for `cargo run` and examples: the test
  binaries that refuse outside the sandbox refuse a named `TMUX` as well.
- A test binary started by hand has not been through Cargo, so none of this
  applies to it. The canary refuses to run there.

`crates/libtmux/tests/sandbox_canary.rs` asserts that the runner applied: the
five variables are unset, and `TMUX_TMPDIR` is a directory of this user's that
is not the committed fallback. It resolves the default socket under the sandbox
and fails if a server is listening on it; a leftover socket file is not one,
since tmux never unlinks its socket. It starts a bare tmux client, with no `-L`
or `-S`, and requires the server to listen on that default socket; a second run
points the client elsewhere and requires the same assertion to fail. It then
runs itself again in the environment of a tmux pane, where it must fail. A
failure names variables and never their values.
`crates/libtmux/tests/sandbox_runner.rs` runs the runner around small commands
and has a test for each of its behaviours, among them the leaked server above.

`just doctest-sandbox` runs a real default-socket client, then deliberately
breaks each selector, the sandbox markers, directory permissions and the
client's socket destination. Each broken run must fail for the injected reason.
The checks name variables and omit their values. These checkout-specific
canaries are excluded from the published packages.

## Flaky, or broken?

Tests drive a real tmux server, so they are load-sensitive in a way a mocked
suite is not. A single failure in a full-suite run warrants re-running that
test in isolation before blaming the change:

```console
$ cargo test --locked -p <crate> --test <file> --all-features <test_name>
```

Three signs it is the machine rather than the code: the failure moves between
runs, the failure reads as a timeout, an empty listing, or `no server running`
rather than a wrong value, and the file that failed is not one the change
touched.

That is not permission to shrug. Several have turned out to be real defects in
the test, and two shapes account for most of them:

- **Typing into a pane that cannot read yet.** tmux hands back a pane the
  moment it forks, long before the shell in it starts, and keys sent before
  then are swallowed. `typing_fixture` waits for the prompt; a test that types
  without it passes on an idle machine and not on a loaded one.
- **A fixed sleep standing in for a wait.** A duration chosen to cover a
  latency that has no upper bound is a guess, and load is what collects on it.
  Wait for the observable instead — `Pane::wait_for_text` and
  `Pane::wait_for_quiet` are in the library and need no feature;
  `tmux-mcp` exposes `wait_for_text` for a concrete text condition. A wait must
  assert the outcome it got, since one that runs to its deadline still returns
  successfully.

A test that only passes on an idle machine is a broken test, and the fix
belongs in the test rather than in a rerun.

### Asking tmux what it does

Establish a behaviour with the command the code sends, not with a convenient
one. `display-message` carries `CMD_CLIENT_CANFAIL`, so it resolves a target
it cannot find by falling back rather than refusing: `display-message -t
<session>:<vacated index>` answers about some other window, while
`select-window` with the same target exits 1. A probe built on it reports a
behaviour the real command does not have.

The same flag makes the reverse true. An absent target expands every format
empty and exits zero, so a probe that counts an empty answer as absence cannot
tell it from a command that failed.

Two investigations here have been decided by that difference, in both
directions, so the rule is worth the extra minute: send what the code sends.

## Checks that must pass

```console
$ just check
```

That runs, in order: `fmt-check`, `scripts`, `native-api-check`, `clippy`,
`test`, `swap-test`,
`doctest`, `doctest-sandbox`,
`api-examples`, `examples`, `example-tables`, `fixture-root`,
`docs`, `doc-blocks`, `doc-contents`, `changelogs`, `doctests-run`,
`format-coverage-check`, `features`, `deny`, `msrv`, `package`.
Clippy runs with `-D warnings`, `docs` with `RUSTDOCFLAGS='-D warnings'`, and
every cargo invocation passes `--locked`, so dependency changes need a
consistent `Cargo.lock` before the gate can run. Committing it is not required
to run the local gate.

`scripts` formats, lints, type-checks and tests the support scripts under
`scripts/` and the Python bridge and pseudo-terminal fixtures in `tmux-workspace`,
all typed Python run with `uv`; the policy for what may stay
there is [`SCRIPTS.md`](SCRIPTS.md). Its tests include the supervisor cases of
the slow compatibility lane, which exercise Linux pidfd containment and skip on
other Unix targets, and the checks that hold the CI workflows to the plan. The
recipe runs these commands on Python 3.12, including the locked tmuxp 1.74.0
bridge dependency. Only the exact ty pin is exempt from the scripts project’s
three-day package cooldown. The CI `just check` job runs the recipe.

```console
$ uv run \
    --project scripts \
    --python 3.12 \
    --locked \
    ruff format \
    --check \
    --config scripts/pyproject.toml \
    scripts \
    crates/tmux-workspace/src/cli \
    crates/tmux-workspace/tests/fixtures
```

```console
$ uv run \
    --project scripts \
    --python 3.12 \
    --locked \
    ruff check \
    --config scripts/pyproject.toml \
    scripts \
    crates/tmux-workspace/src/cli \
    crates/tmux-workspace/tests/fixtures
```

```console
$ uv run \
    --project scripts \
    --python 3.12 \
    --locked \
    ty check \
    --error-on-warning \
    --project scripts \
    scripts \
    crates/tmux-workspace/src/cli \
    crates/tmux-workspace/tests/fixtures
```

```console
$ uv run --project scripts --python 3.12 --locked pytest scripts
```

These gates are **not** in `just check` and run only in CI:

| Gate | Why it is separate |
| --- | --- |
| `just api-check` | Needs nightly rustdoc JSON; the gate stays on stable |
| `just example-coverage-check` | Same, and rides the same nightly build |
| `just compat` | Builds every pinned tmux release from source; 90 minutes |
| `just fuzz <target>` | Needs nightly and a sanitizer; runs weekly |
| `just bench`, `just bench-waits`, `just bench-compare` | Timing on a shared runner; runs weekly against the previous week, failing past 2x |

CI does not run macOS tests. macOS is supported on a best-effort basis; the
release workflow builds the macOS binaries. On a pull request, `fuzz parsers`
and `benchmarks` report as skipping. That is the design, not a failure.

`just examples` runs every shipped example against a server it owns and
fails when one exits nonzero or leaves a socket in `/tmp/libtmux-rs-dev/`.
`cargo test --all-targets` compiles an example and never runs it, so before
this an example that failed on every run passed every gate. It points `$TMUX`
at its own socket, which is how `inspect` and `find` find a server without
reaching the one the reader is using.

`just api-examples` checks complete API programs and their setup files against
the native public API inventory. It rejects missing programs, duplicate or
unknown targets, hidden source helpers and incomplete file boundaries.
`just examples` executes these programs along with the other shipped examples;
the manifest check alone does not establish native execution.

The gates worth explaining:

**Run the feature that an example teaches.** A feature guard inside a doctest
can remove its body in a minimal build. The pinned Cargo toolchain passes the
selected crate features to rustdoc. Exercise the enabled configuration and
break a reached assertion once to confirm the example runs. Use `no_run`
when the gate only compiles the example.

**The public surface is recorded.** Each of `libtmux-core` and `libtmux` owns a
`docs/public-api.txt` inventory of public items, signatures, non-blanket trait
implementations and external re-exports. The `libtmux` inventory covers the
root, `libtmux::blocking` and `libtmux::tokio`.
`just api` regenerates both; `just api-check` fails when the tree disagrees.
Adding or changing public API means committing the regenerated files, and
those diffs are the review artefact. A semver gate applies from `0.1.0`
on. Before it, every version was a prerelease, and `cargo-semver-checks` treats
a prerelease-to-prerelease step as a major change and skips every lint,
reporting `0 checks: 0 pass, 254 skip` and then `no semver update required`,
which reads like a clean bill of health and is not one. `0.1.0` is the first
non-prerelease version, so the tool has a release to compare against. No
recipe runs it yet. For releases before `1.0.0`, mark each API break it reports
with `**Breaking.**` in the changelog.

**Runtime parity is a separate requirement.** `just api-parity` records the
grouped comparison of the `libtmux::blocking` and `libtmux::tokio` paths, both
in the `libtmux` inventory, in
[`api-parity.md`](../crates/libtmux/docs/api-parity.md) and its JSON companion.
Review both the raw path differences and the individually verified mappings
in `scripts/api-parity/mappings.json`; shared Cargo types and runtime adapters
do not count as missing operations. `just api-parity-inventory-check` checks
freshness only. `just api-parity-check`, run in CI, requires full declared
parity and fails while callable, type, feature or proof gaps remain. Neither
command proves runtime behaviour equivalence. The maintainer workflow and
mapping rules are in [`api-parity/README.md`](../scripts/api-parity/README.md).

**Check the example on a type's page.** `just example-coverage-check` reads
all five packages' rustdoc JSON files and resolves reexports to their defining
types. A Rust block may be runnable, compile-only or an expected compiler
failure. Ignored and non-Rust fences leave the page uncovered. `just
example-coverage` also lists gaps in nested public modules. Neither command
executes a program. `just doctest` and `just examples` exercise the examples.
The public API job attaches the per-type source map as `rust-type-examples`.
The CLI, MCP and staged reader checks cover the interfaces described above.

**The fixture root has to be empty afterwards.** `just fixture-root` lists
anything left in `/tmp/libtmux-rs-test/` and fails. It runs after `doctest`
because a doctest is the easy place to leak one: reaching for a hand-named
socket path looks reasonable until you notice tmux never removes it. A fixture
whose owning process is still running is skipped, so a suite in flight
elsewhere does not fail somebody else's gate.

**Doc comments are checked for splits.** `just doc-blocks` fails when a doc
comment opens mid-sentence or sits below a non-doc attribute — the shape a
split leaves when it lands on a sentence boundary. See
[`WRITING.md`](WRITING.md) for the rule this enforces.

**A Contents list matches its document.** `design.md`, `tokio-design.md` and
`findings.md` in `crates/libtmux/docs/` open with one, and `just doc-contents`
fails when it and the `##` sections disagree
in title, order or anchor. A section that indexes its `###`
subsections under its entry, as `design.md`'s longer ones do, is held to them
the same way.

**The format catalog is measured against tmux's own source.**
`crates/libtmux/docs/format-coverage.txt` records every format name tmux
publishes and what this crate does about it: `catalogued`, `missing: <scope>`,
or `excluded: <reason>`. The catalog itself is the table in
`crates/libtmux-core/src/formats/catalog.rs`.

`just format-coverage-check` compares the ledger against that catalog, not
against tmux, which is why it needs no tmux source and can sit in the gate. It
fails on three disagreements: a name in the catalog and absent from the ledger,
a name recorded `catalogued` but absent from the catalog, and a name recorded
`missing` that has since been added. Adding a format is therefore two steps —
the catalog entry, then the ledger — and the gate fails in between.

The pinned tmux 3.7b compatibility lane also compares every recorded status
with that tag's source before it builds tmux. Added, removed, or reclassified
upstream formats therefore fail the source-backed gate.

Rerecording does need a tmux checkout, because it reads `format.c` for both
`format_table[]` and the names attached by `format_add` and `cmdq_add_format`:

```console
$ just format-coverage ../tmux
```

The scope on a `missing` row is inferred from which member of the format tree
the callback reads, so it is a guess. Reviewed exceptions live in the script,
not in its generated output, and survive rerecording. A `missing` row is a
field a listing could carry and does not; adding one is ordinary work, leaving
it unrecorded is not.

**Parsers that read from outside are fuzzed.** `just fuzz-list` names a target
for each; `design.md` says what each checks. Add one when adding a parser that
reads bytes this workspace did not write, seed it from real output, and give it
an oracle where one exists — an unseeded target proves only that arbitrary
input is not valid input, and one without an oracle proves only that it does
not panic.

**Packaging is a gate.** `just package` builds the published crates and
verifies what the tarballs contain. A packaged crate ships its README, so a
README telling a reader to depend on a version that is no longer current is
shipped install instructions, and this is what catches it.

The gate verifies the workspace tarballs as one prospective release set. Cargo
resolves workspace dependencies from the packaged crates in a temporary
registry, not from their path entries. It does not assert that those versions
are already on crates.io; the release workflow packages one tagged crate at a
time, after its dependencies have been published.

## The language floor

MSRV is **1.85** for the libraries, Edition 2024's first compiler, and
**1.88** for `tmux-mcp`, which cannot meet the lower floor because `rmcp` and
`darling` do not. Two floors because they are two promises. A raise is a minor
bump, and is a compatibility entry in the changelog naming both versions.

The floor is stated in several places, and they have to agree:

- `[workspace.package] rust-version` in `Cargo.toml`
- `crates/tmux-mcp/Cargo.toml`, which sets its own
- the `msrv` recipe in the justfile, which runs each floor by exact name
- the toolchain installs in `.github/workflows/ci.yml`
- the MSRV badge and the Requirements section in `README.md`

`just msrv` runs the library tests on 1.85.0, then `cargo hack check
--each-feature` on 1.85.0 so no single feature raises the floor on its own,
then the `tmux-mcp` tests on 1.88.0. `rust-toolchain.toml` pins a much newer
toolchain for day-to-day work; it is not the floor and does not prove one.

The derive's compile-fail cases pin rustc's diagnostics, which change between
releases, so they run on the pinned toolchain only; the MSRV run checks the
passing cases. After a toolchain bump, `just macros-ui-bless` rewrites their
`.stderr` files; review the diff before committing it.

## Dependencies

- A declared version is the **minimum supported**, not the newest published,
  and never one whose own `rust-version` exceeds our floor.
- Shared versions live in `[workspace.dependencies]`. `libtmux-macros` is
  pinned exactly, because the derive expands to paths into a hidden surface
  that only the matching version provides.
- `cargo deny check` gates licences, advisories, and sources: seven licences
  are allowed, yanked crates are denied, wildcard requirements are denied
  outside the workspace's own path dependencies, and unknown registries and
  git sources are denied.
- `libtmux` must not require proc macros. Its own `Filterable` impls are
  hand-written; the derive is for downstream structs only.
- The `blocking` feature keeps Tokio out of its normal dependency graph. Name
  Tokio's features on the optional `tokio` dependency itself; a
  `tokio?/feature` forward records Tokio in a blocking caller's lockfile.

This command must list no `tokio`:

```console
$ cargo tree \
    --locked \
    -e normal \
    -p libtmux \
    --no-default-features \
    --features blocking
```

## API conventions

The reasoning behind these is in
[`crates/libtmux/docs/design.md`](../crates/libtmux/docs/design.md); what
follows is the rule.

- **Handles and snapshots keep private fields behind accessors.** The two
  shapes `Server::hierarchy` returns are `#[non_exhaustive]` instead, because
  callers read their fields directly. Enums that model something tmux owns are
  `#[non_exhaustive]`; enums whose variants are complete by construction are
  not.
- **tmux emits bytes, not text.** Names, titles, and pane output can be
  invalid UTF-8, so they cross the API as `TmuxText`. Reading a tmux stream
  with anything that requires UTF-8 fails the whole operation the first time a
  pane prints a high byte.
- **A listing propagates; nothing collapses a failure into empty rows for
  it.** `sessions()` returns `Result`, and a caller who wants an empty list on
  failure writes `sessions().await.unwrap_or_default()` at the call site. An
  `_or_empty` twin of each listing existed once; nothing called one, and a
  method whose whole purpose is to discard a reason is a way to discard one by
  accident, so they are gone.
- **A failure says what to do about it.** `Error::kind` reduces the variants
  to a decision, and `is_object_gone` is the branch most callers write. tmux
  reports a missing target and a bad argument with the same exit status, so
  the classification reads stderr, and `real_tmux_compat_error_…` pins that
  wording against every supported release.
- `unsafe_code` is `forbid` at the workspace level. `unwrap`, `expect`, and
  `panic` are denied outside tests.

## Pull requests

Keep a change scoped to what was asked for; unrelated cleanup goes in its own
commit or its own pull request. Make the smallest coherent change that solves
the verified problem, and reuse an existing helper, type, or test before
adding one.

Run `just check` before pushing. A pull request that changes public API
carries the regenerated `public-api.txt`; one that changes behavior carries a
changelog entry under `## Unreleased` in the crate it changes, or in the root
file when it spans crates ([`WRITING.md`](WRITING.md#changelog) says which);
one that adds a gate carries the proof
that the gate can fail.

Commit format is in [`WRITING.md`](WRITING.md).

## Review

Check changes against [`REVIEW.md`](../REVIEW.md) before opening or reviewing a
pull request. The diff of `public-api.txt` is the review artefact for an API
change, and the changelog entry is the review artefact for a behavioral one. A
reviewer reads both before the implementation.

Two questions a reviewer is expected to ask: has this test been shown to fail,
and does the comment that came with it survive the gates in
[`WRITING.md`](WRITING.md).

## Releases

A release tag matching `*@v*` starts `.github/workflows/release.yml`. Push either
`workspace@v<version>` to release the full workspace in one verified run, or an
individual `<crate>@v<version>` tag when releasing a single crate. The
repository stores no crates.io API token. For automated uploads, the workflow
uses `rust-lang/crates-io-auth-action` to exchange its GitHub OIDC identity for
a short-lived crates.io token inside the `release` environment.

**One run verifies and publishes in dependency order.** Publishing a crate before
a workspace dependency it requires fails because Cargo resolves path
dependencies from crates.io at publish time. For `workspace@v<version>`,
`release.yml` validates the tag and dependency versions first, runs
`verify.yml` once on the exact commit, stages and checksum-checks every `.crate`
archive, publishes unpublished crates leaves-first (`libtmux-macros`,
`libtmux-core`, `libtmux`, `tmux-workspace`, `tmux-mcp`) while waiting for
crates.io index visibility between dependents, creates missing per-crate tags,
and attaches archives to each crate's GitHub release. Single-crate tags fail
fast in `plan` if a required workspace dependency version is absent from
crates.io. Reruns are idempotent: already-published versions with matching
SHA-256 checksums skip `cargo publish` without failing.

Stable releases use `MAJOR.MINOR.PATCH`. Use a SemVer suffix such as
`-alpha.1` when the maintainer requests a prerelease.

1. Bump `[workspace.package] version` and the exact `libtmux-core`, `libtmux`
   and `libtmux-macros` requirements in `[workspace.dependencies]` together —
   they use the same number. A published crate whose dependency points at the
   previous version will not resolve. `tmux-mcp` carries its own version and
   may move with the workspace or separately.
2. Update install commands and dependency examples in READMEs and shipped
   guides. Specify prerelease versions explicitly. `just package` checks the
   versions in packaged documentation.
3. `cargo update --workspace`, which moves the workspace members in `Cargo.lock`
   and nothing else. `just check` passes `--locked` and fails without it.
4. Move the `Unreleased` entries of the root changelog and of each crate's
   changelog under a dated heading, and open a fresh `## Unreleased` above it;
   a crate with nothing under the new heading says
   ``No entries for `<crate>`.``
   `just changelogs` fails when a crate has no changelog or no such heading,
   and `just package` when a crate does not ship it.
5. `just check`.
6. Tag the verified release commit with `workspace@vX.Y.Z` (or push an
   individual `<crate>@vX.Y.Z` tag once its workspace dependencies are published).
   `release.yml` ensures every released crate's `<crate>@v<version>` tag points
   to that commit and creates or updates its GitHub release.

The workflow checks that the version in the tag is the version in the
manifest, then runs the whole gate on that exact commit, packages the crate,
attests it, publishes, and attaches the `.crate` to a GitHub release. It runs
the gate rather than trusting the tag because a crates.io version is
immutable: it is the one build that cannot be taken back.

For `tmux-workspace` and `tmux-mcp` it then builds the command for Linux
(musl, x86_64 and aarch64) and macOS (arm64 and x86_64), attests the archives
and attaches them to the same release, through `binaries.yml`. `cargo
binstall` finds them by the `pkg-url` in each crate's
`[package.metadata.binstall]`, so the archive names and that template change
together. A pull request touching either manifest, the lockfile or the
workflow builds all eight without uploading.

A workspace release then dispatches `docs.yml`, because a tag the workflow
pushes starts no workflow. The site holds one copy of these docs, built from
`master`, and the rebuild puts the new release in its install commands.

**Provenance is attached to the release, not to the registry.** crates.io does
not host or display build attestations yet, and `cargo` does not verify them,
so `actions/attest` signs the packaged `.crate` files and the attestation
lives with the GitHub release. It is Sigstore-signed and logged in Rekor, and
it covers the same bytes crates.io serves, because `cargo package` is
byte-deterministic for a given tree — measured rather than assumed.

**One step is not in this repository.** Each published crate has to name this
workflow as a trusted publisher, once, in the crates.io UI under the crate's
Settings:

| Field | Value |
| --- | --- |
| Repository owner | `libtmux` |
| Repository name | `libtmux-rs` |
| Workflow filename | `release.yml` |
| Environment | `release` |

When a crate is published for the first time before trusted publishing can be
configured, a crate owner uploads it once from a clean checkout of the verified
release commit (`cargo publish --locked -p <crate>` in dependency order). Once
each exact version appears in the Cargo index, register the trusted publisher
above and push the release tag at that same commit. The workflow compares the
registry checksum with its archive before attesting and attaching it to the
GitHub release.

## Compatibility

CI builds tmux from pinned source commits. The full workspace runs on
**3.3a, 3.4, 3.5a, 3.6b, 3.7b, and 3.8** and on a pinned development commit.
The 3.7b build also checks the format catalogue.

Other lanes build **3.0a, 3.1c, 3.2a, and 3.3**, and check that each is
refused before any command reaches it. 3.0a and 3.1c run as the daemon
behind the 3.3a client as well as with their own client, because an old
daemon answers a current client differently from its own.

Two focused checks run on the release where each behavior first matters.
**3.6a** accepts the clipboard query. **3.7** has a known `break-pane` defect.

`.github/ci-matrix.txt` lists the lanes, each with the commit its tag must
name. Pushes and ordinary pull requests build 3.3a and 3.8. In a stack,
the lowest open pull request and the tip run the same checks. The
[planner](../scripts/ci-plan/README.md) keeps both versions on middle
requests that change tmux behavior. The weekly schedule and a dispatch
with `scope=full` build every lane. The `required` job passes only when
every planned job did.

Where a release is wrong rather than merely old, the crate says so rather than
working around it silently: `run_shell` refuses on 3.3 through 3.4, which drop
the command's output instead of returning it.

Run the lanes locally with `just compat`, which builds each release from
source. It is slow, and it is the only thing that catches a version-specific
break before CI does. `LIBTMUX_COMPAT_LANES` picks lanes, and builds the
releases a lane needs first without testing them:

```console
$ LIBTMUX_COMPAT_LANES="3.3a 3.8" just compat
```

Before tagging a release, run every lane on the release commit and wait for
it to pass, since a green push no longer covers the middle of the table:

```console
$ gh workflow run ci.yml \
    --ref master \
    -f scope=full
```

### Running CI against any tmux

Dispatch the `CI` workflow on any branch to build tmux versions, tags,
branches or commits of github.com/tmux/tmux, and to run them with other Rust
toolchains:

```console
$ gh workflow run ci.yml \
    --ref my-branch \
    -f scope=custom \
    -f tmux-ref=a1b2c3d4e5f60718293a4b5c6d7e8f9012345678 \
    -f rust-toolchain=1.85.0 \
    -f tmate=on-failure
```

`tmux-ref` takes a comma-separated list, and `LIBTMUX_COMPAT_LANES` takes the
same names. A ref outside the manifest builds as a development build and runs
the whole workspace. The compile-fail cases quote the pinned toolchain's own
wording, so a toolchain other than `rust-toolchain.toml`'s fails them. `tmate`
opens a session on the one lane that runs, so it needs a single `tmux-ref` and
at most one `rust-toolchain`, and it connects only the account that started the
run. A dispatch runs the fuzz and benchmark jobs as well, as before.

Before `1.0.0`, a release may change or remove exported identifiers without
a deprecation period. The changelog marks each break. Keep the warning in
the root and crate READMEs in sync with [`WRITING.md`](WRITING.md).
