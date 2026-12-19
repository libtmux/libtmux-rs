//! Option reads and copies through both clients on a private tmux server.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::process::Command;

use libtmux::TmuxText;
use libtmux::options::{OptionValue, ResolvedOption};

#[expect(
    clippy::expect_used,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]
fn tmux(socket: &Path, arguments: &[&OsStr]) -> Vec<u8> {
    let executable = std::env::var_os("LIBTMUX_TEST_TMUX")
        .filter(|s| !s.as_encoded_bytes().trim_ascii().is_empty())
        .unwrap_or_else(|| OsString::from("tmux"));
    let result = Command::new(executable)
        .arg("-S")
        .arg(socket)
        .args(arguments)
        .output()
        .expect("native tmux runs");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

fn seed(socket: &Path, session: &str, option: &str, bytes: &[u8]) {
    tmux(
        socket,
        &[
            OsStr::new("set-option"),
            OsStr::new("-t"),
            OsStr::new(session),
            OsStr::new("--"),
            OsStr::new(option),
            OsStr::from_bytes(bytes),
        ],
    );
}

fn native_equal(socket: &Path, session: &str, lhs: &str, rhs: &str) -> bool {
    let format = format!("#{{==:#{{{lhs}}},#{{{rhs}}}}}");
    tmux(
        socket,
        &["display-message", "-p", "-t", session, &format].map(OsStr::new),
    ) == b"1\n"
}

macro_rules! empty_overrides {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)?.unwrap();
        let session = fixture.session("palette")$(.$wait)?.unwrap();
        let target = session.id().to_string();

        for name in ["status-left", "@palette"] {
            assert_eq!(session.typed_option(name)$(.$wait)?.unwrap(), None);
            seed(fixture.socket_path(), &target, name, b"");
            assert!(
                session.option_names()$(.$wait)?.unwrap().contains(&name.to_owned()),
                "native tmux lists {name}"
            );
            let empty = OptionValue::from("");
            assert_eq!(session.typed_option(name)$(.$wait)?.unwrap(), Some(empty.clone()), "{name}");
            assert_eq!(session.options()$(.$wait)?.unwrap().get(name), Some(&empty), "{name}");

            session.unset_option(name)$(.$wait)?.unwrap();
            assert_eq!(session.typed_option(name)$(.$wait)?.unwrap(), None);
            assert!(!session.options()$(.$wait)?.unwrap().contains_key(name));
        }

        let empty_slot = "status-format[1]";
        let absent_slot = "status-format[4]";
        let filled_slot = "status-format[8]";
        let filled_value = b"status-\xff \\377\n";
        seed(fixture.socket_path(), &target, empty_slot, b"");
        seed(fixture.socket_path(), &target, filled_slot, filled_value);

        let names = session.option_names()$(.$wait)?.unwrap();
        assert!(names.iter().any(|name| name == empty_slot));
        assert!(!names.iter().any(|name| name == absent_slot));
        assert!(names.iter().any(|name| name == filled_slot));
        assert_eq!(
            session.typed_option(absent_slot)$(.$wait)?.unwrap(),
            None,
            "an absent indexed slot reads as absent"
        );
        assert_eq!(session.typed_option(empty_slot)$(.$wait)?.unwrap(), None);
        assert_eq!(
            session.typed_option(filled_slot)$(.$wait)?.unwrap(),
            Some(TmuxText::from_bytes(filled_value).into()),
        );

        fixture.shutdown()$(.$wait)?.unwrap();
    }}
}

macro_rules! copy_pane_choice {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::{ReleaseSuffix, ReleaseVersion};

        let server = libtmux::$client::test::TestServer::new()$(.$wait)?.unwrap();
        let version = server.server().daemon_version()$(.$wait)?.unwrap();
        if version.has_behavior(&ReleaseVersion::new(3, 8, ReleaseSuffix::FINAL)) {
            let session = server.session("choices")$(.$wait)?.unwrap();
            let pane = session.panes()$(.$wait)?.unwrap().remove(0);
            let key = "remain-on-exit";
            pane.set_option(key, "failed-key")$(.$wait)?.unwrap();
            let choice = pane.typed_option(key)$(.$wait)?.unwrap().unwrap();
            assert_eq!(choice, OptionValue::from("failed-key"));
            pane.set_option(key, "off")$(.$wait)?.unwrap();
            pane.set_typed_option(key, choice.clone())$(.$wait)?.unwrap();
            assert_eq!(pane.typed_option(key)$(.$wait)?.unwrap(), Some(choice));
        }
        server.shutdown()$(.$wait)?.unwrap();
    }}
}

