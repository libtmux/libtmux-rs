//! Window placement across grouped and independent sessions.
#![cfg(feature = "test-support")]
#![expect(
    clippy::unwrap_used,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

use libtmux::blocking::test::TestServer;
use libtmux::blocking::{Command, NewWindowOptions, Session, WindowLink};

fn at(session: &Session, index: i32) -> WindowLink {
    session.window_at(index).unwrap().unwrap().link()
}

fn grouped_session(guard: &TestServer, name: &str, peer: &str) -> (Session, Session) {
    let session = guard.session(name).unwrap();
    let server = guard.server();
    let command = Command::new("new-session")
        .arg("-d")
        .arg("-s")
        .arg(peer)
        .arg("-t")
        .arg(name);
    assert!(server.cmd(command).unwrap().success());
    let peer = server.session(peer).unwrap().unwrap();
    (session, peer)
}

#[test]
fn moving_the_only_window_to_another_index_keeps_its_session() {
    let guard = TestServer::new().unwrap();
    let session = guard.session("reindex").unwrap();
    let window = session.active_window().unwrap().unwrap();
    let mut link = window.link();

    link.move_to(&session, 4).unwrap();
    assert!(session.window_at(window.index()).unwrap().is_none());
    assert_eq!(link.snapshot().index(), 4);

    link.move_to_detached(&session, 7).unwrap();
    assert!(session.window_at(4).unwrap().is_none());
    let selected = session.active_window().unwrap().unwrap();
    assert_eq!(selected.id(), window.id());
    assert_eq!(selected.index(), 7);
    assert_eq!(link.snapshot().session(), session.id());
    guard.shutdown().unwrap();
}

#[test]
fn grouped_placement_changes_shared_windows_and_preserves_independent_links() {
    let guard = TestServer::new().unwrap();
    let (work, work_peer) = grouped_session(&guard, "work", "work-peer");
    let (review, review_peer) = grouped_session(&guard, "review", "review-peer");
    let selected = review.active_window().unwrap().unwrap();
    let build = work
        .new_window(NewWindowOptions::new("build").index(2))
        .unwrap();
    let pane = build.active_pane().unwrap().unwrap();
    assert_eq!(at(&work_peer, 2).window().id(), build.id());

    build.link_to_detached(&review, Some(7)).unwrap();
    assert_eq!(at(&review_peer, 7).window().id(), build.id());
    build.link().unlink().unwrap();
    assert!(work.window_at(2).unwrap().is_none());
    assert!(work_peer.window_at(2).unwrap().is_none());
    assert_eq!(at(&review, 7).window().id(), build.id());

    build.link_to_detached(&work, Some(2)).unwrap();
    let mut link = at(&work, 2);
    link.move_to_detached(&review, 8).unwrap();
    assert!(work.window_at(2).unwrap().is_none());
    assert!(work_peer.window_at(2).unwrap().is_none());
    assert_eq!(link.snapshot().session(), review.id());
    assert_eq!(link.snapshot().index(), 8);
    assert_eq!(at(&review_peer, 8).window().id(), build.id());
    assert_eq!(review.active_window().unwrap().unwrap().id(), selected.id());

    let independent = at(&review, 7);
    assert_eq!(independent.window().id(), build.id());
    assert_eq!(
        independent.window().active_pane().unwrap().unwrap().key(),
        pane.key()
    );
    guard.shutdown().unwrap();
}
