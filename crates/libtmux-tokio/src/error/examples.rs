//! Examples of command failures and verified creation receipts.
//!
//! # Command results and errors
//!
//! ```
//! use libtmux_tokio::{Error, Server, ServerConfigurationErrorKind};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let failure = Server::builder()
//!     .socket_name("named")
//!     .socket_path("/tmp/libtmux-rs-dev/explicit")
//!     .build()
//!     .err().ok_or("conflicting selectors should fail before I/O")?;
//! assert!(matches!(failure, Error::InvalidServerConfiguration {
//!     kind: ServerConfigurationErrorKind::ConflictingSocketSelectors, ..
//! }));
//! assert!(!failure.to_string().contains("/tmp/"));
//! # Ok(())
//! # }
//! ```
//!
//! ```
//! use libtmux_tokio::{Error, ServerGoneKind};
//!
//! fn advise(error: &Error) -> &'static str {
//!     match error {
//!         Error::ServerGone { kind, .. } => match kind {
//!             ServerGoneKind::NotRunning => "start one",
//!             ServerGoneKind::Unreachable => "check the socket path",
//!             ServerGoneKind::Lost | ServerGoneKind::Stopped => {
//!                 "it went away mid-command"
//!             }
//!             _ => "there is no server",
//!         },
//!         _ => "not a server problem",
//!     }
//! }
//!
//! let absent = Error::ServerGone {
//!     command: "list-sessions",
//!     kind: ServerGoneKind::NotRunning,
//! };
//! assert_eq!(advise(&absent), "start one");
//! ```
//!
//! ```
//! use libtmux_tokio::{Error, ErrorKind, NewSession, Server};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let name = format!("error-survivor-{}", std::process::id());
//! let server = Server::builder().socket_name(name.as_str()).build()?;
//! server.with_session(
//!     NewSession::new(name)
//!         .command("exec sleep 30"),
//!     async |_survivor| {
//!         let mut stale = server.with_session(
//!             NewSession::new(format!("error-doomed-{}", std::process::id()))
//!                 .command("exec sleep 30"),
//!             async |doomed| Ok::<_, Error>(doomed.clone()),
//!         ).await?;
//!         // The inner scope killed the session; this clone still holds its
//!         // snapshot.
//!         let failure = stale
//!             .rename("renamed")
//!             .await
//!             .err()
//!             .ok_or("the scoped session should be gone")?;
//!         assert!(failure.is_object_gone());
//!         assert_eq!(failure.kind(), ErrorKind::ObjectGone);
//!         Ok::<_, Box<dyn std::error::Error>>(())
//!     },
//! ).await?;
//! server.shutdown().await?;
//! # Ok(())
//! # }
//! ```
//!
//! ```
//! use libtmux_tokio::ObjectKind;
//!
//! // Carried by `Error::ObjectGone` so a caller can say what disappeared
//! // without parsing the message.
//! assert_eq!(ObjectKind::Pane.to_string(), "pane");
//! ```
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use libtmux_tokio::Error;
//!
//! // Reached through the one variant that carries it. Both accessors are
//! // optional because tmux does not always give enough to locate the row.
//! fn locate(failure: &Error) -> Option<(&'static str, Option<usize>)> {
//!     match failure {
//!         Error::DecodeListing { list_command, detail, .. } => {
//!             Some((*list_command, detail.row()))
//!         }
//!         _ => None,
//!     }
//! }
//!
//! // The payload is metadata only: no tmux bytes are retained, so logging it
//! // cannot leak a pane's contents.
//! let other = libtmux_tokio::Server::builder()
//!     .socket_name("named")
//!     .socket_path("/tmp/libtmux-rs-dev/explicit")
//!     .build()
//!     .err().ok_or("conflicting selectors should fail before I/O")?;
//! assert_eq!(locate(&other), None);
//! # Ok(())
//! # }
//! ```
//!
//! ```
//! use libtmux_tokio::{ErrorKind, NewSession, Server};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let name = format!("error-window-{}", std::process::id());
//! let server = Server::builder().socket_name(name.as_str()).build()?;
//! server
//!     .with_session(
//!         NewSession::new(name).command("exec sleep 30"),
//!         async |session| {
//!             let window = session.new_window("doomed").await?;
//!             let mut stale = window.clone();
//!             window.kill().await?;
//!             let error = stale
//!                 .rename("gone")
//!                 .await
//!                 .err()
//!                 .ok_or("the window should be gone")?;
//!             assert_eq!(error.kind(), ErrorKind::ObjectGone);
//!             assert!(error.is_object_gone());
//!             Ok::<_, Box<dyn std::error::Error>>(())
//!         },
//!     )
//!     .await?;
//! server.shutdown().await?;
//! # Ok(())
//! # }
//! ```
//!
//! ```
//! use libtmux_tokio::{NewSession, ScopeError, Server};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let name = format!("error-operation-{}", std::process::id());
//! let server = Server::builder().socket_name(name.as_str()).build()?;
//! let outcome = server.with_session(
//!     NewSession::new(name)
//!         .command("exec sleep 30"),
//!     async |_session| Err::<(), _>("operation failed"),
//! ).await;
//! assert!(matches!(outcome, Err(ScopeError::Operation("operation failed"))));
//! server.shutdown().await?;
//! # Ok(())
//! # }
//! ```
//!
//! ```no_run
//! # async fn example(server: &libtmux_tokio::Server) -> Result<(), libtmux_tokio::Error> {
//! // The work is done even when tearing the session down failed, so the
//! // value is worth keeping rather than discarding with the error.
//! let outcome = server
//!     .with_session("build", async |session| {
//!         Ok::<_, libtmux_tokio::Error>(session.id().to_string())
//!     })
//!     .await;
//!
//! let id = match outcome {
//!     Ok(id) => Some(id),
//!     Err(error) => error.into_value(),
//! };
//! # let _ = id;
//! # Ok(())
//! # }
//! ```
//!
//! ```
//! use libtmux_tokio::{Command, NewSession, Server};
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let name = format!("command-result-{}", std::process::id());
//! let server = Server::builder().socket_name(name.as_str()).build()?;
//! server.with_session(
//!     NewSession::new(name)
//!         .command("exec sleep 30"),
//!     async |session| {
//!         let result = server.cmd(
//!             Command::new("display-message").arg("-p")
//!                 .arg("-t").arg(session.id().to_string()).arg("ready"),
//!         ).await?;
//!         if let Some(error) = result.refusal_for("display-message") {
//!             return Err(error.into());
//!         }
//!         assert!(result.request_id() > 0);
//!         assert_eq!(result.command().argument_count(), 4);
//!         assert!(result.success());
//!         assert_eq!(result.exit_code(), Some(0));
//!         assert_eq!(result.signal(), None);
//!
//!         // The buffers stay exact; UTF-8 views are a separate choice.
//!         assert_eq!(result.stdout(), b"ready\n");
//!         assert_eq!(result.stderr(), b"");
//!         assert_eq!(result.stdout_utf8()?, "ready\n");
//!         assert_eq!(result.stderr_utf8()?, "");
//!         assert_eq!(result.stdout_lossy(), "ready\n");
//!         assert_eq!(result.stderr_lossy(), "");
//!         let (stdout, stderr) = result.into_streams();
//!         assert_eq!(stdout, b"ready\n");
//!         assert!(stderr.is_empty());
//!         Ok::<_, Box<dyn std::error::Error>>(())
//!     },
//! ).await?;
//! server.shutdown().await?;
//! # Ok(())
//! # }
//! ```
//!
