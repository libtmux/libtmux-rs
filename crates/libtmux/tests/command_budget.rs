//! What the hierarchy costs, counted rather than asserted in prose.

#![cfg(all(feature = "test-support", feature = "tracing"))]
// Helpers outside a test function are not covered by clippy.toml's
// in-test exemptions, and these files have them.
#![expect(
    clippy::expect_used,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

#[path = "support/versions.rs"]
mod versions;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use libtmux::tokio::test::TestServer;
use libtmux::tokio::{NewWindowOptions, SplitDirection, SplitOptions};
use tracing::subscriber::Subscriber;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};
use tracing_subscriber::registry::LookupSpan;

/// Counts the tmux commands the crate issues.
///
/// The crate reports one event per command it runs, so this is what tmux
/// actually saw -- not a model of it that could drift.
#[derive(Clone, Default)]
struct CommandCounter {
    subcommands: Arc<Mutex<BTreeMap<String, usize>>>,
}

struct Subcommand(String);

impl CommandCounter {
    fn commands(&self) -> usize {
        self.subcommands
            .lock()
            .expect("counter lock")
            .values()
            .sum()
    }

    fn reset(&self) {
        self.subcommands.lock().expect("counter lock").clear();
    }

    fn by_subcommand(&self) -> BTreeMap<String, usize> {
        self.subcommands.lock().expect("counter lock").clone()
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for CommandCounter {
    fn on_new_span(
        &self,
        attributes: &tracing::span::Attributes<'_>,
        id: &tracing::Id,
        context: Context<'_, S>,
    ) {
        struct Name(Option<String>);
        impl tracing::field::Visit for Name {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "subcommand" {
                    self.0 = Some(value.to_owned());
                }
            }

            fn record_debug(
                &mut self,
                _field: &tracing::field::Field,
                _value: &dyn std::fmt::Debug,
            ) {
            }
        }
        let mut name = Name(None);
        attributes.record(&mut name);
        if let Some(name) = name.0 {
            context
                .span(id)
                .expect("new span")
                .extensions_mut()
                .insert(Subcommand(name));
        }
    }

    fn on_event(&self, event: &tracing::Event<'_>, context: Context<'_, S>) {
        struct Message<'a>(&'a mut bool);

        impl tracing::field::Visit for Message<'_> {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" && format!("{value:?}").contains("requested") {
                    *self.0 = true;
                }
            }
        }

        let mut requested = false;
        event.record(&mut Message(&mut requested));
        if requested {
            let name = context
                .event_scope(event)
                .and_then(|mut scope| {
                    scope.find_map(|span| {
                        span.extensions()
                            .get::<Subcommand>()
                            .map(|name| name.0.clone())
                    })
                })
                .unwrap_or_else(|| "unscoped".to_owned());
            *self
                .subcommands
                .lock()
                .expect("counter lock")
                .entry(name)
                .or_default() += 1;
        }
    }
}

/// Add `sessions` sessions of `windows` windows, each holding two panes.
async fn populate(server: &libtmux::tokio::Server, prefix: &str, sessions: usize, windows: usize) {
    for session in 0..sessions {
        let receipt = server
            .new_session(format!("{prefix}-{session}").as_str())
            .await
            .expect("session");
        let session = server
            .inspect_session(&receipt)
            .await
            .expect("inspect created session");

        for window in 0..windows {
            let created = session
                .new_window(
                    NewWindowOptions::new(format!("window-{window}").as_str()).command("sleep 300"),
                )
                .await
                .expect("window");
            created
                .split(SplitOptions::new(SplitDirection::Below).command("sleep 300"))
                .await
                .expect("pane");
        }
    }
}

