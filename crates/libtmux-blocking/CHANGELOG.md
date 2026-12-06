# Changelog

Notable changes to `libtmux-blocking`.

## Unreleased

## 0.2.0 - 2026-12-06

### Fixed

- Reusing a session creation receipt after cleanup reports
  `ErrorKind::ObjectGone`. A replacement session keeps running. (#218)

## 0.2.0-alpha.2 - 2026-12-06

### Fixed

- `ControlEvents::shutdown` waits for the client PID registration and
  persistent slot to be released before confirming a clean shutdown.
- `OperationError::CreationInterrupted` reports the receipt of a cancelled
  or timed-out creation when the supervisor collects the complete record
  within the stdout byte budget.
  ([#216](https://github.com/libtmux/libtmux-rs/issues/216),
  [#260](https://github.com/libtmux/libtmux-rs/pull/260))

## 0.2.0-alpha.1 - 2026-11-29

### Added

- `libtmux-blocking` creates sessions, arranges windows and panes, sends input,
  waits and captures output synchronously. It uses the same requests and
  snapshots as the Tokio client and has no Tokio runtime dependency.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))
- `Server::with_session`, `Session::with_window` and `Window::with_pane` clean
  up the objects they create after success or failure. Their errors preserve
  both the operation and cleanup failures when both occur.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))
- `ControlMode` sends commands, receives subscriptions and streams pane bytes
  through blocking iterators. Streams report missed output and connection
  failures. Enable `control-mode` with tmux 3.7 final or newer and a compatible
  client.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))

### Fixed

- `Pane::wait_for_text` and joined captures on tmux 3.3a could return
  `FramedRead` when the client exited before executing its command. The
  blocking client now holds the control input open until the command finishes.
  ([#189](https://github.com/libtmux/libtmux-rs/issues/189))
