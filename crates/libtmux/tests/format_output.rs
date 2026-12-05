//! The blocking and Tokio drivers agree on bytes from a live tmux daemon.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;

use libtmux::tokio::OptionValue;
use libtmux::{Command, TmuxText, blocking, tokio as client};

#[tokio::test]
async fn snapshot_and_buffer_formats_keep_native_dollars_and_backslashes() {
    let guard = client::test::TestServer::new().await.unwrap();
    let server = guard.server();
    let blocking = blocking::Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(server.tmux_executable())
        .build()
        .unwrap();
    let root = guard.socket_path().parent().unwrap();
    let directory = root.join("dir-\\$FIELD-tabs\tand\nlines");
    std::fs::create_dir(&directory).unwrap();
    let label = "label-$FIELD";
    let response = server
        .cmd(
            Command::new("new-session")
                .arg("-d")
                .arg("-s")
                .arg("format-wire")
                .arg("-n")
                .arg(label)
                .arg("-c")
                .arg(&directory)
                .arg("/bin/cat"),
        )
        .await
        .unwrap();
    assert!(response.success(), "{response:?}");
    let name = "buffer-$FIELD";
    server
        .set_buffer(Some(name.as_bytes()), "payload")
        .await
        .unwrap();
    let expected_names = vec![TmuxText::from(name)];

    let tokio_window = server.windows().await.unwrap().remove(0);
    let blocking_window = blocking.windows().unwrap().remove(0);
    let tokio_pane = server.panes().await.unwrap().remove(0);
    let blocking_pane = blocking.panes().unwrap().remove(0);
    let tokio_names = server.buffer_names().await.unwrap();
    let blocking_names = blocking.buffer_names().unwrap();
    std::fs::remove_dir(&directory).unwrap();
    blocking.shutdown().unwrap();
    guard.shutdown().await.unwrap();

    assert_eq!(tokio_window.name().as_bytes(), label.as_bytes());
    assert_eq!(blocking_window.name(), tokio_window.name());
    let path = directory.as_os_str().as_encoded_bytes();
    assert_eq!(tokio_pane.current_path().unwrap().as_bytes(), path);
    assert_eq!(blocking_pane.current_path(), tokio_pane.current_path());
    assert_eq!(tokio_names, expected_names);
    assert_eq!(blocking_names, expected_names);
}

#[tokio::test]
async fn scoped_option_reads_distinguish_native_bytes_from_printed_escapes() {
    let guard = client::test::TestServer::new().await.unwrap();
    let server = guard.server();
    let session = guard.session("option-wire").await.unwrap();
    let window = session.active_window().await.unwrap().unwrap();
    let pane = window.panes().await.unwrap().remove(0);
    let blocking = blocking::Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(server.tmux_executable())
        .build()
        .unwrap();
    let blocking_window = blocking.window_by_id(window.id()).unwrap().unwrap();
    pane.set_option("@sample", "pane").await.unwrap();

    for bytes in [
        b"$FIELD \\$FIELD \\\\$FIELD ${FIELD} $$FIELD $9".as_slice(),
        b"\\377",
        b"\xff",
        b"\\r",
        b"\r",
        b"tab\tline\n\\tail\x80\xff\n",
        b"\"only",
        b"~ a",
        b"'",
        b"$",
        b"",
    ] {
        window
            .set_option("@sample", OsString::from_vec(bytes.to_vec()))
            .await
            .unwrap();
        let expected =
            (!bytes.is_empty()).then(|| OptionValue::Text(TmuxText::from(bytes.to_vec())));
        assert_eq!(window.typed_option("@sample").await.unwrap(), expected);
        assert_eq!(blocking_window.typed_option("@sample").unwrap(), expected);
    }
    for name in ["@with space", "@line\nbreak", "@$LABEL", "@return\rlabel"] {
        window.set_option(name, "label-$FIELD").await.unwrap();
        let expected = Some(OptionValue::Text(TmuxText::from("label-$FIELD")));
        assert_eq!(window.typed_option(name).await.unwrap(), expected);
        assert_eq!(blocking_window.typed_option(name).unwrap(), expected);
    }
    window.set_option("@index $label", "entry").await.unwrap();
    for index in ["0", "-0", " 0", "+0", "01", "0x0"] {
        let name = format!("@index $label[{index}]");
        let expected = Some(OptionValue::Text(TmuxText::from("entry")));
        assert_eq!(window.typed_option(&name).await.unwrap(), expected);
        assert_eq!(blocking_window.typed_option(&name).unwrap(), expected);
    }

    let built_in = OsString::from_vec(b"format-$FIELD\t\xff".to_vec());
    window
        .set_option("window-status-format", built_in.clone())
        .await
        .unwrap();
    let expected = Some(OptionValue::Text(TmuxText::from(built_in.into_vec())));
    assert_eq!(
        window.typed_option("window-status-format").await.unwrap(),
        expected,
    );
    assert_eq!(
        blocking_window
            .typed_option("window-status-format")
            .unwrap(),
        expected,
    );
    blocking.shutdown().unwrap();
    guard.shutdown().await.unwrap();
}