#[tokio::test]
async fn the_hierarchy_costs_the_same_however_large_it_is() {
    let counter = CommandCounter::default();
    let subscriber = tracing_subscriber::registry().with(counter.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let guard = TestServer::builder().start().await.expect("tmux starts");
    let server = guard.server();

    // One session, one window: the smallest hierarchy there is.
    populate(server, "small", 1, 1).await;
    counter.reset();
    let small = server.hierarchy().await.expect("hierarchy");
    let small_commands = counter.commands();
    let small_sources = counter.by_subcommand();

    // Sixteen times the objects.
    populate(server, "large", 3, 5).await;
    counter.reset();
    let large = server.hierarchy().await.expect("hierarchy");
    let large_commands = counter.commands();
    let large_sources = counter.by_subcommand();

    assert!(large.len() > small.len(), "the second hierarchy is larger");
    assert!(
        large.iter().map(|tree| tree.windows.len()).sum::<usize>() > 10,
        "and larger by enough for a per-object cost to show",
    );

    // One generation probe and three listings, independent of object count.
    assert_eq!(
        small_commands, 4,
        "generation, sessions, windows, and panes; {small_sources:?}"
    );
    assert_eq!(
        small_sources,
        BTreeMap::from([
            ("run-shell".to_owned(), 1),
            ("list-sessions".to_owned(), 1),
            ("list-windows".to_owned(), 1),
            ("list-panes".to_owned(), 1),
        ]),
        "bound listings must not repeat generation discovery"
    );
    assert_eq!(large_sources, small_sources);
    assert_eq!(
        large_commands, small_commands,
        "the cost does not grow with the hierarchy; {large_sources:?}",
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn walking_down_costs_a_command_for_every_step() {
    let counter = CommandCounter::default();
    let subscriber = tracing_subscriber::registry().with(counter.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let guard = TestServer::builder().start().await.expect("tmux starts");
    let server = guard.server();
    populate(server, "walked", 2, 3).await;

    // The same information, gathered the obvious way. This is not a strawman:
    // it is what the traversal API does, and it is the right shape when a
    // caller wants one branch rather than the whole tree.
    counter.reset();
    let sessions = server.sessions().await.expect("sessions");
    let mut windows = 0;
    for session in &sessions {
        for window in session.windows().await.expect("windows") {
            windows += 1;
            let _ = window.panes().await.expect("panes");
        }
    }
    let walked = counter.commands();
    let walked_sources = counter.by_subcommand();

    counter.reset();
    server.hierarchy().await.expect("hierarchy");
    let gathered = counter.commands();

    assert_eq!(
        walked,
        2 + sessions.len() + windows,
        "one generation probe, then listings at each step; {walked_sources:?}",
    );
    assert_eq!(
        walked_sources,
        BTreeMap::from([
            ("run-shell".to_owned(), 1),
            ("list-sessions".to_owned(), 1),
            ("list-windows".to_owned(), sessions.len()),
            ("list-panes".to_owned(), windows),
        ]),
    );
    assert_eq!(gathered, 4);
    assert!(
        walked >= gathered * 3,
        "walking cost {walked} commands where the hierarchy cost {gathered}",
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// What it costs to ask a client what it is attached to.
///
/// Three accessors, one command each. Each used to cost two: a
/// `display-message` for the id, then a listing filtered down to that one id.
/// tmux fills a client's session, that session's current window and that
/// window's active pane into the same format tree, so the whole snapshot comes
/// back in the first round trip and the second was never needed.
#[cfg(feature = "control-mode")]
#[tokio::test]
async fn asking_a_client_what_it_is_attached_to_costs_one_command_each() {
    let counter = CommandCounter::default();
    let subscriber = tracing_subscriber::registry().with(counter.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let guard = TestServer::builder().start().await.expect("tmux starts");
    let Some(guard) = versions::control_fixture(guard).await else {
        return;
    };
    let server = guard.server();
    let session = guard.session("attached").await.expect("session");

    // A control-mode connection is a client, so the server has one to ask.
    let control = libtmux::tokio::control::ControlMode::attach(server, session.id())
        .await
        .expect("a control client");
    // Also warms the version probe, which is a command of its own the first
    // time anything asks for it.
    let client = server
        .clients()
        .await
        .expect("clients")
        .into_iter()
        .next()
        .expect("one client");

    counter.reset();
    let attached = client.attached_session().await.expect("a session");
    let session_commands = counter.commands();

    counter.reset();
    let window = client.attached_window().await.expect("a window");
    let window_commands = counter.commands();

    counter.reset();
    let pane = client.attached_pane().await.expect("a pane");
    let pane_commands = counter.commands();

    // The answer is the point. A cheaper call that returns the wrong object is
    // not cheaper, so the count is asserted next to what came back.
    assert_eq!(attached.expect("a session").id(), session.id());
    assert!(window.is_some(), "the session has a current window");
    assert!(pane.is_some(), "that window has an active pane");

    assert_eq!(
        session_commands, 1,
        "one display-message, no second listing"
    );
    assert_eq!(window_commands, 1, "the same for the window");
    assert_eq!(pane_commands, 1, "and for the pane");

    control.shutdown().await.expect("control shuts down");
    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// What it costs to read a field a pane listing already carries.
///
/// These four arrive with every pane listing, so reading them sends nothing,
/// and each agrees with what `display-message` reports for the same pane: an
/// empty expansion where the read says `Absent`.
#[cfg(feature = "query")]
#[tokio::test]
async fn reading_a_listed_pane_field_costs_no_command() {
    use libtmux::tokio::query::Filterable as _;
    use libtmux::tokio::{Availability, Command, NewSession, Pane, PaneWait};

    let counter = CommandCounter::default();
    let subscriber = tracing_subscriber::registry().with(counter.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let guard = TestServer::builder().start().await.expect("tmux starts");
    // History to scroll back through, then a cursor off the origin, then a
    // reader that prints nothing more, so the cursor holds still.
    let session = guard
        .session(NewSession::new("read").command("seq 1 200; printf abc; exec cat"))
        .await
        .expect("session");
    let mut pane = session.panes().await.expect("panes").remove(0);
    let arrived = pane
        .wait_for_text("abc", std::time::Duration::from_secs(10))
        .await
        .expect("wait");
    assert_eq!(arrived, PaneWait::Arrived);
    let fields = Pane::filter_fields();

    for scrolled in [None, Some(5)] {
        if let Some(lines) = scrolled {
            pane.copy_mode().await.expect("copy mode");
            let scroll = pane
                .cmd(
                    Command::new("send-keys")
                        .arg("-X")
                        .arg("-N")
                        .arg(lines.to_string())
                        .arg("scroll-up"),
                )
                .await
                .expect("scroll");
            assert!(scroll.success(), "{scroll:?}");
        }
        pane.refresh().await.expect("listing");

        counter.reset();
        let cursor_x = pane.get(fields.cursor_x);
        let cursor_y = pane.get(fields.cursor_y);
        let pane_mode = pane.get(fields.pane_mode);
        let scroll_position = pane.get(fields.scroll_position);
        assert_eq!(counter.commands(), 0, "a read sends tmux nothing");

        assert_eq!(cursor_x, Availability::Available(3), "after `abc`");
        if let Some(lines) = scrolled {
            assert!(pane_mode.is_available());
            assert_eq!(scroll_position, Availability::Available(lines));
        } else {
            assert_eq!(pane_mode, Availability::Absent);
            assert_eq!(scroll_position, Availability::Absent);
        }

        let reads = [
            ("#{cursor_x}", cursor_x.available().map(|x| x.to_string())),
            ("#{cursor_y}", cursor_y.available().map(|y| y.to_string())),
            (
                "#{pane_mode}",
                pane_mode
                    .available()
                    .map(|mode| mode.to_string_lossy().into_owned()),
            ),
            (
                "#{scroll_position}",
                scroll_position.available().map(|lines| lines.to_string()),
            ),
        ];
        for (format, read) in reads {
            let asked = pane.format(format).await.expect("display-message");
            assert_eq!(
                asked.to_string_lossy(),
                read.unwrap_or_default(),
                "{format} with scroll {scrolled:?}",
            );
        }
    }

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// A replacing hook write is one invocation, so no drop can land between the
/// clear and the entries and leave the hook empty.
#[tokio::test]
async fn replacing_hooks_clears_and_writes_in_one_command() {
    use libtmux::tokio::{IndexedHooks, ReplaceMode, TmuxText};

    let counter = CommandCounter::default();
    let subscriber = tracing_subscriber::registry().with(counter.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let guard = TestServer::builder().start().await.expect("tmux starts");
    let session = guard
        .session("hooks")
        .await
        .expect("the session is created");
    let mut entries = BTreeMap::new();
    entries.insert(0, TmuxText::from(b"display-message one".to_vec()));
    entries.insert(1, TmuxText::from(b"display-message two".to_vec()));
    let written = IndexedHooks::from(entries);
    // The scope check reads before writing; count only the write.
    session
        .set_hooks("alert-bell", &written, ReplaceMode::Replace)
        .await
        .expect("the hooks are written");

    counter.reset();
    session
        .set_hooks("alert-bell", &written, ReplaceMode::Replace)
        .await
        .expect("the hooks are written");

    assert_eq!(
        counter.commands(),
        1,
        "the clear and both entries travel together",
    );
    let read = session
        .hook("alert-bell")
        .await
        .expect("the hook reads")
        .expect("the hook is set");
    assert_eq!(read.len(), 2);
}
