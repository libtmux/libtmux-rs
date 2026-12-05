#![doc = include_str!("../README.md")]
//!
//! ## Query iterators
//!
//! Listings hand back an ordered `Vec<T>` that the caller owns. Borrow it with
//! `.iter()`, use [`Iterator::filter`] for an inline closure, and
//! [`query::QueryIteratorExt::matching`] for a portable expression or a named
//! [`query::Matcher`]. Exact cardinality inspects at most two items.
//!
//! `matching` and `matching_owned` are this trait's own; `exactly_one` and
//! `one_or_none` deliberately overlap with `itertools::Itertools`, which has
//! `exactly_one` and `at_most_one`. The overlap is kept rather than renamed
//! around: the names are the obvious ones, and the shapes differ where it
//! matters. [`query::ExactlyOneError`] is a plain `NoItems`/`MultipleItems`
//! enum that is `Eq` and cheap to match, where itertools' error owns the
//! iterator so it can replay it. With both traits imported a call is
//! ambiguous, which is a compile error naming both candidates rather than a
//! silent choice; universal function call syntax picks one:
//!
//! ```
//! use libtmux_tokio::query::QueryIteratorExt;
//!
//! let values = vec![1];
//! let item = QueryIteratorExt::exactly_one(values.iter());
//! assert_eq!(item, Ok(&1));
//! ```
//!
//! ## Finding what is already there
//!
//! Naming an object is cheaper than listing and scanning for it:
//!
//! ```no_run
//! # async fn walk() -> Result<(), libtmux_tokio::Error> {
//! let server = libtmux_tokio::Server::new()?;
//!
//! // Find one object rather than listing and scanning.
//! if let Some(session) = server.session("work").await? {
//!     if let Some(window) = session.window("editor").await? {
//!         if let Some(pane) = window.active_pane().await? {
//!             pane.send_line("cargo test").await?;
//!         }
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! A listing keeps the reason it failed. A caller that would rather show
//! nothing than an error says so at the call site, where it reads as the
//! choice it is:
//!
//! ```no_run
//! # async fn both(server: &libtmux_tokio::Server) -> Result<(), libtmux_tokio::Error> {
//! let loud = server.sessions().await?;                     // Err on failure
//! let quiet = server.sessions().await.unwrap_or_default(); // empty on failure
//! # let _ = (quiet, loud);
//! # Ok(())
//! # }
//! ```
//!
//! ## Building something and cleaning up
//!
//! Once polled, a scoped operation owns creation and cleanup. Cancellation can
//! let an in-flight creation finish, but an object whose creation yields a
//! handle is killed while the Tokio runtime remains active. Ordinary handle
//! `Drop` is deliberately non-destructive.
//!
//! ```no_run
//! # async fn scoped(server: &libtmux_tokio::Server) -> Result<(), libtmux_tokio::ScopeError<String, libtmux_tokio::Error>> {
//! let id = server
//!     .with_session("throwaway", async |session| {
//!         session.new_window("build").await?;
//!         Ok::<_, libtmux_tokio::Error>(session.id().to_string())
//!     })
//!     .await?;
//! # let _ = id;
//! # Ok(())
//! # }
//! ```
//!
//! [`ScopeError`] distinguishes creation, operation and cleanup failures.
//! When both operation and cleanup fail, it retains both errors without
//! converting the operation's error type. Cleanup errors carry
//! [`Error::AfterEffect`] because creation already succeeded.
//!
//! ## Options carry types
//!
//! The schema, names and values come from [`libtmux_core::options`].
//!
//! tmux reports no type over the command line, so the crate generates the
//! schema from tmux's own table. That matters more than it sounds: `status`
//! holds `"on"` but is a choice, because tmux also accepts `2` through `5`.
//! A typed write is checked against the same table before it is sent;
//! [`OptionValue`] says how reads and writes fit together.
//!
//! ```no_run
//! # async fn options(server: &libtmux_tokio::Server) -> Result<(), libtmux_tokio::Error> {
//! use libtmux_tokio::{OptionValue, option_names};
//!
//! // Names are constants, so a typo does not compile.
//! let mouse = server.typed_global_option(option_names::MOUSE).await?;
//! assert!(matches!(mouse, Some(OptionValue::Flag(_))));
//!
//! // A write takes the type a read returns, and a value outside what the
//! // table declares is refused before tmux sees it.
//! server.set_typed_global_option(option_names::HISTORY_LIMIT, 50_000).await?;
//! # Ok(())
//! # }
//! ```
//!
//! ## A name reaches tmux as text
//!
//! tmux expands a name through its format machinery before it checks it, so
//! `#{session_id}` in a name would become the id and `#(command)` would run
//! `command` in a shell. That holds for a session and window name, a pane
//! title, an option name, and the `-c` start directory alike. tmux is
//! consistent here: whoever can run `tmux new-session` can already run
//! commands, so a name given on a command line is trusted by construction.
//!
//! A library moves that boundary. tmux's caller is a person at a shell; this
//! crate's caller is a program, and the name it passes may have come from an
//! argument, a request field, or a configuration file. So every argument tmux
//! would expand is typed [`TmuxArg`], and every conversion into it escapes:
//! what a caller passes is what tmux stores.
//!
//! ```no_run
//! # async fn names(server: &libtmux_tokio::Server) -> Result<(), libtmux_tokio::Error> {
//! use libtmux_tokio::{NewSession, TmuxArg};
//!
//! // Text is text, whatever is in it.
//! server.new_session("release#1").await?;
//!
//! // Expansion is opt-in, and reads as such. Only for a template the
//! // program itself wrote.
//! server
//!     .new_session(NewSession::new("build").start_directory(
//!         TmuxArg::format("#{pane_current_path}"),
//!     ))
//!     .await?;
//! # Ok(())
//! # }
//! ```
//!
//! Expansion is not the only way the name you asked for is not the name you
//! get. tmux releases through 3.6b rewrite `:` and `.` in a session name to
//! `_`, because a target is split on those, and they do it silently: 3.7
//! refuses such a name outright, and 3.7a keeps it. So `new_session("a:b")`
//! succeeds on every supported release except 3.7. Its receipt identifies the
//! new session even when tmux rewrites its name. [`Server::inspect_session`]
//! reads the stored [`Session::name`], which may differ from
//! it. Compare the two when the name has to round-trip.
//!
//! ## Examples
//!
//! Runnable programs live in `examples/`. `inspect` reports what a server is
//! running and `find` selects panes with a typed expression, both of which
//! only read. `scratch` builds a throwaway session on its own socket and
//! cleans it up, which is the shortest complete tour: a window, a split, keys
//! sent, output waited for rather than slept on, and a scope that kills the
//! session whether the body succeeded or not. `watch` reacts to what a server
//! does over one control-mode connection while driving it down the same one.
//! `matrix` runs one workload six ways, so the cost of each execution mode is
//! visible side by side. `sweep` reaps servers that abandoned fixtures left
//! behind, which is maintenance rather than orchestration.
//!
//! `just examples` runs every one of them against a server it owns and fails
//! if any leaves a socket behind.
//!
//! ## Filtering the hierarchy
//!
//! [`Session`], [`Window`], [`Pane`], and [`Client`] carry generated field
//! handles, so an expression names the same type a listing returns:
//!
//! ```
//! use libtmux_tokio::query::Filterable as _;
//!
//! let fields = libtmux_tokio::Session::filter_fields();
//! let expression = fields.session_name.starts_with("build");
//! let sessions: Vec<libtmux_tokio::Session> = Vec::new();
//! assert_eq!(sessions.iter().count(), 0);
//! # let _ = expression;
//! ```
//!
//! Field types decide which operations exist, so a mismatched comparison is a
//! compile error rather than a predicate that is always false:
//!
//! ```compile_fail
//! use libtmux_tokio::query::Filterable as _;
//!
//! let fields = libtmux_tokio::Session::filter_fields();
//! // `session_name` is text, so it has no integer comparison.
//! let _ = fields.session_name.eq(3_u32);
//! ```
//!
//! ```compile_fail
//! use libtmux_tokio::query::Filterable as _;
//!
//! let fields = libtmux_tokio::Session::filter_fields();
//! // `session_windows` is an integer, so it has no substring operation.
//! let _ = fields.session_windows.contains("3");
//! ```
//!
//! A question about what a session *contains* needs a value that holds its
//! windows. [`Server::hierarchy`] returns one, and [`SessionTree`] and
//! [`WindowTree`] carry relations for it:
//!
//! ```no_run
//! # async fn contained(server: &libtmux_tokio::Server) -> Result<(), libtmux_tokio::Error> {
//! use libtmux_tokio::query::{Filterable as _, QueryIteratorExt as _};
//! use libtmux_tokio::{SessionTree, WindowTree};
//!
//! let sessions = SessionTree::filter_fields();
//! let windows = WindowTree::filter_fields();
//!
//! // The session's own fields sit beside the relation, not behind it.
//! let building = sessions
//!     .session
//!     .session_name
//!     .starts_with("build")
//!     .and(sessions.windows.any(windows.window.window_name.eq("editor")));
//!
//! for branch in server.hierarchy().await?.iter().matching(&building) {
//!     println!("{}", branch.session);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Use `matching_owned` to move selected items out of their collection:
//!
//! ```
//! use libtmux_tokio::query::QueryIteratorExt;
//!
//! let values = vec![1, 2, 3];
//! let selected = values
//!     .into_iter()
//!     .matching_owned(|candidate: &i32| *candidate > 1)
//!     .collect::<Vec<_>>();
//! assert_eq!(selected, [2, 3]);
//! ```
//!
//! `matching` still needs a borrowed iterator; `into_iter()` does not satisfy
//! it:
//!
//! ```compile_fail,E0271
//! use libtmux_tokio::query::QueryIteratorExt;
//!
//! let values = vec![1, 2, 3];
//! let _ = values.into_iter().matching(|candidate: &i32| *candidate > 1);
//! ```
//!
//! Borrowed results cannot outlive their collection:
//!
//! ```compile_fail,E0597
//! use libtmux_tokio::query::QueryIteratorExt;
//!
//! let selected = {
//!     let values = vec![String::from("only")];
//!     values.iter().exactly_one().unwrap()
//! };
//! println!("{selected}");
//! ```
//!
//! Consuming a collection transfers ownership:
//!
//! ```compile_fail,E0382
//! use libtmux_tokio::query::QueryIteratorExt;
//!
//! let values = vec![String::from("only")];
//! let selected = values.into_iter().one_or_none().unwrap();
//! println!("{values:?} {selected:?}");
//! ```
#![cfg_attr(
    feature = "control-mode",
    doc = r#"
