# Changelog

Notable changes to `libtmux-tokio`.

For earlier releases of the async client, see the
[`libtmux` changelog](https://github.com/libtmux/libtmux-rs/blob/libtmux%40v0.1.2/crates/libtmux/CHANGELOG.md).

## Unreleased

### Changed

- **Breaking.** `Server::daemon_version` returns `ServerGone` for an
  ordinary socket without a daemon. Use `Server::capabilities` to read
  the executable version before starting a session. (#220)

## 0.2.0-alpha.1 - 2026-11-29

### Added

- `libtmux-tokio` provides the asynchronous client previously exported by
  `libtmux`. Use it directly for Tokio applications, or through
  `libtmux::tokio` when combining both native clients.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))
- `Server::new_session` returns a creation receipt shared with the blocking
  client. Pass the receipt to `Server::inspect_session` for a live handle
  or to `Server::kill_created_session` for cleanup. Either client can capture
  using the pane key in the receipt.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))
- `WindowLink` identifies a window's placement in a session. Obtain it with
  `window.link()` to select, move or swap that placement. Other links still
  refer to the same window.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))
