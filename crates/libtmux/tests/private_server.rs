//! The native clients can own a fresh daemon without fixture-only features.

#![cfg(any(feature = "blocking", feature = "tokio"))]
#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt as _;
#[cfg(feature = "tokio")]
use std::time::Duration;

use libtmux::NewSession;

macro_rules! private_servers {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::Server;

        let owned = Server::private()$(.$wait)?.unwrap();
        let unrelated = Server::private()$(.$wait)?.unwrap();
        let working = owned.server().clone();
        let socket_directory = working.socket_path().parent().unwrap().to_owned();
        assert!(socket_directory.is_dir());
        assert_eq!(
            socket_directory.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_ne!(working.socket_path(), unrelated.server().socket_path());
        let first_generation = working.generation()$(.$wait)?.unwrap();
        let other_generation = unrelated.server().generation()$(.$wait)?.unwrap();
        assert_ne!(first_generation.pid(), other_generation.pid());
        assert!(working.sessions()$(.$wait)?.unwrap().is_empty());
        let session = NewSession::new("playground").command("exec cat");
        let playground = working.new_session(session)$(.$wait)?.unwrap();
        unrelated.server().new_session("keeper")$(.$wait)?.unwrap();
        assert!(working.has_session("playground")$(.$wait)?.unwrap());
        assert!(!working.has_session("keeper")$(.$wait)?.unwrap());
        working.kill_created_session(&playground)$(.$wait)?.unwrap();
        assert!(working.sessions()$(.$wait)?.unwrap().is_empty());
        assert_eq!(working.generation()$(.$wait)?.unwrap(), first_generation);
        working.new_session("playground-again")$(.$wait)?.unwrap();

        owned.shutdown()$(.$wait)?.unwrap();
        assert!(!socket_directory.exists());
        #[cfg(target_os = "linux")]
        assert!(!std::path::Path::new(&format!("/proc/{}", first_generation.pid())).exists());
        assert!(working.new_session("must-not-restart")$(.$wait)?.is_err());
        assert!(!socket_directory.exists());
        assert!(unrelated.server().has_session("keeper")$(.$wait)?.unwrap());
        assert_eq!(unrelated.server().generation()$(.$wait)?.unwrap(), other_generation);

        let dropping = unrelated.server().clone();
        let directory = dropping.socket_path().parent().unwrap().to_owned();
        drop(unrelated);
        assert!(!directory.exists(), "Drop left the daemon directory behind");
        #[cfg(target_os = "linux")]
        assert!(!std::path::Path::new(&format!("/proc/{}", other_generation.pid())).exists());
        assert!(dropping.new_session("must-not-restart")$(.$wait)?.is_err());
        assert!(!directory.exists());
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_owns_private_servers_with_default_features() {
    private_servers!(blocking);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_owns_private_servers_without_test_support() {
    private_servers!(tokio.await);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn abandoning_shutdown_still_cleans_the_daemon() {
    let owned = libtmux::tokio::Server::private().await.unwrap();
    let directory = owned.server().socket_path().parent().unwrap().to_owned();
    let task = tokio::spawn(owned.shutdown());
    task.abort();
    let _ = task.await;
    tokio::time::timeout(Duration::from_secs(4), async {
        while directory.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