## Watch pane output

The `control-mode` feature keeps a tmux client connected to the daemon.
[`Pane::stream_output`] delivers bytes as a pane writes them. If the
subscriber falls behind, it reports [`Error::ControlGap`].
[`Pane::capture`] reads the pane's current grid.

```no_run
# async fn watch(pane: &libtmux_tokio::Pane) -> Result<(), libtmux_tokio::Error> {
let mut output = pane.stream_output().await?;

let read = loop {
    match output.next_chunk().await {
        Some(Ok(bytes)) => println!("{} bytes", bytes.len()),
        Some(Err(error)) => break Err(error),
        None => break Ok(()),
    }
};
libtmux_tokio::Error::after_cleanup(read, output.shutdown().await)
# }
```

Use [`control::ControlMode`] to watch server notifications and send commands
on the same connection. Its [`split`](control::ControlMode::split) method
gives the caller a command sender and an event subscriber.
"#
)]
// docs.rs builds with this cfg set, so every gated item there carries the
// feature that unlocks it. Nightly-only, and a no-op everywhere else.
#![cfg_attr(docsrs, feature(doc_cfg))]
// A link into a feature-gated item resolves only when that feature is on.
// docs.rs and `just docs` build with every feature, where a broken link is an
// error; a partial build -- a dependent's `cargo doc` with the defaults -- can
// never resolve those, so it is not told they are broken.
#![cfg_attr(
    not(all(
        feature = "control-mode",
        feature = "derive",
        feature = "plan",
        feature = "query",
        feature = "schema",
        feature = "serde",
        feature = "test-support",
        feature = "tracing"
    )),
    allow(rustdoc::broken_intra_doc_links)
)]
#![forbid(unsafe_code)]

