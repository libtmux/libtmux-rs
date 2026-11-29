<!-- libtmux-logo -->
<div align="center">
  <picture>
    <source srcset="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.svg" type="image/svg+xml">
    <img src="https://raw.githubusercontent.com/libtmux/libtmux-rs/master/crates/libtmux/assets/logo.png" width="128" height="128" alt="libtmux for Rust">
  </picture>
</div>
<!-- /libtmux-logo -->

<div align="center">

# libtmux-core

[![CI]][actions]
[![libtmux.org](https://img.shields.io/badge/docs-libtmux.org-0b7285)](https://libtmux.org/en/rs/)
[![License]][license] [![MSRV]][rust-1.85]

[CI]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml/badge.svg
[actions]: https://github.com/libtmux/libtmux-rs/actions/workflows/ci.yml
[MSRV]: https://img.shields.io/badge/rustc-1.85+-lightgray.svg
[rust-1.85]: https://blog.rust-lang.org/2025/02/20/Rust-1.85.0/
[License]: https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg
[license]: https://github.com/libtmux/libtmux-rs/blob/master/LICENSE-MIT

`libtmux-core` describes tmux operations and decodes their replies without
performing I/O or choosing an async runtime. Applications normally use a
transport crate; use the core when recording operations or writing a driver.

</div>

The native driver crates are unpublished. From a binary project beside this
checkout, add the core without a runtime dependency:

```console
$ cargo add libtmux-core --path ../libtmux-rs/crates/libtmux-core
```

> Releases are numbered `0.1.N`, and each release increments `N`. The API is
> not settled: any release may change or remove exported identifiers, and the
> changelog marks each break. Pin an exact version to avoid one.

## Describe a session

Names and directories are literal by default. `TmuxArg::format` requests tmux
format expansion. Shell commands and environment assignments keep their exact
operating-system strings and carry a sensitive diagnostic classification.

```rust
use libtmux_core::{NewSession, OperandKind, TmuxArg};

let request = NewSession::new("work#1")
    .window_name("editor")
    .start_directory(TmuxArg::format("#{pane_current_path}"))
    .environment("TOKEN", "private-value")
    .size(120, 40);
let operands = request.operands(NewSession::RECEIPT_FORMAT);
assert_eq!(operands[5].as_os_str(), "work##1");
assert!(operands.iter().any(|arg| arg.kind() == OperandKind::Sensitive));
```

`operands` returns logical values for a transport to encode. `arguments`
produces process argv for a one-shot control client, including `-C`, and
escapes trailing semicolons so a value cannot become a command boundary.

`ordinary_arguments` uses a fresh driver-supplied `CreationNonce` to request a
receipt without `-C`. Only the first complete stamped record is accepted;
prefaced or duplicate-stamped output leaves creation unconfirmed. The
[ordinary receipt contract](docs/ordinary-creation.md) records its provenance
and the daemon trust boundary.

## Keep creation evidence

A creation receipt binds the session, first window and first pane IDs to the
daemon generation and endpoint reported by one action. A successful action
followed by a failed hook, missing `%exit` or late reply retains that evidence
in the error. An ambiguous action frame leaves the requested effect unknown.

The observation and capture decoders return data only from complete, unique
action frames. Hook output and partial capture bytes never become a result.

## Read a saved observation

Both native clients return the same owned snapshots. You can keep one after
its session exits, compare successive listings, or read the original bytes
of a session name without contacting tmux.

```rust
use libtmux_core::{CreationNonce, SessionSnapshot, SnapshotList, TmuxVersion};

let version = TmuxVersion::parse_output(b"tmux 3.4\n")?;
let nonce = CreationNonce::from_bytes([0; 16]);
let listing = SnapshotList::<SessionSnapshot>::new(&version, nonce);
let recording = concat!(
    "libtmux-row:00000000000000000000000000000000:",
    r#"\$0=1795880365=1=1795880365=1795880365=0=work=/tmp=1="#,
    "\n",
);
let rows = listing.decode(Some(0), recording.as_bytes(), 0, false)?;
assert_eq!(rows[0].session_name().as_bytes(), b"work");
# Ok::<(), Box<dyn std::error::Error>>(())
```

[Changelog](CHANGELOG.md)
