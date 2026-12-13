//! A control client can outlive the fixture and the runtime that launched it.

use std::error::Error;
use std::path::Path;
use std::time::{Duration, Instant};

use libtmux::tokio::Server;
use libtmux::tokio::control::PaneOutput;
use libtmux::tokio::test::{TestServer, scaled};
use tokio::runtime::{Builder, Runtime};

use crate::versions;

fn wait_for_removal(directory: &Path) -> std::io::Result<()> {
    let deadline = Instant::now() + scaled(Duration::from_secs(3));
    while directory.try_exists()? {
        assert!(
            Instant::now() < deadline,
            "fixture remains at {}",
            directory.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn check_drop(finish: impl FnOnce(Runtime, TestServer, PaneOutput)) -> Result<(), Box<dyn Error>> {
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let guard = runtime.block_on(TestServer::new())?;
    let Some(guard) = runtime.block_on(versions::control_fixture(guard)) else {
        return Ok(());
    };
    let path = guard
        .socket_path()
        .parent()
        .ok_or("fixture directory")?
        .to_owned();
    let session = runtime.block_on(guard.session("stream"))?;
    let pane = runtime.block_on(session.panes())?.remove(0);
    let output = runtime.block_on(pane.stream_output())?;
    finish(runtime, guard, output);
    wait_for_removal(&path)?;
    Ok(())
}

#[test]
fn the_last_carrier_releases_the_fixture_in_either_drop_order() {
    check_drop(|_runtime, guard, output| {
        drop(output);
        drop(guard);
    })
    .unwrap();
    check_drop(|_runtime, guard, output| {
        drop(guard);
        drop(output);
    })
    .unwrap();
    check_drop(|runtime, guard, output| {
        drop(runtime);
        drop(guard);
        drop(output);
    })
    .unwrap();
}

#[test]
fn an_independent_client_can_hold_the_last_socket_link() {
    for independent_only in [false, true] {
        check_drop(|runtime, guard, output| {
            runtime.block_on(async {
                let other = Server::at(guard.socket_path()).unwrap();
                let pane = other.panes().await.unwrap().remove(0);
                let independent = pane.stream_output().await.unwrap();
                if independent_only {
                    output.shutdown().await.unwrap();
                } else {
                    drop(output);
                }
                drop(guard);
                drop(independent);
            });
        })
        .unwrap();
    }
}

#[test]
fn cancelling_shutdown_still_releases_the_directory() {
    check_drop(|runtime, guard, output| {
        runtime.block_on(async {
            tokio::select! {
                biased;
                result = guard.shutdown() => panic!("shutdown completed on the first poll: {result:?}"),
                () = std::future::ready(()) => {}
            }
            drop(output);
        });
    }).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_waits_for_its_own_carriers() {
    let Some(guard) = versions::control_fixture(TestServer::new().await.unwrap()).await else {
        return;
    };
    let directory = guard.socket_path().parent().unwrap().to_owned();
    let session = guard.session("shutdown").await.unwrap();
    let output = session
        .panes()
        .await
        .unwrap()
        .remove(0)
        .stream_output()
        .await
        .unwrap();
    let server = guard.server().clone();
    let pid = server
        .clients()
        .await
        .unwrap()
        .into_iter()
        .map(|client| client.pid())
        .find(|pid| server.owns_control_client(*pid))
        .expect("stream has a control client");
    guard.shutdown().await.unwrap();
    assert!(!server.owns_control_client(pid));
    assert!(!directory.try_exists().unwrap());
    drop(output);
}

#[cfg(feature = "blocking")]
#[test]
fn a_tokio_client_can_outlive_a_blocking_fixture() {
    let guard = libtmux::blocking::test::TestServer::new().unwrap();
    guard.session("blocking").unwrap();
    let directory = guard.socket_path().parent().unwrap().to_owned();
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let other = Server::at(guard.socket_path()).unwrap();
        if versions::supports_control(&other).await {
            let pane = other.panes().await.unwrap().remove(0);
            let output = pane.stream_output().await.unwrap();
            drop(guard);
            drop(output);
        }
    });
    drop(runtime);
    wait_for_removal(&directory).unwrap();
}

#[cfg(feature = "blocking")]
#[test]
fn a_blocking_client_can_outlive_a_tokio_fixture() {
    check_drop(|runtime, guard, output| {
        runtime.block_on(output.shutdown()).unwrap();
        let other = libtmux::blocking::Server::at(guard.socket_path()).unwrap();
        let pane = other.panes().unwrap().remove(0);
        let stream = pane.stream_output().unwrap();
        drop(guard);
        drop(stream);
    })
    .unwrap();
}