#[cfg(not(unix))]
compile_error!("libtmux-tokio requires a Unix target with tmux available");

// The derive names this crate `::libtmux_tokio` wherever it expands inside the
// `libtmux-tokio` package; this alias makes that path resolve here as well as in the
// package's tests and doctests.
#[cfg(feature = "derive")]
extern crate self as libtmux_tokio;

mod capabilities;
mod client;
mod command;
#[cfg(feature = "control-mode")]
pub mod control;
mod error;
#[cfg(any(feature = "test-support", all(test, feature = "control-mode")))]
#[path = "test/executable.rs"]
mod executable_fixture;
mod formats;
pub mod hooks;
mod internal;
mod layout;
mod limits;
mod pane;
#[cfg(feature = "plan")]
pub mod plan;
mod private_runtime;
mod program_runtime;
mod program_terminal;
#[cfg(feature = "query")]
pub mod query;
mod server;
mod session;
mod snapshot;
mod target;
mod version;
mod window;

#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub use libtmux_core::layout::__fuzz_layout;

#[cfg(feature = "test-support")]
pub mod test;

pub use capabilities::EngineCapabilities;
pub use client::Client;
pub use command::{Command, CommandChain, CommandResult, CommandSummary};
#[cfg(feature = "control-mode")]
pub use error::ControlModeErrorKind;
pub use error::{
    Error, ErrorKind, IdParseError, ListingDecodeError, ObjectKind, OptionErrorKind, ScopeError,
    ServerConfigurationErrorKind, ServerGoneKind,
};
#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub use formats::__fuzz_format_rows;
pub use formats::TmuxText;
pub use hooks::{IndexedHooks, ReplaceMode, SparseValues};
#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub use internal::environment::__fuzz_environment_listing;
pub use libtmux_core::options::{
    OptionKind, OptionSchema, OptionScope, OptionValue, OptionValueRefusal, names as option_names,
    option_schema,
};
pub use libtmux_core::{
    Availability, ClientSnapshot, PaneProgressState, PaneSnapshot, SessionSnapshot, WindowSnapshot,
};
pub use libtmux_core::{
    CreatedPane, CreatedSession, CreatedWindow, CreationReceipt, NewSession, NewWindow, PaneKey,
    PaneProgram, SessionKey, SplitPane, WindowKey, WindowLinkSnapshot,
};
pub use libtmux_core::{ProgramCompletion, ProgramExit, ProgramRequest};
#[cfg(feature = "control-mode")]
pub use limits::{ControlClientLimits, ControlLimits};
pub use limits::{DispatchLimits, OutputLimits};
pub use pane::{CaptureOptions, CapturedLine, Pane, PaneWait};
#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub use server::__fuzz_parse_key_bindings;
pub use server::program::{Program, ProgramError, ProgramFailure, ProgramRun};
pub use server::{
    AccessMode, AccessRule, ChannelWait, Chooser, KeyBinding, MenuItem, Principal, PrivateServer,
    PromptKind, Server, ServerBuilder, SessionTree, WindowTree,
};
#[cfg(feature = "query")]
pub use server::{SessionTreeFields, WindowTreeFields};
pub use session::{EnvironmentEntry, NewWindowOptions, Session, WindowPlacement};
#[cfg(feature = "query")]
pub use snapshot::{ClientFields, PaneFields, SessionFields, WindowFields};
pub use target::{
    PaneId, PaneTarget, ServerGeneration, ServerIdentity, SessionId, SessionName, SessionNameError,
    SessionTarget, TmuxArg, WindowId, WindowTarget, escape_format,
};
pub use version::{ReleaseSuffix, ReleaseVersion, TmuxVersion, VersionError, since};
pub use window::WindowLink;
pub use window::{
    JoinOptions, Layout, LayoutSpec, PaneDirection, PaneSize, ResizeDirection, Respawn, Rotation,
    SplitDirection, SplitOptions, Window,
};