macro_rules! option_bytes {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)?.unwrap();
        let session = fixture.session("palette")$(.$wait)?.unwrap();
        let socket = fixture.socket_path();
        let target = session.id().to_string();

        let octets = b"\xff\x81";
        let literal = br"\377\201";
        seed(socket, &target, "@octets", octets);
        seed(socket, &target, "@equal_octets", octets);
        seed(socket, &target, "@literal", literal);
        assert!(native_equal(socket, &target, "@octets", "@equal_octets"));
        assert!(!native_equal(socket, &target, "@octets", "@literal"));

        for (source, dest, expected) in [
            ("@literal", "@literal_copy", literal.as_slice()),
            ("@octets", "@octets_copy", octets.as_slice()),
        ] {
            let value = session.typed_option(source)$(.$wait)?.unwrap().unwrap();
            assert_eq!(value, TmuxText::from_bytes(expected).into());
            assert_eq!(
                session.effective_option(source)$(.$wait)?.unwrap(),
                Some(ResolvedOption::Local(value.clone()))
            );
            session.set_typed_option(dest, value)$(.$wait)?.unwrap();
            assert!(native_equal(socket, &target, source, dest), "{source} keeps its stored bytes");
        }

        seed(socket, &target, "@observed", literal);
        tmux(
            socket,
            &[
                "set-hook",
                "-t",
                &target,
                "after-show-options",
                "set-option @observed changed",
            ]
            .map(OsStr::new),
        );
        assert_eq!(
            session.typed_option("@observed")$(.$wait)?.unwrap(),
            Some(TmuxText::from_bytes(literal).into()),
        );
        assert_eq!(
            session.typed_option("@observed")$(.$wait)?.unwrap(),
            Some("changed".into()),
        );
        tmux(
            socket,
            &["set-hook", "-u", "-t", &target, "after-show-options"].map(OsStr::new),
        );

        // Use both escape alphabets, quoting, whitespace and a trailing LF.
        let mixed = b" \x1b\"\x81\r$PANE\\$PANE # literal\\033\t\n";
        let name = "@palette$VAR with space*";
        seed(socket, &target, name, mixed);
        let expected = OptionValue::from(TmuxText::from_bytes(mixed));
        assert_eq!(session.typed_option(name)$(.$wait)?.unwrap(), Some(expected.clone()));
        assert_eq!(
            session.effective_option(name)$(.$wait)?.unwrap(),
            Some(ResolvedOption::Local(expected))
        );

        fixture.shutdown()$(.$wait)?.unwrap();
    }}
}

#[cfg(feature = "control-mode")]
macro_rules! copy_routed_option {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)?.unwrap();
        let server = fixture.server();
        let anchor = fixture.session("palette")$(.$wait)?.unwrap();
        if server.daemon_version()$(.$wait)?.unwrap().managed_control_eligible(true) {
            let socket = fixture.socket_path();
            let target = anchor.id().to_string();
            let (sender, events) = libtmux::$client::control::ControlMode::attach(server, anchor.id())$(.$wait)?.unwrap().split();
            let routed = server.over_control_mode(&sender)$(.$wait)?.unwrap();
            let session = routed.session("palette")$(.$wait)?.unwrap().unwrap();
            for expected in [b"price $LIBTMUX_OPTION_PROBE".as_slice(), b"~/current"] {
                seed(socket, &target, "@source", expected);
                let value = session.typed_option("@source")$(.$wait)?.unwrap().unwrap();
                session.set_typed_option("@copy", value)$(.$wait)?.unwrap();
                assert!(native_equal(socket, &target, "@source", "@copy"), "routed option copy changed the literal value");
            }
            events.shutdown()$(.$wait)?.unwrap();
        }
        fixture.shutdown()$(.$wait)?.unwrap();
    }}
}

