//! Scoped operations retain the caller's error when cleanup also fails.

use std::rc::Rc;

use libtmux::tokio::test::TestServer;
use libtmux::tokio::{
    Error, ErrorKind, NewWindowOptions, ScopeError, SplitDirection, SplitOptions,
};

#[derive(Debug)]
struct OperationFailure(Rc<()>);

#[tokio::test]
async fn cleanup_failure_retains_the_owned_operation_error() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let witness = Rc::new(());
    let result = guard
        .server()
        .try_with_session("scope-errors", async |session| {
            session.clone().kill().await.expect("session is killed");
            Err::<(), _>(OperationFailure(Rc::clone(&witness)))
        })
        .await;
    guard.shutdown().await.expect("tmux fixture shuts down");
    assert_eq!(
        Rc::strong_count(&witness),
        2,
        "the result must retain the original operation error after cleanup fails"
    );
    assert!(format!("{result:?}").contains("OperationAndCleanup"));
    assert_combined(result.expect_err("operation and cleanup fail"), &witness);
    assert_eq!(Rc::strong_count(&witness), 1);
}

#[expect(clippy::panic, reason = "test assertion helper")]
fn assert_combined(error: ScopeError<(), OperationFailure>, witness: &Rc<()>) {
    let ScopeError::OperationAndCleanup { operation, cleanup } = error else {
        panic!("both errors must be preserved");
    };
    assert!(Rc::ptr_eq(&operation.0, witness));
    assert_eq!(cleanup.kind(), ErrorKind::PartialEffect);
    assert!(matches!(cleanup, Error::AfterEffect { source, .. } if source.is_object_gone()));
}

#[tokio::test]
async fn window_and_pane_scopes_preserve_both_errors() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let session = guard.session("scopes").await.expect("session");
    let witness = Rc::new(());
    let error = session
        .try_with_window(
            NewWindowOptions::new("temporary").command("sleep 300"),
            async |window| {
                window.clone().kill().await.expect("window is killed");
                Err::<(), _>(OperationFailure(Rc::clone(&witness)))
            },
        )
        .await
        .expect_err("operation and cleanup fail");
    assert_combined(error, &witness);

    let window = session
        .active_window()
        .await
        .expect("window lookup")
        .expect("window");
    let error = window
        .try_with_pane(
            SplitOptions::new(SplitDirection::Below).command("sleep 300"),
            async |pane| {
                pane.clone().kill().await.expect("pane is killed");
                Err::<(), _>(OperationFailure(Rc::clone(&witness)))
            },
        )
        .await
        .expect_err("operation and cleanup fail");
    assert_combined(error, &witness);
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn creation_failure_does_not_run_the_operation_or_adopt_an_existing_session() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let original = guard.session("existing").await.expect("session");
    let called = std::cell::Cell::new(false);
    let error = guard
        .server()
        .try_with_session("existing", async |_session| {
            called.set(true);
            Ok::<(), OperationFailure>(())
        })
        .await
        .expect_err("the existing session cannot be created twice");
    assert!(matches!(error, ScopeError::Creation(_)));
    assert!(!called.get());
    assert_eq!(
        guard.server().sessions().await.expect("sessions"),
        [original]
    );
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn cleanup_failure_after_success_retains_the_computed_value() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let error = guard
        .server()
        .try_with_session("cleanup", async |session| {
            session.clone().kill().await.expect("session is killed");
            // A value the caller could not recompute after the fact, so
            // retaining it is the difference this test exists to check.
            Ok::<u32, OperationFailure>(42)
        })
        .await
        .expect_err("cleanup fails");
    let ScopeError::Cleanup { value, cleanup } = error else {
        panic!("cleanup failed after the operation succeeded");
    };
    assert_eq!(value, 42, "the operation's own result must survive");
    assert_eq!(cleanup.kind(), ErrorKind::PartialEffect);
    assert!(matches!(cleanup, Error::AfterEffect { .. }));
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn combined_errors_keep_typed_sources_and_show_operation_details() {
    use std::error::Error as _;

    let guard = TestServer::builder().start().await.expect("tmux starts");
    let error = guard
        .server()
        .try_with_session("visible-cause", async |session| {
            session.clone().kill().await.expect("session is killed");
            Err::<(), _>(std::io::Error::other("operation-secret"))
        })
        .await
        .expect_err("operation and cleanup fail");
    guard.shutdown().await.expect("tmux fixture shuts down");
    // `std::io::Error` is `Debug` and `Display`, so both surface the cause a
    // caller propagating `ScopeError` with `?` would otherwise lose.
    assert!(format!("{error:?}").contains("operation-secret"));
    assert!(format!("{error}").contains("operation-secret"));
    let cleanup_source = error.source().expect("cleanup source");
    assert!(cleanup_source.is::<Error>());
    let ScopeError::OperationAndCleanup { operation, cleanup } = &error else {
        panic!("combined error");
    };
    assert_eq!(operation.to_string(), "operation-secret");
    assert!(std::ptr::eq(
        cleanup_source
            .downcast_ref::<Error>()
            .expect("typed cleanup"),
        cleanup
    ));

    let error: ScopeError<(), _> = ScopeError::Operation(std::io::Error::other("operation-secret"));
    assert!(format!("{error:?} {error}").contains("operation-secret"));
    // `source` still withholds the operation error: its generic type is not
    // required to implement `std::error::Error`, so there is nothing to
    // return even though `Display` can show it.
    assert!(error.source().is_none());
    assert!(
        matches!(error, ScopeError::Operation(operation) if operation.to_string() == "operation-secret")
    );
}