/// The design notes, compiled.
///
/// `design.md` explains why this crate is shaped as it is, and its Rust blocks
/// had drifted out of the crate they describe: one named an `Error` variant
/// nobody wrote. Compiling them is what keeps a rationale honest about the
/// thing it is rationalising.
///
/// Every block in that file is one, an indented block included: rustdoc reads
/// indentation as a fence and a fence with no language as Rust. A block
/// quoting tmux source or terminal output needs a `text` tag, or the gate
/// reports the crate as one that does not compile.
#[cfg(doctest)]
#[doc = include_str!("../docs/design.md")]
pub struct DesignNotes;

/// The findings catalogue, compiled for the same reason as [`DesignNotes`].
#[cfg(doctest)]
#[doc = include_str!("../docs/findings.md")]
pub struct Findings;

/// Derive a stable typed filter schema for a named struct.
///
/// The generated companion exposes typed field handles through
/// [`query::Filterable::filter_fields`].
///
/// # Examples
///
/// ```
/// use libtmux_tokio::query::{Filterable as _, QueryIteratorExt as _};
///
/// #[derive(libtmux_tokio::Filterable)]
/// #[filterable(target = "task")]
/// struct Task {
///     name: String,
///     done: bool,
/// }
///
/// let values = vec![
///     Task { name: "build".into(), done: false },
///     Task { name: "test".into(), done: true },
/// ];
/// let fields = Task::filter_fields();
/// let expression = fields.name.contains("ui").and(fields.done.eq(false));
/// let selected = values.iter().matching(&expression).collect::<Vec<_>>();
/// assert_eq!(selected.len(), 1);
/// ```
#[cfg(feature = "derive")]
#[doc(inline)]
pub use libtmux_core::Filterable;

#[cfg(all(doctest, feature = "query", feature = "control-mode"))]
#[doc = include_str!("../docs/migration.md")]
pub struct MigrationGuide;

/// Checks that a doctest runs inside the tmux sandbox.
///
/// The canary checks the environment and the default socket inherited by
/// the doctest binary. `scripts/sandbox/check_doctest_sandbox.py` runs it
/// with a broken sandbox to verify each check.
#[cfg(doctest)]
#[doc = include_str!("../tests/sandbox_doctest.md")]
pub struct SandboxCanary;
