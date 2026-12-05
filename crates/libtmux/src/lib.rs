#![cfg_attr(feature = "blocking", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "blocking"),
    doc = r#"
Shared tmux types with the default blocking client disabled.

Enable `blocking` for `libtmux::blocking::Server` or `tokio` for
`libtmux::tokio::Server`. Describing a session performs no I/O:

```rust
use libtmux::NewSession;

let request = NewSession::new("issue#185").window_name("editor").size(120, 40);
let operands = request.operands(NewSession::RECEIPT_FORMAT);
assert!(operands.iter().any(|arg| arg.as_os_str() == "issue##185"));
```
"#
)]
#![forbid(unsafe_code)]

#[cfg(feature = "derive")]
pub use libtmux_core::Filterable;
pub use libtmux_core::driver::Error;
#[cfg(feature = "plan")]
pub use libtmux_core::plan;
pub use libtmux_core::{
    Availability, ClientSnapshot, Command, CommandChain, CommandKind, CommandSummary, CreatedPane,
    CreatedSession, CreatedWindow, CreationReceipt, Effect, Error as OperationError,
    FormatCodecError, IdParseError, NewSession, NewWindow, ObjectKey, OptionScope, PaneId, PaneKey,
    PaneProgressState, PaneSize, PaneSnapshot, PaneTarget, ReleaseSuffix, ReleaseVersion,
    ServerGeneration, ServerIdentity, SessionId, SessionKey, SessionName, SessionNameError,
    SessionSnapshot, SessionTarget, Snapshot, SnapshotList, SplitDirection, SplitPane, TmuxArg,
    TmuxText, TmuxVersion, VersionError, WindowId, WindowKey, WindowLinkSnapshot, WindowPlacement,
    WindowSnapshot, WindowTarget, escape_format, options, since,
};
#[cfg(feature = "query")]
pub use libtmux_core::{ClientFields, PaneFields, SessionFields, WindowFields, query};

/// Command encoding and reply decoding for transport implementers.
///
/// Inspect a session request's logical arguments before encoding them.
///
/// ```
/// use libtmux::{NewSession, protocol::OperandKind};
///
/// let request = NewSession::new("work").command("exec /bin/sh");
/// let operands = request.operands(NewSession::RECEIPT_FORMAT);
/// assert_eq!(
///     operands.last().map(|operand| operand.kind()),
///     Some(OperandKind::Sensitive),
/// );
/// ```
pub mod protocol {
    #[cfg(any(unix, windows))]
    pub use libtmux_core::argv_operand;
    pub use libtmux_core::{
        Capture, CreationNonce, ObservePane, Operand, OperandKind, OrdinaryGenerationProbe,
        OrdinaryPaneObservation, OrdinaryPaneProbe, OrdinaryVersionProbe, Reply, control,
    };
}

#[cfg(feature = "blocking")]
#[doc(inline)]
pub use libtmux_blocking as blocking;

#[cfg(feature = "tokio")]
#[doc(inline)]
pub use libtmux_tokio as tokio;

/// Retired imports rejected by the facade.
///
/// ```compile_fail,E0432
/// use libtmux::Server;
/// ```
///
/// ```compile_fail,E0432
/// use libtmux::blocking::Runtime;
/// ```
///
/// ```compile_fail,E0432
/// use libtmux::NewSessionOptions;
/// ```
///
/// ```compile_fail,E0432
/// use libtmux::CreationNonce;
/// ```
///
/// ```compile_fail,E0432
/// use libtmux::Reply;
/// ```
#[cfg(doctest)]
mod retired_imports {}

#[cfg(all(doctest, feature = "derive"))]
#[doc = include_str!("../libtmux-macros-README.md")]
mod macros_readme {}
