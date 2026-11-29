//! Examples of command failures and verified creation receipts.
//!
//! # Command results and errors
//!
//!
//! ```
//! use libtmux_tokio::{Error, ServerConfigurationErrorKind};
//!
//! // A socket name and a socket path are two ways to say the same thing, and
//! // tmux has no rule for which wins, so the builder refuses rather than picks.
//! let failure = libtmux_tokio::Server::builder()
//!     .socket_name("named")
//!     .socket_path("/tmp/libtmux-rs-dev/explicit")
//!     .build()
//!     .expect_err("two socket selectors");
//!
//! assert!(matches!(
//!     failure,
//!     Error::InvalidServerConfiguration {
//!         kind: ServerConfigurationErrorKind::ConflictingSocketSelectors,
//!         ..
//!     },
//! ));
//!
//! // The rejected bytes are not carried in the error, so logging it cannot
//! // disclose a path.
//! assert!(!failure.to_string().contains("/tmp/"));
//! ```
//!
//!
//! ```
//! use libtmux_tokio::{Error, ServerGoneKind};
//!
//! fn advise(error: &Error) -> &'static str {
//!     match error {
//!         Error::ServerGone { kind, .. } => match kind {
//!             ServerGoneKind::NotRunning => "start one",
//!             ServerGoneKind::Unreachable => "check the socket path",
//!             ServerGoneKind::Lost | ServerGoneKind::Stopped => "it went away mid-command",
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
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! use libtmux_tokio::ErrorKind;
//!
//! let guard = libtmux_tokio::test::TestServer::new().await?;
//! let doomed = guard.session("doomed").await?;
//! let mut stale = doomed.clone();
//! guard.server().new_session("survivor").await?;
//! doomed.kill().await?;
//!
//! // A handle outliving its object is the normal way this fails, so
//! // `is_object_gone` is the branch most callers write.
//! let failure = stale.rename("renamed").await.expect_err("the session is gone");
//! assert!(failure.is_object_gone());
//! assert_eq!(failure.kind(), ErrorKind::ObjectGone);
//!
//! guard.shutdown().await?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! use libtmux_tokio::ObjectKind;
//!
//! // Carried by `Error::ObjectGone` so a caller can say what disappeared
//! // without parsing the message.
//! assert_eq!(ObjectKind::Pane.to_string(), "pane");
//! ```
//!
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
//!     .expect_err("two socket selectors");
//! assert_eq!(locate(&other), None);
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! # let guard = libtmux_tokio::test::TestServer::new().await?;
//! # let server = guard.server();
//! use libtmux_tokio::ErrorKind;
//!
//! // The shape this exists for: use it if it is there, make it if not.
//! let session = match server.session("work").await? {
//!     Some(session) => session,
//!     None => {
//!         let receipt = server.new_session("work").await?;
//!         server.inspect_session(&receipt).await?
//!     }
//! };
//!
//! // And when an operation races something else removing it. The handle
//! // is cloned because killing consumes one, which is how the crate
//! // stops you from using a window you just destroyed.
//! let window = session.new_window("doomed").await?;
//! let mut stale = window.clone();
//! window.kill().await?;
//!
//! let error = stale.rename("gone").await.expect_err("the window was killed");
//! assert_eq!(error.kind(), ErrorKind::ObjectGone);
//! assert!(error.is_object_gone());
//! # guard.shutdown().await?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! use libtmux_tokio::ScopeError;
//!
//! let guard = libtmux_tokio::test::TestServer::new().await?;
//! let outcome = guard.server().with_session("work", async |_session| {
//!     Err::<(), _>("operation failed")
//! }).await;
//! assert!(matches!(outcome, Err(ScopeError::Operation("operation failed"))));
//! guard.shutdown().await?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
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
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! use libtmux_tokio::Command;
//!
//! let guard = libtmux_tokio::test::TestServer::new().await?;
//! guard.server().new_session("work").await?;
//!
//! let result = guard
//!     .server()
//!     .cmd(Command::new("list-sessions").arg("-F").arg("#{session_name}"))
//!     .await?;
//!
//! // The exact bytes tmux emitted are kept until a caller asks for text, because
//! // a session name need not be UTF-8.
//! assert_eq!(result.stdout(), b"work\n");
//! assert_eq!(result.stdout_utf8()?, "work\n");
//!
//! guard.shutdown().await?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-id.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! assert!(result.request_id() > 0);
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-command.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! assert_eq!(result.command().to_string(), r#""list-sessions""#);
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-stdout.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! let _: &[u8] = result.stdout();
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-stderr.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! let _: &[u8] = result.stderr();
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-streams.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! let (_stdout, _stderr) = result.into_streams();
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-stdout-utf8.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! let _text = result.stdout_utf8()?;
//! server.shutdown().await?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-stderr-utf8.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! let _text = result.stderr_utf8()?;
//! server.shutdown().await?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-stdout-lossy.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! let _text = result.stdout_lossy();
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-stderr-lossy.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! let _text = result.stderr_lossy();
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-success.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! let _success = result.success();
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-code.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! assert!(result.exit_code().is_some());
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
//!
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
//! # runtime.block_on(async {
//! let server = libtmux_tokio::Server::builder().socket_path("/tmp/libtmux-rs-test/result-signal.sock").build()?;
//! let result = server.cmd(libtmux_tokio::Command::new("list-sessions")).await?;
//! assert!(result.signal().is_none());
//! server.shutdown().await?;
//! # Ok::<(), libtmux_tokio::Error>(())
//! # })?;
//! # Ok(())
//! # }
//! ```
