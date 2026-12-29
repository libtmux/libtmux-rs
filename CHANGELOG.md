# Changelog

Notable changes to the workspace that span more than one crate: documentation,
CI, tests, release tooling, private tools, and the notes that cover a whole
release, including which version each crate is at. The format follows [Keep a
Changelog](https://keepachangelog.com/en/1.1.0/), and the crates follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). A change to one
crate is in that crate's changelog:

- [`libtmux`](crates/libtmux/CHANGELOG.md)
- [`libtmux-core`](crates/libtmux-core/CHANGELOG.md)
- [`libtmux-macros`](crates/libtmux-macros/CHANGELOG.md)
- [`tmux-workspace`](crates/tmux-workspace/CHANGELOG.md)
- [`tmux-mcp`](crates/tmux-mcp/CHANGELOG.md)

Crates are versioned together except `tmux-mcp`, which moves at its own pace
because its dependencies need a newer compiler than the libraries do.

`libtmux-blocking` and `libtmux-tokio` are retired and their changelogs left
with their directories. Read their history at the final 0.2.0 tags:
[`libtmux-blocking`][blocking-tag] and [`libtmux-tokio`][tokio-tag].

Before `1.0.0`, breaking changes land only on minor releases (`0.x.0`);
patch releases (`0.x.N`) stay backwards-compatible within the same minor
series. The changelog marks each break.

## Unreleased

### Changed

- Moved `docs.yml`, the docs recorder pin in CI and `installed_clients.py`
  to `a96881d4b82d9fd24ebb8c6131504ef87784903a`, which refreshes the Rust
  Core pages and the hand-written Rust, MCP and workspace pages at 0.4.8,
  installs the released `tmux-workspace` there, corrects the hook scopes,
  removes the line under the API badges, reads the release from crates.io
  when the latest pages build, fixes the external-link icons on iPhone and
  iPad, keeps Copy off the code on touch screens, and drops a row under
  the Core player's code that held only Copy. (#472, #477, #478, #479,
  #480, #481)

### Fixed

- A workspace release now publishes the `libtmux` documentation for its
  version on libtmux.org. The Release workflow pushes the `libtmux@v*` tag
  with the workflow token, which starts no workflow, so no tag after
  `libtmux@v0.2.0` started `docs.yml`, and libtmux.org stayed on 0.1.2.
  (#473)

### Removed

- Releases of `tmux-workspace` and `tmux-mcp` no longer carry prebuilt macOS
  binaries, and CI no longer builds them. On macOS, `cargo install` and
  `cargo binstall` build both commands from source. (#491)

## 0.4.8 - 2026-12-19

Patch release across all five crates adding `Server::new_session_handle`,
`Session::creation_receipt`, `Pane::stop_pipe`, `Server::{scoped, try_scoped,
with_env, try_with_env}`, `TmuxText` and `driver::Error` ergonomics,
generation-guarded kills with `tmux-mcp` error parity, zero proc-macro normal
dependencies on `libtmux-core` and default `blocking`, bounded
`Session::refresh`, `#[must_use]` on `CommandResult`, and `just ratchet`.

### Added

- `just ratchet`, `ratchets.toml`, and `scripts/ratchet/` hold ten quality
  bars against regression across error counts, doctests, source length, and
  byte comparisons (including `assert_eq!` calls). (#462, #468)
- Standalone installed-client checks compile all ten ordinary Tokio
  walkthroughs under their documented `macros,rt,time` features without
  `rt-multi-thread`. (#460)

### Changed

- Synced the docs recorder pin in CI and `installed_clients.py` to
  `b3a1cb04d554e41d3555de93aedb7d08544bf7ae` to match `docs.yml`. (#459, #460)
- Replaced UTF-8 `as_bytes()` comparisons in `README.md`, crate READMEs,
  guides, and `examples/native_workflow.rs` with `&str` comparisons. (#468)
- Exempted release notes from 80-column wrapping in `.github/WRITING.md`. (#458)

## 0.4.7 - 2026-12-16

Patch release across all five crates updating `docs/migration.md`,
`docs/tokio-migration.md`, `crates/tmux-workspace/README.md`, `matrix` and
`stream_output` examples, and `blocking::Server` `# What is on here` links.

### Changed

- `crates/libtmux/docs/{migration,pane-output,tokio,tokio-migration}.md`,
  `crates/libtmux/examples/{matrix,stream_output*}.rs`,
  `crates/libtmux/src/blocking/mod.rs`, `crates/libtmux/src/tokio/mod.rs`, and
  `crates/tmux-workspace/{README.md,examples/build.rs}` add `0.4.0` migration
  notes and links, sync `matrix` mode counts and SemVer wording, convert
  `stream_output` examples onto `Server::try_with_temporary`, use
  `TmuxText::display_lossy()`, and expand `blocking::Server` method links.
  (#456)

## 0.4.6 - 2026-12-16

Patch release across all five crates expanding `blocking::Server` `# What is
on here`, adding `From 0.3.x to 0.4.0` to `tokio-migration.md`, and updating
`api_input`, `api_capture`, and `matrix` examples to use `wait_until` and `?`.

### Changed

- `crates/libtmux/docs/tokio-migration.md`, `blocking::Server` rustdoc,
  and `examples/{api_input,api_capture,matrix}.rs` add `0.4.0` migration
  notes, expand server method groups, and replace polling/expect helpers
  with `wait_until` and `?`. (#454)

## 0.4.5 - 2026-12-16

Patch release across all five crates finishing scoped example migration,
aligning `blocking::Server`, `tokio::Server`, and `Session` rustdoc summaries,
and tightening README navigation, migration wording, and pause timing slack.

### Changed

- `crates/libtmux-core/README.md` adds a `**Contents**` navigation bar, and
  `crates/tmux-mcp/docs/migration.md` replaces `"earlier alpha"` wording
  with `"earlier release"`. (#452)

## 0.4.4 - 2026-12-16

Patch release across all five crates simplifying the scoped examples (`scratch`,
`recover`, `shared_window`, `scoped_control`), expanding `blocking::Server`
method groups, and aligning `TmuxText::display_lossy`, contents navigation, and
release wording across READMEs and guides.

### Changed

- `README.md`, `crates/libtmux/README.md`, `crates/libtmux/docs/tokio.md`, and
  `crates/tmux-mcp/README.md` align `TmuxText::display_lossy` snippets, add
  navigation links, and replace stale `"earlier alpha"` wording. (#450)

## 0.4.3 - 2026-12-15

Patch release across all five crates bringing `libtmux::blocking` into
Linux `/proc/self/fd` ELF pinning parity with `libtmux::tokio` and resolving
the remaining `[Server::*]` Markdown reference definitions across
`docs/blocking.md` and `docs/tokio.md`.

### Changed

- `crates/libtmux/docs/blocking.md`, `crates/libtmux/docs/tokio.md`, and
  `crates/libtmux/docs/contracts.md` add missing `[Server::*]` reference
  links and document Linux `/proc/self/fd` pinning parity across both
  clients. (#448)

## 0.4.2 - 2026-12-15

Patch release across all five crates adding `Session::unique_panes` across
both `libtmux::blocking` and `libtmux::tokio`, replacing the remaining
single-session `HashSet` workaround in `tmux-mcp` `search_panes`, adding a
`**Contents**` navigation bar to `docs/blocking.md`, and updating remaining
doc and example snippets to `display_lossy()` and `bytes` naming.

### Changed

- `crates/libtmux/docs/blocking.md`, `crates/libtmux/docs/tokio.md`,
  `crates/libtmux/examples/watch.rs`, and
  `crates/libtmux/examples/native_workflow.rs` add a `**Contents**` navigation
  bar, adopt `TmuxText::display_lossy`, and rename captured bytes cleanly.
  (#446)

## 0.4.1 - 2026-12-15

Patch release across all five crates deduplicating linked-window panes in
`tmux-mcp` `search_panes` and `list_panes`, marking retired `Planner::Marked`
compatibility stubs deprecated, cleaning up example calls, and aligning CI
SemVer comments with `0.x.0` / `0.x.N`.

### Changed

- `crates/libtmux/examples/orchestrate.rs`,
  `crates/libtmux/examples/native_workflow.rs`, `justfile`,
  `scripts/public-api/public_api.py`, and `.github/workflows/ci.yml` remove
  a leftover turbofish, replace a discarded capture result, and align CI
  SemVer comments with `0.x.0` / `0.x.N`. (#444)

## 0.4.0 - 2026-12-15

Minor release across all five crates shrinking `libtmux::Error` and
`OperationError` to at most 64 bytes, unifying blocking error returns onto
`Error`, defaulting `with_*` lifecycle scopes to `Error` (with `try_with_*`
for custom error types), removing `Planner::Marked`, adding `TmuxText` views
and symmetric comparisons, migrating `#[allow]` to `#[expect]`, simplifying
examples and docs, adding `tmux-mcp` task routing, and adopting `0.x` SemVer.

### Changed

- `Server::with_temporary`, `Server::with_session`,
  `crates/libtmux/examples/first_script.rs`,
  `crates/libtmux/examples/first_service.rs`, `docs/blocking.md`,
  `docs/tokio.md`, `crates/libtmux/README.md`, `crates/tmux-mcp/README.md`,
  `crates/libtmux-core/CHANGELOG.md`, and `.github/WRITING.md` simplify
  introductory examples, remove hidden `# ` doctest lines, add
  task-oriented MCP tool routing, and adopt `0.x` SemVer wording
  (`0.x.0` minor breaking releases; `0.x.N` patches). (#442)
- Workspace Clippy lints enable `result_large_err = "warn"` alongside
  compile-time assertions enforcing `<= 64`-byte footprints on `libtmux::Error`
  and `libtmux_core::Error`. (#435)
- Workspace Clippy lints enable `allow_attributes_without_reason = "warn"`,
  migrating unconditional `#[allow(...)]` suppressions to `#[expect(...,
  reason = "...")]` and pruning obsolete suppressions. (#440)
- `README.md`, `docs/`, `examples/`, and `tmux-workspace` updated for
  `Error`-default `with_*` / `try_with_*` lifecycle scopes and
  `Planner::Folding` after retiring `Planner::Marked`. (#438)

## 0.3.1 - 2026-12-15

Patch release across all five crates preserving pinned control-mode launcher
`argv[0]`, single blank-row capture cardinality, printed trailing spaces on
joined captures, and deduplicated physical pane discovery via
`Server::unique_panes`.

### Added

- `Server::unique_panes` in `libtmux::blocking` and `libtmux::tokio`
  deduplicates physical panes across linked windows for bulk operations. (#433)

### Fixed

- `Pane::capture_with` and `CaptureOptions::needs_wrap_trim` now preserve
  single blank rows (`[""]`), keep printed trailing spaces under
  `join_wrapped()`, return `Vec::new()` for quiescent `-P` probes, and add
  multi-version real-tmux tests alongside computed `Pane::wait_for_text`
  examples. (#433)
- `ControlMode::attach` now preserves the resolved launcher `argv[0]` across
  blocking and Tokio clients, `TestServer` and `socket_selection` resolve
  `mise` shims before sanitising isolated environments, `capture_isolation`
  widens joined-capture wait deadlines for shim latency, `pane_exit` nudges
  reaping on `tmux` builds older than 3.6 where `libutempter` delays
  `pane_dead_status`/`pane_dead_signal` updates, and
  [`.github/CONTRIBUTING.md`](.github/CONTRIBUTING.md) documents
  `LIBTMUX_TEST_TMUX=$(mise which tmux)`. (#431)

## 0.3.0 - 2026-12-14

All five crates graduate to `0.3.0`: `libtmux-macros`, `libtmux-core`,
`libtmux`, `tmux-workspace`, and `tmux-mcp`, and `cargo add libtmux` resolves it
without naming a prerelease.

Folds `libtmux-blocking` and `libtmux-tokio` into `libtmux`, adds private
server lifecycles (`Server::temporary`, `Server::temporary_in`,
`Server::with_temporary`), receipt-backed `find_or_create_session`, shell-free
Rust examples, byte-preserving buffer names, and generation-checked lookups,
together with the fix below.

### Fixed

- `owned_socket::socket_closed` opens its nonblocking Unix probe socket
  with `FD_CLOEXEC` and `FIONBIO` on Apple, AIX, and Haiku targets where
  `SOCK_NONBLOCK` and `SOCK_CLOEXEC` do not exist, and the binary workflow
  now runs on pull requests touching workspace crates. (#429)

## 0.3.0-alpha.1 - 2026-12-14

Five crates ship at `0.3.0-alpha.1`: `libtmux-macros`, `libtmux-core`,
`libtmux`, `tmux-workspace`, and `tmux-mcp`. The native blocking and Tokio
clients are modules of `libtmux`.

Folds `libtmux-blocking` and `libtmux-tokio` into `libtmux`, adds private
server lifecycles (`Server::temporary`, `Server::temporary_in`,
`Server::with_temporary`), receipt-backed `find_or_create_session`, shell-free
Rust examples, byte-preserving buffer names, and generation-checked lookups.

### Added

- `Server::temporary` and `Server::with_temporary` start a private daemon
  under `TMUX_TMPDIR` or the system temporary directory and stop it on
  return, panic or cancellation. `ScopeError` now carries a lifecycle error
  type and `TemporaryServerError::retained_directory` exposes leftover paths
  to callers while omitting them from error logs. (#417)
- `Server::find_or_create_session` finds an exact session name or creates
  a detached session. Only the creator receives a cleanup receipt. Both
  clients can use `Server::session_by_key` to look up either result. (#419)

### Changed

- **Breaking.** Both clients accept buffer names as bytes in `set_buffer`,
  `load_buffer`, `save_buffer` and `paste_buffer`. Use `Some(b"notes")`
  for a literal or `Some(name.as_bytes())` for a name from `buffer_names`.
  This preserves names that contain invalid UTF-8. (#384)
- The README’s split-pane example prints `42` on its own line even when
  the first command reaches the shell before its prompt appears. (#340)
- Rust examples, guides, and READMEs manage servers directly with
  `Server::temporary`, `Server::temporary_in`, and `Server::from_env`,
  removing shell socket setup and cleanup scripts. (#427)
- The weekly compatibility check runs `refresh-client -l` on tmux 3.6a,
  the first release on which libtmux sends the clipboard query. (#424)
- **Breaking.** `libtmux-blocking` and `libtmux-tokio` are retired, and 0.2.0
  is the last release of each. Depend on `libtmux` instead: its default
  features provide `libtmux::blocking`, and the `tokio` feature adds
  `libtmux::tokio`. Replace `libtmux_blocking::X` with `libtmux::blocking::X`
  and `libtmux_tokio::X` with `libtmux::tokio::X`. The
  [migration guide](crates/libtmux/docs/migration.md#move-from-020-to-one-application-crate)
  lists each dependency, import and signature change with its code.
- The MCP wait tests now check live output only after tmux has captured
  the initial screen. A slow reader could make these tests fail. (#341)
- CI skips unrelated tmux, API and Python bridge checks for middle pull
  requests in a GitHub stack. The lowest open request and the tip keep
  the full set of checks. (#381)
- The release order is `libtmux-macros`, `libtmux-core`, `libtmux`,
  `tmux-workspace`, then `tmux-mcp`. It has two fewer steps than before.
- New GitHub releases include the upgrade summary and a link to the
  changelog at that tag. Uploading the archive again keeps the notes. (#401)
- The repository README and the `libtmux` README show one install,
  `cargo add libtmux`, with a first script, a Tokio service and a mixed
  application that builds both clients from one `ServerConfig`. The two driver
  guides are the module documentation of `libtmux::blocking` and
  `libtmux::tokio`, at `crates/libtmux/docs/blocking.md` and
  `crates/libtmux/docs/tokio.md`.
- The MCP setup guides explain that the default tools can run shell
  commands and show how to choose inspection tools instead. (#367)

### Fixed

- `SessionName`, `Client::session` and `findings.md` distinguish tmux
  releases that replace `:` and `.` with underscores at creation from newer
  releases that keep the spelling while still rejecting plain target lookups.
  (#426)
- Release planning rejects stale exact requirements for crates in the
  same release and for target-specific dependencies. (#412)
- `just examples` bounds each command at two minutes, closes stdout even
  when a detached writer outlives the process group, and fails if the
  sandbox check exits nonzero or the MCP server fails to initialize. (#389)
- The format-row fuzzer can exercise pane listings again. Its sample
  rows now include `scroll_position`, and tests decode every sample
  with the same field order as the fuzzer. (#408)
- Refreshing a session, window or pane after tmux restarts reports
  `Error::ServerGenerationChanged`. Capturing an old pane can no longer
  read a new pane that reused its ID. (#359)
- `native-api` preserves string literals when it generates blocking methods
  and examples, including text that looks like `.await` or `///`. (#344)
- `LIBTMUX_TEST_TMUX` selects the same tmux binary for the test server and
  commands inside its panes, even when `PATH` has another version. (#336)
- Both clients return `Error::DecodeListing` when a lookup by ID or index
  receives a different object. `Pane::window` checks the source pane and
  its window in the same read. (#420)
- `blocking::Server::wait_for_channel` returns `ChannelWait::TimedOut`
  when its deadline expires while identifying the daemon. A cleanup
  failure still returns an error. (#421)
- Both clients reject overlong socket paths when building a server.
  `SocketPathTooLong` reports the resolved path length in bytes. (#390)
- If control mode fails to start through a copied tmux wrapper, the
  error identifies the script and explains how to find a helper beside
  it. (#388)
- `just fixture-root` recognises directories that other Rust tests are
  still using. Concurrent test runs can share the fixture root. (#386)
- `Server::buffer` returns `Ok(None)` for a missing buffer. A failed read
  returns an error, including `ErrorKind::ServerGone` when the server
  is unavailable. (#385)
- The `mcp-swap` startup test accepts a valid response that takes more
  than a second and checks that cleanup stopped the child. (#363)
- On Linux, `mcp-swap` skips older processes when cleaning up after
  its startup check. On busy hosts the check could time out. (#365)
- The control mode cancellation tests read the probe PID only after the
  fixture has written it. An empty file could fail the check. (#366)
- The channel restart test waits for a client on each daemon. A slow
  startup could fail the test before the first client ran. (#400)
- Interactive `tmux-workspace load` tests wait for the command to exit.
  A slow setup script could leave a progress line on screen long enough
  for the tests to mistake it for the final result. (#374)

## 0.2.0 - 2026-12-06

All seven crates graduate to `0.2.0`: `libtmux`, `libtmux-core`,
`libtmux-blocking`, `libtmux-tokio`, `libtmux-macros`, `tmux-workspace` and
`tmux-mcp`, and `cargo add libtmux` resolves it without naming a prerelease.

Introduces the shared `libtmux-core` domain with native blocking and Tokio
clients, generation-bound creation receipts, literal `PaneProgram` arguments,
scoped routed control, byte-preserving scalar options, and standalone
`#[derive(Filterable)]`, together with the fixes below.

### Fixed

- `#[derive(Filterable)]` uses the query API of the package that exports it
  directly or through a facade namespace. Renamed Cargo dependencies retain
  their provider. (#208)
- `libtmux-tokio::Server::shutdown` waits for `with_session` cleanup after
  cancellation and reports `Error::ScopedCleanupFailed` if cleanup of an
  abandoned scope fails. (#205)
- `Pane::send_key_names` refuses an unrecognised name before sending any keys.
  Use `Pane::send_keys` or `Pane::send_line` to type literal text. (#203)
- Reusing a session creation receipt after cleanup reports
  `ErrorKind::ObjectGone` in both clients. A replacement session keeps
  running. (#218)
- Ranged pane capture reports `CaptureRangeChanged` when scrolling changes the
  observed history extent before tmux takes the capture. (#204)
- Pane waits in both clients honour the caller's deadline during capture and
  between polls. A zero timeout still checks the pane once. (#202)
- `Server::hierarchy` preserves the session and window index on panes under
  each window link in `libtmux-blocking` and `libtmux-tokio`. (#209)
- `list_panes` in `tmux-mcp` returns each physical pane once when a window
  has multiple links. (#211)
- `recover.rs` counts window links before and after unlinking one index and
  prints the remaining placements.
- **Breaking.** `Planner::Marked` preserves tmux's pane mark and now runs
  a creation before commands that use its receipt. Read invocation boundaries
  from `Planner::steps`, as with `Planner::Folding`. (#210)

## 0.2.0-alpha.2 - 2026-12-06

`libtmux`, `libtmux-core`, `libtmux-blocking`, `libtmux-tokio`,
`libtmux-macros`, `tmux-workspace` and `tmux-mcp` are all at `0.2.0-alpha.2`.

Adds literal pane program arguments, byte-preserving scalar option reads
and restoration, detached window moves, scoped routed control,
connected-daemon capabilities, and exact prerelease install instructions.

### Added

- `Server::pane_by_key` resolves a pane key from either client to a handle
  for input and waits. Use `Server::capture` with the same key to read the
  screen directly. (#222)
- `PaneProgram` supplies executable and argument boundaries for session,
  window and pane creation, respawn and shared plans. Empty arguments
  remain distinct. (#162, #275)
- `Session::effective_option` reports whether a scalar value is local or
  inherited, preserving literal text bytes and empty local strings in
  both clients. `Session::typed_option` returns `None` for empty indexed
  slots. The palette example restores local overrides and inheritance.
  (#240, #246)
- `Server::with_routed_control` attaches a control client to a session for
  a callback. Both clients confirm shutdown on return, and Tokio
  supervises cleanup after cancellation. (#241, #245)
- `Server::daemon_capabilities` reports the features and workarounds for
  the connected daemon's tmux version. MCP exposes the same release rules
  through `get_tmux_capabilities`. (#158, #259)
- `install_executable_bytes` preserves non-UTF-8 fixture script bytes through
  the readiness check in both native clients. (#262)
- `Window::link_to_detached` and `WindowLink::move_to_detached` place a
  shared window without selecting it in the destination session. Both
  clients support the native `-d` behaviour. (#221, #242)

### Changed

- The Rust quick start lists sessions on a running tmux server. The next
  example tests an interactive greeter from its first prompt to its exit
  status on a private socket. (#238, #239)
- The Cargo guides pin the documented prerelease, including the lockfile for
  `tmux-mcp` on Rust 1.88. Each native fixture example can be copied verbatim
  into a Cargo project. (#212, #213, #227)
- CI type-checks the two Python modules embedded in the workspace CLI
  alongside the release scripts and their fixtures. (#195)
- Live Tokio and blocking documentation examples use separate tmux
  sockets so a daemon exiting after one example cannot disrupt the next.
  The first Tokio quickstart still exercises the default socket. (#195)
- `libtmux/setup-tmux` installs the pinned tmux 3.3a binary for Python bridge
  CI alongside the default binary. Contributors can install test versions
  locally with `libtmux/mise-tmux`. (#249)

### Fixed

- Control requests accept a verified nonce fence when tmux ends its
  deferred diagnostic with `%end`. (#275)
- `Pane::respawn` and `Window::respawn` redact the supplied shell command
  from blocking and Tokio command diagnostics. (#275)
- Daemon discovery preserves tmux's error when it names a different
  socket whose path starts with the requested socket path. (#259)
- Pane waits in the blocking and Tokio clients retry a confirmation
  when tmux closes its client during shutdown. They return
  `PaneWait::Dead` after the endpoint confirms the daemon has gone. (#278)

## 0.2.0-alpha.1 - 2026-11-29

`libtmux`, `libtmux-core`, `libtmux-blocking`, `libtmux-tokio`,
`libtmux-macros`, `tmux-workspace` and `tmux-mcp` are all at `0.2.0-alpha.1`.

This is the first release of the separate native blocking and Tokio clients.
They share requests, snapshots and creation receipts through `libtmux-core`.
[Migration from 0.1.2][native-client-migration]

[native-client-migration]: crates/libtmux/docs/migration.md

### Added

- `libtmux-core`, `libtmux-blocking` and `libtmux-tokio` provide shared tmux
  values and separate native clients. Applications can use the blocking
  client without Tokio, or pass the same pane keys to both clients.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))

### Changed

- **Breaking.** `libtmux` defaults to the blocking client. Async applications
  enable `tokio` and use `libtmux::tokio`, or depend on `libtmux-tokio`
  directly. The [migration guide](crates/libtmux/docs/migration.md) explains the changed imports and creation
  results. ([#187](https://github.com/libtmux/libtmux-rs/pull/187))
- `cargo deny check` now accepts RUSTSEC-2026-0543, which marks `chrono`
  unmaintained, so `just check` passes again. Only `tmux-mcp` reaches `chrono`,
  through `rmcp`, and no `rmcp` release drops it yet. `deny.toml` names that one
  advisory and says when to delete the entry; every other advisory still fails
  the check, as do yanked crates, licences, bans and sources. (#171)
- CI installs the toolchain `rust-toolchain.toml` pins and caches builds with
  `actions-rust-lang/setup-rust-toolchain`, where jobs installed `stable` and
  let the pin override it inside the checkout. Clippy and rustfmt failures now
  show on the pull request diff. The 1.85.0 and 1.88.0 floors and `nightly`
  install alongside the pin. (#140)
- **Behaviour change.** The Cargo runner in `.cargo/config.toml` is now
  `scripts/sandbox/sandbox_runner.py`, a typed Python script that `uv` runs, so
  `cargo test`, `cargo run` and `cargo bench` in a checkout need `uv` on `PATH`.
  It sets the same environment, exits with the same statuses and prints the same
  messages as the shell runner it replaces, and removes the `PATH` entry and
  variables `uv` adds. Measured on one loaded Linux host, it starts a binary in
  106 ms at the median, where the shell runner took 59 ms. (#160)
- The support scripts are typed Python under `scripts/<name>/`, each with a
  README and pytest tests, and `just scripts` formats, lints, type-checks and
  tests them with ruff, ty and pytest, which `just check` runs. They replace the
  shell scripts `check-doctest-sandbox.sh`, `check-package-contents.sh`,
  `compat-lanes.sh`, `require-tests.sh`, `run-examples.sh`, `sandbox-outside.sh`,
  `sandbox-runner.sh` and `test-tmux-format-compat.sh`. The `ci-test` and
  `compat-supervisor-test` recipes are gone, and the planner, the supervisor and
  the other Python scripts moved into their own directories. (#160)
- CI installs tmux and its build dependencies with the shared `apt-get` action
  of `libtmux/.github`, pinned by commit, and the repository no longer carries
  `scripts/apt-get.sh`. The compatibility lanes keep their own tmux build,
  because the shared `build-tmux` action pins a release by the checksum of its
  archive where `.github/ci-matrix.txt` pins the commit each tag must name.
  (#160)

### Removed

- The tmuxp parity run and the CLI benchmark against tmuxp (`just parity`,
  `just bench-cli` and the weekly `parity` CI job), the structure tmuxp 1.74.0
  builds for each of its examples under
  `crates/tmux-workspace/tests/fixtures/tmuxp/expected/`, and the Python parity
  ledger `crates/libtmux/docs/parity.md` with its checker, `just parity-claims`.
  The tmuxp example workspaces stay as test inputs, and the checked format
  catalog table the ledger held is now `crates/libtmux/docs/format-catalog.md`.
  The Speed against tmuxp section of the workspace CLI guide went with the
  benchmark. (#160)

## 0.1.2 - 2026-11-01

`libtmux`, `libtmux-macros`, `tmux-workspace` and `tmux-mcp` are all 0.1.2.
Each crate now ships its own changelog (#128). No crate's code changed.

### Changed

- **Behaviour change.** `cargo test`, `cargo test --doc`, `cargo bench` and
  `cargo run` in a checkout of this repository no longer see `TMUX`,
  `TMUX_PANE`, `LIBTMUX_SOCKET` or `LIBTMUX_SOCKET_PATH`, and get a private
  `TMUX_TMPDIR` that a runner searches for servers a test left behind, failing
  the run when it finds one. Since 0.1.1 a `Server::new()` that names no socket
  reaches the server its caller is inside or tmux's default socket, so a test
  without one could drive the developer's own session. To reach a real server
  on purpose, run the built binary, or name it to `cargo run` with
  `LIBTMUX_SANDBOX_TMUX`.
  A run exits 78 before the binary starts when `TMPDIR` is relative or would put
  a socket path past 100 bytes, so shorten `TMPDIR`; and exits 70 when a binary
  that passed left a tmux server, which the runner stops, or started one on the
  default socket outside the sandbox, which it leaves alone. Published crates
  are unaffected. (#126)

## 0.1.1 - 2026-10-31

`libtmux`, `libtmux-macros`, `tmux-workspace` and `tmux-mcp` are all 0.1.1.
`libtmux`, `tmux-workspace` and `tmux-mcp` now pass tmux neither `-L` nor `-S`
when no socket is named in code or on the command line and neither
`LIBTMUX_SOCKET_PATH` nor `LIBTMUX_SOCKET` is set, so tmux picks the server.
To pin one, name its socket or set either variable. JSON layouts need tmux 3.8.

### Changed

- CI builds tmux 3.3a and 3.8 on each push and pull request, and every lane
  in `.github/ci-matrix.txt` on the weekly schedule and on a dispatch with
  `scope=full`. A dispatch also takes `tmux-ref`, `rust-toolchain`, `os` and
  `tmate`, so any branch can build any tmux version, tag, branch or commit.
  `LIBTMUX_COMPAT_LANES="3.3a 3.8" just compat` builds chosen lanes locally.
  (#118)

## 0.1.0 - 2026-10-25

The first final release: `libtmux`, `libtmux-macros`, `tmux-workspace` and
`tmux-mcp` are all 0.1.0, and `cargo add libtmux` resolves it without naming
an alpha.

### Changed

- Releases are numbered `0.1.N` from `0.1.0` on, with no `-alpha` tag unless
  the maintainer asks for one. Every `0.1.N` release may change the API, and
  the changelog marks each break with **Breaking.** The READMEs say so in one
  shared sentence in place of the alpha banner.

### Fixed

- The `wait_for_text` tool text, its README section and the `libtmux`
  migration guide no longer promise that text scrolling past between checks
  is seen below tmux 3.7, and the crate READMEs no longer claim macOS test
  runs in CI. (#97)
- The `libtmux` README, design and migration guides, and the capability
  summaries now say which refused commands the guard does not read when they
  are nested in another command, on which tmux releases, and whether the
  result is a server exit, the wrong buffer or a tmux error. The README also
  says `PaneWait::Dead` carries no text. (#99)
- `cargo test --test optional_features` now names the missing `test-support`
  feature instead of reporting `ok. 0 passed`. (#99)

## 0.1.0-alpha.17 - 2026-10-24

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.17;
`tmux-mcp` is 0.1.0-alpha.18.

tmux 3.7 is now the floor for control acquisition and the tools built on it;
everything else keeps the 3.3a minimum, with each operation naming the release
it needs and refusing below it. `wait_for_text` now works on tmux 3.3a
through 3.6, and `capabilities.json` lists every optional operation.

### Added

- A capability registry, `capabilities.json` at the workspace root, lists each
  optional tmux operation with the release it needs, how a caller is refused
  below it, the public APIs it affects and the releases with a known defect.
  It is emitted from the tables the refusals read, and a test fails when the
  committed file differs from them. (#72)

### Changed

- CI no longer runs the test suite on macOS. macOS stays supported on a
  best-effort basis, and the release workflow still builds and attaches the
  macOS binaries. (#87)
- Control acquisition, pane streams, subscriptions and the MCP tools that
  require them need tmux 3.7 or newer and a compatible native client. A daemon
  ranking below 3.7 final (`next-3.7`, `3.7-rc*`) refuses acquisition;
  `3.8-rc2` and `next-3.8` are eligible. Ordinary subprocess operations and
  polling keep the tmux 3.3a minimum. (#72)

### Security

- The release binaries of `tmux-mcp` and `tmux-workspace` build against tokio
  1.54.1, which fixes RUSTSEC-2026-0386 in tokio's `AsyncFd` constructors.
  (#92)

## 0.1.0-alpha.16 - 2026-10-18

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.16;
`tmux-mcp` is 0.1.0-alpha.17.

tmux 3.3a is now the minimum. Every crate reads the running server's version
before it sends anything and refuses an older server, or a report that names
no release, with the remedy. Callers that upgrade must handle
`Error::UnrecognizedTmuxVersion` and drop the removed `since` constants.

### Changed

- **Breaking.** `libtmux`, `tmux-mcp`, and `tmux-workspace` require tmux 3.3a
  or newer, checked against the running tmux server rather than the `tmux`
  executable. Raw commands, chains and scoped operations refuse an older
  server, including 3.3, with `Error::UnsupportedTmuxVersion` before any
  effect; an absent endpoint checks the executable that would start it.
  Upgrade tmux and restart the server, or pin the previous release. (#70)

## 0.1.0-alpha.15 - 2026-09-27

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.15;
`tmux-mcp` is 0.1.0-alpha.16.

Nothing in the API changes. Each crate's page on crates.io and docs.rs now
opens with its logo.

### Changed

- Each crate's README opens with its logo, and each crate packages the SVG and
  PNG under `assets/`. The images load from absolute URLs, so the logo also
  shows where `libtmux` embeds its README in the API reference. (#36)

## 0.1.0-alpha.14 - 2026-09-27

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.14;
`tmux-mcp` is 0.1.0-alpha.15.

Take this one if you run `tmux-workspace` as a command: every command's help
and manual page describe each argument and end with examples, `load --dry-run`
shows what a load would build, `cargo install tmux-workspace` builds it by
default, and releases carry prebuilt binaries for it and `tmux-mcp`. `load`
passes a variable's value to the pane's environment instead of pasting it into
the command, where a value holding shell syntax ran as code. The library reads
a tmuxp document the way tmuxp and the command do, which changes `PaneConfig`
and refuses a document without `windows`, and `tmux://capabilities` leaves
tool schemas to `tools/list`. Each breaking change is marked below.

### Added

- Releases of `tmux-workspace` and `tmux-mcp` carry prebuilt binaries for
  Linux (musl, x86_64 and aarch64) and macOS (arm64 and x86_64), with build
  provenance, and `cargo binstall` installs them. (#33)

### Changed

- The `tmux-workspace` README covers the command: install, load, one command
  per task and the differences from tmuxp. `docs/cli.md` is its reference, and
  the library guide is its docs.rs page. The `libtmux` migration guide covers
  each release, newest first. (#33)

## 0.1.0-alpha.13 - 2026-09-26

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.13;
`tmux-mcp` is 0.1.0-alpha.14, because it was already at alpha.13.

Take this one if you load tmuxp workspaces: `tmux-workspace` ships a binary
behind its `cli` feature that loads, freezes and converts them, imports
tmuxinator and teamocil files, and reports to scripts in JSON or NDJSON. A
plan's panes now build in the order the workspace gives them -- a four-pane
window had come out A, D, C, B -- and a window of five or more panes builds at a
default terminal size. Layout strings are checked before they reach tmux, which
on 3.3 and 3.3a exits its whole daemon on one it cannot parse. Two changes are
breaking: `ServerBuilder::colors` refuses `88`, and `Workspace::from_yaml`
refuses a `session_name` containing `:` or `.`.

## 0.1.0-alpha.12 - 2026-09-19

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.12;
`tmux-mcp` is 0.1.0-alpha.13, because it was already at alpha.12.

Take this one if you pass names, titles or start directories you did not write
yourself: they reach tmux as literal text now, so a value holding `#{...}` is a
value rather than a format, and text beginning with `-` is not read as a flag.
Failures that used to vanish now arrive -- a control stream reports its errors,
a scoped operation keeps its own failure alongside its cleanup's, and a setup
failure names the frame limit it hit instead of an ordinary close. Options have
one reader and checked writes, and the lenient `*_or_empty` listing twins are
gone.

### Changed

- `Window::select_layout` and layout operations in plans, workspaces and
  MCP refuse invalid layouts before dispatch. Unique preset prefixes remain
  accepted. (#28)

## 0.1.0-alpha.11 - 2026-09-12

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.11;
`tmux-mcp` is 0.1.0-alpha.12, because it was already at alpha.11.

Take this one if you build tmux plans, and especially if a plan of yours sends
text: `plan::SendKeys::text` documented literal text and did not send it
literally, so text naming a tmux key was pressed rather than typed. A plan can
now reach all four sides of a split rather than two, asking a client what it is
attached to costs one tmux command instead of two, and the MCP tells an agent
that a malformed target is bad input rather than an object that went away --
which had been advice to retry something that could never resolve.

## 0.1.0-alpha.10 - 2026-09-07

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.10;
`tmux-mcp` is 0.1.0-alpha.11, because it was already at alpha.10.

Take this one if you run the MCP server, and especially if you run it on
macOS, where `run_shell_command` could not deliver its completion frame at
all and every run waited out its deadline. The tool surface is now frozen
behind a typed manifest and reported by `tmux://capabilities`, so a caller
can read what it was given instead of inferring it by trying. Pane input
fails closed when it cannot prove which pane will receive it, and the
configuration swapper is a transactional Rust binary in place of a Python
script that rewrote files where they sat.

Every breaking change here is in the MCP surface. The libraries only gain:
three pane accessors, the resolved tmux executable, and operand delimiting
so a value beginning with a dash is not read as a flag.

### Changed

- The configuration swapper is `tools/mcp-swap`, a Rust binary, in place of
  `scripts/mcp_swap.py`. It authenticates every selected config and recovery
  artifact before building or writing, rejects path and inode aliases, and
  commits `use` or `revert` as one rollback-safe transaction; versioned state
  binds config and backup bytes, modes, identities, and topology, so `revert`
  refuses a file a human edited or replaced. A dry run performs the same
  read-only plan without building, launching a server, or writing.

## 0.1.0-alpha.9 - 2026-08-31

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.9;
`tmux-mcp` is 0.1.0-alpha.10, because it was already at alpha.9.

Take this one if you drive tmux from an async caller, or if you pass it names
that came from somewhere you do not control. Blocking tmux operations no
longer deadlock the runtime they are called from, and option, hook,
environment, layout, and workspace inputs are validated and separated from
tmux flags before execution; `tmux-workspace` now rejects names and start
directories that could be read as tmux formats or options.

Three exported items changed shape. `OptionSchema::scope` is replaced by
`scopes` and `accepts`, `Error::LinkGone` carries `kind` and `target`, and the
MCP `cancel_job` tool is now `forget_job`.

### Security

- Option, hook, environment, layout, and workspace inputs are validated and
  separated from tmux flags before execution. (#16)

## 0.1.0-alpha.8 - 2026-08-22

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.8;
`tmux-mcp` is 0.1.0-alpha.9, because it was already at alpha.8.

Take this one if you run tmux below 3.7: `ControlSender::mute_pane` could kill
the tmux server outright on every supported release but the newest.

### Fixed

- `Error::kind` reports a replaced tmux server as `ObjectGone` rather than
  `Refused`. A daemon that restarted on the same socket reissues ids from the
  start, so every handle captured from the previous one names something that
  is not there, and looking it up again is exactly the fix `Refused` said
  would not help. `Error::is_object_gone` now answers `true` for it, and
  `tmux-mcp` reports it as `"stale": true`.
- `Error::kind` no longer reports a missing tmux server as `Refused`, whose
  documented meaning is that the arguments were wrong. tmux exits 1 for a
  command it refused and for one that found no server, and separates them
  only in stderr. A caller branching on the kind was told to fix a request
  that was never the trouble; `tmux-mcp` reported the same thing on the wire
  as `"kind": "refused"`.

### Added

- `ErrorKind::ServerGone`, `Error::ServerGone` and `ServerGoneKind`, naming
  which way a server was not there: never started, unreachable on its socket,
  lost with the command in flight, or shut down with it in flight. The wording
  is pinned against every supported tmux release. `tmux-mcp` reports it as
  `"kind": "server_gone"`, and as an internal error rather than
  `invalid_params`, because the request was not what failed.

## 0.1.0-alpha.7 - 2026-08-22

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.7;
`tmux-mcp` is 0.1.0-alpha.8, because it was already at alpha.7.

No published code changed. Each crate's install instructions name the current
version, and a test that typed into a pane before its shell could read was
fixed.

## 0.1.0-alpha.6 - 2026-08-16

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.6;
`tmux-mcp` is 0.1.0-alpha.7, because it was already at alpha.6.

### Fixed

- `Error::control_mode_unrepresentable` wore a doc comment left behind by
  `control_mode_closed`.
- `Command::arg` and `Command::target` had swapped doc comments, and
  `control_mode_line`'s was spliced between them.
- `just doc-blocks` now also fails when a doc comment sits below a non-doc
  attribute, which is the shape a split leaves when it lands on a sentence
  boundary. It found the two above on its first run.
- Three doctests exercised tmux 3.3 capabilities without guarding on the
  version, so the whole doc suite failed on tmux 3.2a -- a lane CI runs.

## 0.1.0-alpha.5 - 2026-08-16

`libtmux`, `libtmux-macros`, and `tmux-workspace` are 0.1.0-alpha.5;
`tmux-mcp` is 0.1.0-alpha.6, because it was already at alpha.5.

### Added

- `Debug` on every public type, enforced by `missing_debug_implementations`.
- A runnable example on every crate-root type, enforced by
  `just example-coverage-check`.
- A recorded public API surface: `just api`, `just api-check`.
- `just doc-blocks`, which catches a doc comment split across two items.
- Fuzz targets for the control-mode, filter-expression, and workspace-YAML
  parsers. `just fuzz <target>`; weekly in CI.
- A test that handle equality and hashing separate two servers, and that the
  four handles are `Clone + Debug + Eq + Hash + Send + Sync`.
- `crates/libtmux/docs/format-coverage.txt`, measuring the format catalog
  against tmux's own source: 178 catalogued, 80 excluded, 15 missing.
  `just format-coverage-check` fails on drift.

### Fixed

- Twelve parity rows were `planned` after shipping.
- `just api-check` used a fixed `/tmp` path, shared between checkouts.

### Removed

- The `semver` recipe. `cargo-semver-checks` skips every lint on a
  prerelease-to-prerelease step and then reports success.

## 0.1.0-alpha.4 - 2026-08-15

`libtmux` and `libtmux-macros` are 0.1.0-alpha.4; `tmux-mcp` is 0.1.0-alpha.5,
because it already occupied alpha.4. Its own behaviour is unchanged since then:
it is republished to pick up the licence and repository metadata.

### Changed

- Licensed under `MIT OR Apache-2.0` rather than MIT alone, matching Rust
  convention. Releases up to and including `0.1.0-alpha.3` were MIT only.
- `repository` points at this workspace rather than at the Python libtmux
  repository, which does not contain this code.
- Published from CI by a `v*` tag, with no stored API token: the workflow
  exchanges a GitHub OIDC identity for a short-lived crates.io token.

## tmux-mcp 0.1.0-alpha.4 - 2026-08-14

No entries that span crates.

## 0.1.0-alpha.3 - 2026-08-14

No entries that span crates.

## 0.1.0-alpha.2 - 2026-08-14

No entries that span crates.

## 0.1.0-alpha.1 - 2026-08-13

First published alphas. These predate this repository, which was extracted from
the Python libtmux repository without its history, so their changes are not
itemized here.

[blocking-tag]: https://github.com/libtmux/libtmux-rs/blob/libtmux-blocking@v0.2.0/crates/libtmux-blocking/CHANGELOG.md
[tokio-tag]: https://github.com/libtmux/libtmux-rs/blob/libtmux-tokio@v0.2.0/crates/libtmux-tokio/CHANGELOG.md
