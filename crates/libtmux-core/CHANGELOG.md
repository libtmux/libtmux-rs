# Changelog

Notable changes to `libtmux-core`.

## Unreleased

### Changed

- **Breaking.** Read `CapabilityDefinition`, `WorkaroundDefinition`,
  `CapabilityStatus` and `WorkaroundStatus` through accessors such as
  `id()` and `support()`. Obtain definitions and statuses from the
  registry and the daemon report. The documentation manifest carries the
  error names, API paths and command flags. (#251)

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
