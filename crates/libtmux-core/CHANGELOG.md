# Changelog

Notable changes to `libtmux-core`.

## Unreleased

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