#[tokio::test]
async fn server_scoped_works_end_to_end() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let created_server =
        libtmux::tokio::Server::at(guard.server().socket_path()).expect("server handle");
    let session = created_server
        .scoped(async |server| {
            let receipt = server.new_session("scoped-tokio").await?;
            let session = server.inspect_session(&receipt).await?;
            assert_eq!(session.name(), "scoped-tokio");
            let found = server.session_by_key(session.key()).await?;
            assert_eq!(found, Some(session.clone()));
            Ok(session)
        })
        .await
        .expect("scoped server succeeds");
    // The daemon stays alive; only the scoped client handle shut down.
    assert!(
        guard
            .server()
            .session_by_id(session.id())
            .await
            .expect("lookup")
            .is_some()
    );
    assert_eq!(session.key().id_ref(), session.id());
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn server_try_scoped_preserves_custom_error() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let client = libtmux::tokio::Server::at(guard.server().socket_path()).expect("server handle");
    let error = client
        .try_scoped(async |_server| Err::<(), _>("custom-scoped-error"))
        .await
        .expect_err("operation fails");
    assert!(matches!(
        error,
        ScopeError::Operation("custom-scoped-error")
    ));
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn server_with_env_reports_missing_tmux_var() {
    // Under the test sandbox, TMUX is guaranteed unset.
    let error = libtmux::tokio::Server::with_env(async |_server| Ok(()))
        .await
        .expect_err("TMUX is unset in the sandbox");
    assert!(matches!(
        error,
        Error::InvalidServerConfiguration {
            kind: libtmux::ServerConfigurationErrorKind::NotInsideTmux,
            ..
        }
    ));

    let error = libtmux::tokio::Server::try_with_env(async |_server| Ok::<(), &'static str>(()))
        .await
        .expect_err("TMUX is unset in the sandbox");
    assert!(matches!(
        error,
        ScopeError::Creation(Error::InvalidServerConfiguration {
            kind: libtmux::ServerConfigurationErrorKind::NotInsideTmux,
            ..
        })
    ));
}

#[tokio::test]
async fn receipt_borrow_accessors_match_owned_ids() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let receipt = guard
        .server()
        .new_session("borrow-ids")
        .await
        .expect("new session");
    assert_eq!(receipt.session_id(), &receipt.session());
    assert_eq!(receipt.window_id(), &receipt.window());
    assert_eq!(receipt.pane().id_ref(), &receipt.pane().id());
    guard.shutdown().await.expect("tmux fixture shuts down");
}
