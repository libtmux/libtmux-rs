#![cfg_attr(feature = "blocking", doc = include_str!("../README.md"))]
#![cfg_attr(
    all(feature = "blocking", feature = "tokio", feature = "control-mode"),
    doc = include_str!("../docs/pane-output.md")
)]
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
#![cfg_attr(
    all(feature = "tokio", not(feature = "blocking")),
    doc = "
## Choose a server method

Use [`tokio::Server::new_session_handle`] to keep a session running or
[`tokio::Server::with_session`] to clean it up after a callback. To save
the receipt before the next await, call [`tokio::Server::new_session`]
and then [`tokio::Server::inspect_session`]. Cancelling the combined
operation can leave a session running without a returned receipt.
If creation succeeded and the read returned an error, pass the receipt
from [`Error::creation_receipt`] to [`tokio::Server::inspect_session`] or
[`tokio::Server::kill_created_session`].

[`tokio::Server::windows`] lists each window once. [`tokio::Server::window_links`]
lists each placement. Use [`tokio::Server::unique_panes`] to send input once
per pane. [`tokio::Server::panes`] repeats panes for each link.
After a raw command, check [`CommandResult::success`] or
[`CommandResult::refusal_for`] even when dispatch succeeded.
Names and subscription values are [`TmuxText`] values without `Display`: print
with [`TmuxText::display_lossy`], compare UTF-8 literals with `== \"...\"`,
validate UTF-8 with [`TmuxText::as_str`], or read raw bytes with
[`TmuxText::as_bytes`].
"
)]
// docs.rs builds with this cfg set, so every gated item there carries the
// feature that unlocks it. Nightly-only, and a no-op everywhere else.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

// The derive names this crate `::libtmux` wherever it expands inside the
// `libtmux` package; this alias makes that path resolve here as well as in
// the package's tests and doctests.
#[cfg(feature = "derive")]
extern crate self as libtmux;

#[cfg(feature = "derive")]
#[doc(inline)]
pub use libtmux_core::FacadeFilterable as Filterable;
pub use libtmux_core::driver::{
    CommandResult, ControlModeErrorKind, Error, ErrorKind, ListingDecodeError, ObjectKind,
    OptionErrorKind, ScopeError, ServerConfigurationErrorKind, ServerGoneKind,
};
#[cfg(feature = "plan")]
pub use libtmux_core::plan;
pub use libtmux_core::{
    Availability, ClientSnapshot, Command, CommandChain, CommandKind, CommandSummary, CreatedPane,
    CreatedSession, CreatedWindow, CreationReceipt, DebugUnredacted, DisplayLossy, Effect,
    Error as OperationError, FormatCodecError, IdParseError, NewSession, NewWindow, ObjectKey,
    OptionScope, PaneId, PaneKey, PaneProgram, PaneProgressState, PaneSize, PaneSnapshot,
    PaneTarget, ReleaseSuffix, ReleaseVersion, ServerGeneration, ServerIdentity, SessionId,
    SessionKey, SessionName, SessionNameError, SessionOutcome, SessionSnapshot, SessionTarget,
    Snapshot, SnapshotList, SplitDirection, SplitPane, TemporaryServerError,
    TemporaryServerErrorKind, TmuxArg, TmuxText, TmuxVersion, VersionError, WindowId, WindowKey,
    WindowLinkSnapshot, WindowPlacement, WindowSnapshot, WindowTarget, escape_format, options,
    since,
};
pub use libtmux_core::{
    CapabilityDefinition, CapabilityHandling, CapabilityStatus, CapabilitySupport,
    DaemonCapabilities, WorkaroundDefinition, WorkaroundStatus,
};
pub use libtmux_core::{
    CaptureOptions, CapturedLine, ChannelWait, ControlClientLimits, ControlLimits, DispatchLimits,
    EngineCapabilities, EnvironmentEntry, IndexedHooks, JoinOptions, LayoutSpec, OutputLimits,
    PaneDirection, PaneExit, PaneWait, ProgramOutput, ProgramOutputLimits, ProgramReport,
    ProgramStop, ReplaceMode, ResizeDirection, Respawn, Rotation, SparseValues,
};

/// The native blocking client's server handle, also at [`blocking::Server`].
///
/// Absent when the `blocking` feature is off. Enabling `tokio` adds
/// `libtmux::tokio::Server` beside it and leaves this one blocking.
#[cfg(feature = "blocking")]
pub use blocking::Server;

