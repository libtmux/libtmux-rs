//! Scoped acquisition cleans up creations acknowledged before a later failure.

#![cfg(feature = "test-support")]

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use libtmux_tokio::test::{TestServer, retry_until, unique_name};
use libtmux_tokio::{ChannelWait, Error, NewWindow, ScopeError, SplitDirection, SplitPane};

#[derive(Clone, Copy)]
enum Resource {
    Window,
    Pane,
}

impl Resource {
    fn hook(self) -> &'static str {
        match self {
            Self::Window => "after-new-window",
            Self::Pane => "after-split-window",
        }
    }

    fn failed_hook(self) -> &'static str {
        match self {
            Self::Window => "kill-window -t keeper:scoped ; select-pane -t %4294967295",
            Self::Pane => "kill-pane -t keeper:0.1 ; select-pane -t %4294967295",
        }
    }
}

#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared real-tmux assertion helper"
)]
async fn failed_acquisition(resource: Resource, fail_cleanup: bool) {
    let guard = TestServer::new().await.unwrap();
    let server = guard.server();
    let session = guard.session("keeper").await.unwrap();
    let window = session.active_window().await.unwrap().unwrap();
    server
        .set_hook(
            resource.hook(),
            if fail_cleanup {
                resource.failed_hook()
            } else {
                "select-pane -t %4294967295"
            },
        )
        .await
        .unwrap();
    let called = Cell::new(false);
    let result = match resource {
        Resource::Window => {
            session
                .with_window(
                    NewWindow::new("scoped").command("exec sleep 30"),
                    async |_| {
                        called.set(true);
                        Ok::<(), std::convert::Infallible>(())
                    },
                )
                .await
        }
        Resource::Pane => {
            window
                .with_pane(
                    SplitPane::new(SplitDirection::Below).command("exec sleep 30"),
                    async |_| {
                        called.set(true);
                        Ok::<(), std::convert::Infallible>(())
                    },
                )
                .await
        }
    };
    server.unset_hook(resource.hook()).await.unwrap();
    let windows = session.windows().await.unwrap();
    let panes = window.panes().await.unwrap();
    guard.shutdown().await.unwrap();

    assert!(!called.get(), "failed acquisition never calls the body");
    let ScopeError::Creation(error) = result.unwrap_err() else {
        panic!("the acquisition failure is retained");
    };
    let primary = if fail_cleanup {
        let Error::OperationAndCleanup { primary, cleanup } = &error else {
            panic!("creation and cleanup failures must both survive: {error:?}");
        };
        assert!(cleanup.is_object_gone());
        primary.as_ref()
    } else {
        &error
    };
    match resource {
        Resource::Window => assert!(primary.created_window().is_some()),
        Resource::Pane => assert!(primary.created_pane().is_some()),
    }
    assert_eq!(windows.len(), 1, "the acknowledged scoped window is killed");
    assert_eq!(panes.len(), 1, "the acknowledged scoped pane is killed");
}

#[tokio::test]
async fn failed_window_acquisition_cleans_its_receipt() {
    failed_acquisition(Resource::Window, false).await;
}

#[tokio::test]
async fn failed_pane_acquisition_cleans_its_receipt() {
    failed_acquisition(Resource::Pane, false).await;
}

#[tokio::test]
async fn failed_window_acquisition_retains_a_cleanup_failure() {
    failed_acquisition(Resource::Window, true).await;
}

#[tokio::test]
async fn failed_pane_acquisition_retains_a_cleanup_failure() {
    failed_acquisition(Resource::Pane, true).await;
}

#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared real-tmux assertion helper"
)]
async fn dropped_acquisition(resource: Resource) {
    let guard = TestServer::new().await.unwrap();
    let server = guard.server();
    let session = guard.session("keeper").await.unwrap();
    let window = session.active_window().await.unwrap().unwrap();
    let started = unique_name("scope-created");
    let released = unique_name("scope-release");
    server
        .set_hook(
            resource.hook(),
            format!("wait-for -S {started} ; wait-for {released} ; select-pane -t %4294967295"),
        )
        .await
        .unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&called);
    let owner = session.clone();
    let parent = window.clone();
    let task = tokio::spawn(async move {
        match resource {
            Resource::Window => {
                owner
                    .with_window(
                        NewWindow::new("scoped").command("exec sleep 30"),
                        async |_| {
                            observed.store(true, Ordering::Release);
                            Ok::<(), std::convert::Infallible>(())
                        },
                    )
                    .await
            }
            Resource::Pane => {
                parent
                    .with_pane(
                        SplitPane::new(SplitDirection::Below).command("exec sleep 30"),
                        async |_| {
                            observed.store(true, Ordering::Release);
                            Ok::<(), std::convert::Infallible>(())
                        },
                    )
                    .await
            }
        }
    });
    assert_eq!(
        server
            .wait_for_channel(&started, Duration::from_secs(3))
            .await
            .unwrap(),
        ChannelWait::Signalled
    );
    match resource {
        Resource::Window => assert_eq!(session.windows().await.unwrap().len(), 2),
        Resource::Pane => assert_eq!(window.panes().await.unwrap().len(), 2),
    }
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    server.signal_channel(&released).await.unwrap();
    server.unset_hook(resource.hook()).await.unwrap();
    let cleaned = retry_until(Duration::from_secs(2), async || match resource {
        Resource::Window => session
            .windows()
            .await
            .is_ok_and(|windows| windows.len() == 1),
        Resource::Pane => window.panes().await.is_ok_and(|panes| panes.len() == 1),
    })
    .await;
    guard.shutdown().await.unwrap();
    cleaned.expect("the detached acquisition cleans its acknowledged creation");
    assert!(!called.load(Ordering::Acquire));
}

#[tokio::test]
async fn dropped_window_acquisition_cleans_a_later_error_receipt() {
    dropped_acquisition(Resource::Window).await;
}

#[tokio::test]
async fn dropped_pane_acquisition_cleans_a_later_error_receipt() {
    dropped_acquisition(Resource::Pane).await;
}
