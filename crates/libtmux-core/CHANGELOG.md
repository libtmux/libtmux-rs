# Changelog

Notable changes to `libtmux-core`. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Before `1.0.0`, breaking changes land only on minor releases (`0.x.0`);
patch releases (`0.x.N`) stay backwards-compatible within the same minor
series. The changelog marks each break.

## Unreleased

### Added

- `ProgramOutput`, `ProgramOutputLimits`, `ProgramReport` and `ProgramStop`
  hold the bounded output, the exit and the stop request of a program that
  `libtmux` runs in a window of its own. `ProgramStop::Unidentified` is a
  stop that sent nothing because the pane's process could not be identified
  as the program. `ProgramOutput::incomplete` marks output that is missing
  lines for a reason other than its limits. `ProgramOutput::is_truncated` is
  also true when the pane cannot be shown to have every line: once tmux has
  dropped lines at the pane's `history-limit`, once the scrollback was cleared,
  for a program on the alternate screen, in a pane that is lower than it was
  when the program started, and while tmux may have output left to read. (#498)
- `driver::ObjectKind::Program` is the kind of an `Error::ObjectGone` whose ID
  is the pane of a program that something else respawned. The pane is there,
  and the program is not. (#498)
- `since::PROGRAM_OWNED` is tmux 3.6, the first release `libtmux` runs a
  program on in a window of its own. An older tmux built with `libutempter`
  can leave a program that has ended without an exit status. (#498)
- `capabilities.json` lists `program-argv` and `program-owned`, the IDs that
  [libtmux/central#32](https://github.com/libtmux/central/pull/32) defines.
  `program-argv` starts at tmux 3.3a and lists the creation and respawn APIs
  that take a `PaneProgram`. `program-owned` starts at tmux 3.6 and is
  refused below it with `Error::UnsupportedCapability`. Its commands include
  the `run-shell`, `if-shell` and `list-panes` that reading a program sends,
  and the `kill-pane` that removes it. (#498)
- `control::require_shared_control` accepts `#{pane_pid}` in an output format,
  so a program started from a handle on a control connection is started over
  that connection. (#498)

### Fixed

- A `PaneProgram` without arguments gets every variable of the pane's
  environment. It was started through `/bin/sh`, which drops names such as
  `spring.profiles.active` and sets `IFS` and `PPID` itself. It is now started
  through `/usr/bin/env`, or through `nice -n 0` when its name contains `=`,
  and tmux reports that in `pane_start_command`. (#498)

## 0.4.8 - 2026-12-19

### Added

- `TmuxText` implements `Default`, `Borrow<[u8]>`, `From<&[u8]>`,
  `From<Box<[u8]>>`, `From<Cow<'_, [u8]>>`, `From<Cow<'_, str>>`,
  `From<[u8; N]>`, `From<&[u8; N]>`, and byte-array `PartialEq` comparisons,
  and adds `contains`, `starts_with`, `ends_with`, `strip_prefix`,
  `strip_suffix`, `trim_ascii`, `trim_ascii_start`, and `trim_ascii_end`.
  (#462)
- `driver::Error` adds `is_link_gone`, `is_not_inside_tmux`,
  `is_partial_effect`, `is_server_generation_changed`, `is_server_gone`,
  `is_session_exists`, `is_timeout`, and `is_unsupported_version`. (#462, #468)
- `ObjectKey::id_ref`, `CreatedSession::{session_id, window_id}`,
  `CreatedWindow::{session_id, window_id}`, and
  `CreatedPane::{session_id, window_id}` borrow IDs without cloning. (#462)
- Pure unit tests cover `window_link`, `split_pane`, `snapshot::list`, and
  `Box<Error>` `Error::source()` downcast parity. (#462)

### Changed

- Removed `thiserror` from `libtmux-core` with handwritten `Display` and
  `Error` implementations preserving `Box<Error>` `source()` downcasts;
  enabled `doc_cfg` under `docsrs`. (#462)
- `CommandResult` is now `#[must_use]` so callers under
  `#![deny(unused_must_use)]` cannot silently discard a refused tmux command
  after dispatch succeeds. (#460)

## 0.4.7 - 2026-12-16

No entries for `libtmux-core`.

## 0.4.6 - 2026-12-16

No entries for `libtmux-core`.

## 0.4.5 - 2026-12-16

### Changed

- `README.md` adds a `**Contents**` navigation bar. (#452)

## 0.4.4 - 2026-12-16

No entries for `libtmux-core`.

## 0.4.3 - 2026-12-15

No entries for `libtmux-core`.

## 0.4.2 - 2026-12-15

No entries for `libtmux-core`.

## 0.4.1 - 2026-12-15

### Changed

- `Step::is_marked` and `StepReason::MarkedFold` are marked `#[deprecated]`
  since `0.4.1` ahead of removal in `0.5.0`. (#444)

## 0.4.0 - 2026-12-15

### Added

- `DisplayLossy` and `DebugUnredacted` returned by `TmuxText::display_lossy`
  and `TmuxText::debug_unredacted` provide zero-allocation lossy `Display`
  (retaining redacted `Debug`) and opt-in escaped byte formatting while keeping
  `TmuxText`'s own `Debug` redacted, alongside `TmuxText::len`,
  `TmuxText::is_empty`, and symmetric `PartialEq` for `String`, `Vec<u8>`,
  `&[u8]`, `Cow<'_, str>`, and `Cow<'_, [u8]>`. (#440)
- `ScopeError::into_error` flattens `ScopeError<T, Error, C>` into `Error`,
  preserving `Error::OperationAndCleanup` when both operation and cleanup fail.
  (#438)
- `TemporaryServerError` and `TemporaryServerErrorKind` live in
  `libtmux-core` with `From<TemporaryServerError>` on `driver::Error`
  (`Error::TemporaryServer`), allowing `?` propagation while preserving
  `Error::kind()`, `std::error::Error::source()`, `retained_directory()`,
  and path-free formatting. (#435)

### Changed

- **Breaking.** `driver::Error` (down from 104 bytes) and `libtmux_core::Error`
  (down from 72 bytes) stay at or below 64 bytes (`CommandSummary` moved behind
  `Arc`, `ListingDecodeError` boxed, and `FormatCodecError` coordinate presence
  packed into a bitmask). `ListingDecodeError` drops `Copy` and `const` on
  `{row, field_name}`, and `CommandSummary::{argument_count,
  public_argument_count, sensitive_argument_count}` drop `const`: call
  `.clone()` instead of copying `ListingDecodeError`, and call those accessors
  at runtime rather than in `const` items. (#435)

### Removed

- **Breaking.** `plan::Planner::Marked` has been removed because it grouped
  operations identically to `Planner::Folding`: pass `Planner::Folding`
  instead. (#438)

## 0.3.1 - 2026-12-15

### Fixed

- `CaptureOptions::needs_wrap_trim` now returns `false` across all supported
  `tmux >= 3.3a` releases, stopping an obsolete `3.2a` workaround that
  stripped printed trailing spaces from `-J` captures. (#433)

## 0.3.0 - 2026-12-14

No entries for `libtmux-core`.

## 0.3.0-alpha.1 - 2026-12-14

### Changed

- `PaneWait` warns when discarded after a successful wait. Check for
  `Arrived` before reading the pane and handle `Dead` or `TimedOut`
  when the marker did not arrive.
- `capabilities.json` names each blocking and Tokio client API by its
  `libtmux` path, such as `libtmux.blocking.Server.run_plan` and
  `libtmux.tokio.control.ControlMode.attach`, in place of the
  `libtmux_blocking.` and `libtmux_tokio.` identifiers of the retired
  packages. Match on the new identifiers if you read the manifest.

### Added

- Use `hook_schemas()` to list tmux 3.8a hooks and
  `OptionSchema::is_hook()` to recognise one option. The catalogue
  also accepts `failed-key` for `remain-on-exit`. (#392)

### Fixed

- Session names and buffer paths keep every hash sign before a
  bracket, as in `task#[2]`. (#418)
- Built-in pane listings now request `pane_current_command` last. On
  tmux 3.7 and later a slow command lookup could cut off the rest of
  the row. Custom projections keep their requested field order. (#411)
- When a listing cannot be decoded, the error identifies the row,
  format name and byte offset when available. It omits the row's
  contents. (#394)

## 0.2.0 - 2026-12-06

No entries for `libtmux-core`.

## 0.2.0-alpha.2 - 2026-12-06

### Added

- `Error::CollectionInterrupted` preserves both the cancellation or deadline
  and the output collection error when they occur together. A verified
  creation receipt remains available to callers.
  ([#260](https://github.com/libtmux/libtmux-rs/pull/260))

## 0.2.0-alpha.1 - 2026-11-29

### Added

- `libtmux-core` describes tmux requests, filters saved snapshots and records
  plans without performing I/O or choosing a runtime. Both native clients
  accept its byte-preserving values, IDs and pane keys.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))
- `CreationReceipt` identifies the objects tmux acknowledged creating.
  Errors retain that receipt after a later failure, so callers can inspect
  or clean up those objects before deciding whether to retry.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))