#[cfg(all(test, any(feature = "blocking", feature = "tokio")))]
#[path = "../tests/support/fixture.rs"]
mod fixture;

#[cfg(any(feature = "blocking", feature = "tokio"))]
mod config;
#[cfg(any(feature = "blocking", feature = "tokio"))]
mod owned_socket;
#[cfg(any(feature = "blocking", feature = "tokio"))]
pub use config::ServerConfig;
#[cfg(all(feature = "control-mode", any(feature = "blocking", feature = "tokio")))]
mod control_executable;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod fixture_cleanup;
#[cfg(feature = "query")]
pub use libtmux_core::{ClientFields, PaneFields, SessionFields, WindowFields, query};

/// Command encoding and reply decoding for transport implementers.
///
/// Encode a literal operand before passing it to the tmux executable:
///
/// ```
/// use libtmux::protocol::argv_operand;
/// use std::ffi::OsStr;
///
/// assert_eq!(argv_operand(OsStr::new("done;")), OsStr::new(r"done\;"));
/// ```
pub mod protocol {
    pub use libtmux_core::{
        Capture, CreationNonce, ObservePane, Operand, OperandKind, OrdinaryGenerationProbe,
        OrdinaryPaneObservation, OrdinaryPaneProbe, OrdinaryVersionProbe, Reply, argv_operand,
        control,
    };
}

#[cfg(feature = "blocking")]
pub mod blocking;

#[cfg(feature = "tokio")]
pub mod tokio;

/// Retired imports rejected by the facade.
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

/// Both clients require handling the successful wait's outcome.
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// use libtmux::{Error, blocking::Pane};
/// use std::time::Duration;
///
/// fn wait(pane: &Pane) -> Result<(), Error> {
///     pane.wait_for_text("ready", Duration::from_secs(1))?;
///     Ok(())
/// }
/// ```
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// use libtmux::{Error, tokio::Pane};
/// use std::time::Duration;
///
/// async fn wait(pane: &Pane) -> Result<(), Error> {
///     pane.wait_for_text("ready", Duration::from_secs(1)).await?;
///     Ok(())
/// }
/// ```
///
/// ```no_run
/// #![deny(unused_must_use)]
/// use libtmux::{Error, PaneWait, blocking, tokio};
/// use std::time::Duration;
///
/// fn blocking_ready(pane: &blocking::Pane) -> Result<bool, Error> {
///     Ok(pane.wait_for_text("ready", Duration::from_secs(1))? == PaneWait::Arrived)
/// }
///
/// async fn tokio_ready(pane: &tokio::Pane) -> Result<bool, Error> {
///     Ok(pane.wait_for_text("ready", Duration::from_secs(1)).await? == PaneWait::Arrived)
/// }
/// ```
#[cfg(all(doctest, feature = "blocking", feature = "tokio"))]
mod pane_wait_outcomes {}

/// Without the `blocking` feature the root has no `Server`, so a Tokio-only
/// build cannot pick the blocking client by accident.
#[cfg(all(doctest, not(feature = "blocking")))]
#[doc = "```compile_fail,E0432\nuse libtmux::Server;\n```"]
mod no_blocking_root {}

#[cfg(all(doctest, feature = "derive"))]
#[doc = include_str!("../libtmux-macros-README.md")]
mod macros_readme {}

/// A raw tmux refusal is still a successful dispatch.
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// use libtmux::{Command, Error, blocking::Server};
/// fn dispatch(server: &Server) -> Result<(), Error> {
///     server.cmd(Command::new("has-session"))?;
///     Ok(())
/// }
/// ```
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// use libtmux::{Command, Error, tokio::Server};
/// async fn dispatch(server: &Server) -> Result<(), Error> {
///     server.cmd(Command::new("has-session")).await?;
///     Ok(())
/// }
/// ```
///
/// ```no_run
/// #![deny(unused_must_use)]
/// use libtmux::{Command, Error, blocking, tokio};
/// fn dispatch(server: &blocking::Server) -> Result<bool, Error> {
///     Ok(server.cmd(Command::new("has-session"))?.success())
/// }
/// async fn async_dispatch(server: &tokio::Server) -> Result<bool, Error> {
///     Ok(server.cmd(Command::new("has-session")).await?.success())
/// }
/// ```
#[cfg(all(doctest, feature = "blocking", feature = "tokio"))]
mod command_outcomes {}