macro_rules! session_overrides {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::options::names::{HISTORY_LIMIT, MOUSE};
        use libtmux::options::OptionValueRefusal;
        use libtmux::Error;

        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)??;
        let session = fixture.session("overrides")$(.$wait)??;
        fixture.server().set_typed_global_option(MOUSE, true)$(.$wait)??;

        let inherited = Some(ResolvedOption::Inherited(true.into()));
        let local = Some(ResolvedOption::Local(false.into()));
        assert_eq!(session.typed_option(MOUSE)$(.$wait)??, None);
        assert_eq!(session.effective_option(MOUSE)$(.$wait)??, inherited);
        session.set_typed_option(MOUSE, false)$(.$wait)??;
        assert_eq!(session.typed_option(MOUSE)$(.$wait)??, Some(false.into()));
        assert_eq!(session.effective_option(MOUSE)$(.$wait)??, local);
        session.unset_option(MOUSE)$(.$wait)??;
        assert_eq!(session.typed_option(MOUSE)$(.$wait)??, None);
        assert_eq!(session.effective_option(MOUSE)$(.$wait)??, inherited);

        // A refused change must preserve the local override, even when it is false.
        session.set_typed_option(MOUSE, false)$(.$wait)??;
        assert!(matches!(
            session.set_typed_option(MOUSE, 1)$(.$wait)?,
            Err(Error::OptionValueRefused {
                option: MOUSE,
                reason: OptionValueRefusal::WrongKind { .. },
            })
        ));
        assert_eq!(session.effective_option(MOUSE)$(.$wait)??, local);

        session.set_typed_option(HISTORY_LIMIT, 5000)$(.$wait)??;
        assert!(matches!(
            session.set_typed_option(HISTORY_LIMIT, -1)$(.$wait)?,
            Err(Error::OptionValueRefused {
                option: HISTORY_LIMIT,
                reason: OptionValueRefusal::OutOfRange { .. },
            })
        ));
        assert_eq!(session.typed_option(HISTORY_LIMIT)$(.$wait)??, Some(5000.into()));
        fixture.shutdown()$(.$wait)??;
        Ok(())
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_preserves_session_overrides() -> Result<(), Box<dyn std::error::Error>> {
    session_overrides!(blocking)
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_preserves_session_overrides() -> Result<(), Box<dyn std::error::Error>> {
    session_overrides!(tokio.await)
}

macro_rules! palette_restore {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)?.unwrap();
        let session = fixture.session("palette")$(.$wait)?.unwrap();
        let server = fixture.server();
        let target = session.id().to_string();
        let socket = fixture.socket_path();

        server.set_global_option("status-style", "bg=red")$(.$wait)?.unwrap();
        server.set_global_option("status-left", "global status")$(.$wait)?.unwrap();
        server.set_global_option("@empty", "")$(.$wait)?.unwrap();
        seed(socket, &target, "status-left", b"");

        assert_eq!(session.effective_option("@missing")$(.$wait)?.unwrap(), None);
        assert_eq!(
            session.effective_option("@empty")$(.$wait)?.unwrap(),
            Some(ResolvedOption::Inherited("".into()))
        );
        assert_eq!(
            session.effective_option("status-left")$(.$wait)?.unwrap(),
            Some(ResolvedOption::Local("".into()))
        );
        assert_eq!(
            session.effective_option("status-style")$(.$wait)?.unwrap(),
            Some(ResolvedOption::Inherited("bg=red".into()))
        );

        let keys = ["status-style", "status-left"];
        let mut saved = Vec::new();
        for name in keys {
            saved.push((name, session.effective_option(name)$(.$wait)?.unwrap()));
        }
        session.set_typed_option("status-style", "bg=blue")$(.$wait)?.unwrap();
        session.set_typed_option("status-left", "palette")$(.$wait)?.unwrap();
        server.set_global_option("status-style", "bg=green")$(.$wait)?.unwrap();

        for (name, reading) in saved {
            match reading {
                Some(ResolvedOption::Local(value)) => session.set_typed_option(name, value)$(.$wait)?.unwrap(),
                Some(ResolvedOption::Inherited(_)) | None => session.unset_option(name)$(.$wait)?.unwrap(),
            }
        }
        assert_eq!(
            tmux(socket, &["show-options", "-Av", "-t", &target, "status-style"].map(OsStr::new)),
            b"bg=green\n"
        );
        assert_eq!(
            tmux(socket, &["show-options", "-v", "-t", &target, "status-left"].map(OsStr::new)),
            b"\n"
        );
        assert_eq!(
            session.effective_option("status-style")$(.$wait)?.unwrap(),
            Some(ResolvedOption::Inherited("bg=green".into()))
        );
        assert_eq!(
            session.effective_option("status-left")$(.$wait)?.unwrap(),
            Some(ResolvedOption::Local("".into()))
        );
        assert!(matches!(
            session.effective_option("pane-border-status")$(.$wait)?,
            Err(libtmux::Error::OptionScopeMismatch { .. })
        ));
        for name in ["status-format", "status-format[0]"] {
            assert!(matches!(
                session.effective_option(name)$(.$wait)?,
                Err(libtmux::Error::UnreadableOptionValue { .. })
            ), "{name} is an array");
        }

        fixture.shutdown()$(.$wait)?.unwrap();
    }}
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_preserves_empty_overrides() {
    empty_overrides!(blocking);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_preserves_empty_overrides() {
    empty_overrides!(tokio.await);
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_copies_a_pane_choice() {
    copy_pane_choice!(blocking);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_copies_a_pane_choice() {
    copy_pane_choice!(tokio.await);
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_preserves_option_bytes() {
    option_bytes!(blocking);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_preserves_option_bytes() {
    option_bytes!(tokio.await);
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_restores_the_option_origin() {
    palette_restore!(blocking);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_restores_the_option_origin() {
    palette_restore!(tokio.await);
}

#[cfg(all(feature = "blocking", feature = "control-mode"))]
#[test]
fn blocking_routed_option_keeps_format_characters() {
    copy_routed_option!(blocking);
}

#[cfg(all(feature = "tokio", feature = "control-mode"))]
#[tokio::test]
async fn tokio_routed_option_keeps_format_characters() {
    copy_routed_option!(tokio.await);
}
