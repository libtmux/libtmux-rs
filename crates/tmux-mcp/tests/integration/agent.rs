//! Live checks for the retained MCP tool families.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::Duration;

use libtmux::tokio::test::TestServer;
use libtmux::tokio::{
    Command, Error, NewSession, NewWindowOptions, Server, ServerGoneKind, SplitDirection,
    SplitOptions,
};
use serde_json::Value;
use tmux_mcp::{CallerIdentity, Selection, TmuxTools};
use tokio_util::sync::CancellationToken;

use crate::support;

use support::{args, bare_tools, call_tool, json, prompt_ready};

struct RawServerFiles {
    directory: PathBuf,
    bootstrap_executable: PathBuf,
    executable: PathBuf,
    socket: PathBuf,
    config: PathBuf,
    owner: PathBuf,
    running: bool,
    cleaned: bool,
}

struct LoggedTmux {
    directory: tempfile::TempDir,
    executable: PathBuf,
    log: PathBuf,
}

struct DispatchBarrier {
    held: PathBuf,
    release: PathBuf,
    released: bool,
}

#[derive(Clone, Copy)]
enum GuardedDispatch {
    Send,
    Paste,
}

impl GuardedDispatch {
    fn name(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Paste => "paste",
        }
    }

    fn tmux_command(self) -> &'static str {
        match self {
            Self::Send => "send-keys",
            Self::Paste => "paste-buffer",
        }
    }

    fn start(
        self,
        tools: TmuxTools,
        pane: String,
    ) -> tokio::task::JoinHandle<Result<(), rmcp::model::ErrorData>> {
        tokio::spawn(async move {
            match self {
                Self::Send => tools
                    .send_keys(args(serde_json::json!({"pane": pane, "keys": ["C-l"]})))
                    .await
                    .map(|_| ())
                    .map_err(tmux_mcp::ToolError::into_error_data),
                Self::Paste => tools
                    .paste_text(args(serde_json::json!({"pane": pane, "text": "race"})))
                    .await
                    .map(|_| ())
                    .map_err(tmux_mcp::ToolError::into_error_data),
            }
        })
    }
}

impl DispatchBarrier {
    async fn wait(&self) {
        libtmux::tokio::test::retry_until(Duration::from_secs(2), async || self.held.exists())
            .await
            .expect("the selected dispatch reaches its barrier");
    }

    fn release(&mut self) {
        std::fs::write(&self.release, []).expect("the dispatch barrier releases");
        self.released = true;
    }
}

impl Drop for DispatchBarrier {
    fn drop(&mut self) {
        if !self.released {
            drop(std::fs::write(&self.release, []));
        }
    }
}

impl LoggedTmux {
    fn new() -> Self {
        let actual = Server::new()
            .expect("default server config")
            .resolved_tmux_executable()
            .expect("configured tmux resolves");
        let directory = crate::fixture::directory().expect("private logging directory");
        let executable = directory.path().join("tmux");
        let log = directory.path().join("argv.log");
        let script = format!(
            "#!/bin/sh\n\
             barrier_root={}\n\
             for argument do\n\
             \thold=\"$barrier_root/hold-$argument\"\n\
             \tif [ -f \"$hold\" ]; then\n\
             \t\trm -f \"$hold\"\n\
             \t\theld=\"$barrier_root/held-$argument\"\n\
             \t\trelease=\"$barrier_root/release-$argument\"\n\
             \t\t: > \"$held\"\n\
             \t\twhile [ ! -f \"$release\" ]; do sleep 0.01; done\n\
             \t\trm -f \"$held\" \"$release\"\n\
             \t\tbreak\n\
             \tfi\n\
             done\n\
             printf '%s\\n' \"$*\" >> {}\n\
             exec {} \"$@\"\n",
            shell_quote(directory.path().as_os_str()),
            shell_quote(log.as_os_str()),
            shell_quote(actual.as_os_str()),
        );
        libtmux::tokio::test::install_executable(&executable, &script)
            .expect("logging fixture executable");
        Self {
            directory,
            executable,
            log,
        }
    }

    fn clear(&self) {
        std::fs::write(&self.log, []).expect("fixture log clears");
    }

    fn hold_next(&self, command: &str) -> DispatchBarrier {
        let armed = self.directory.path().join(format!("hold-{command}"));
        let held = self.directory.path().join(format!("held-{command}"));
        let release = self.directory.path().join(format!("release-{command}"));
        std::fs::write(armed, []).expect("the next selected dispatch is held");
        DispatchBarrier {
            held,
            release,
            released: false,
        }
    }

    fn send_dispatches(&self) -> usize {
        self.command_dispatches("send-keys")
    }

    fn command_dispatches(&self, command: &str) -> usize {
        std::fs::read_to_string(&self.log)
            .expect("fixture log reads")
            .lines()
            .filter(|line| {
                line.split_ascii_whitespace()
                    .any(|argument| argument == command)
            })
            .count()
    }
}

impl RawServerFiles {
    fn create(executable_name: &[u8], socket_name: &[u8]) -> Self {
        let actual = Server::new()
            .expect("default server config")
            .resolved_tmux_executable()
            .expect("configured tmux resolves");
        let mut nonce = [0_u8; 8];
        getrandom::fill(&mut nonce).expect("fixture nonce");
        let root = PathBuf::from("/tmp/libtmux-rs-test");
        std::fs::create_dir_all(&root).expect("owned fixture root");
        let directory = root.join(format!("raw-{}", u64::from_ne_bytes(nonce)));
        std::fs::create_dir(&directory).expect("private fixture directory");
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .expect("private fixture permissions");
        let executable = directory.join(OsString::from_vec(executable_name.to_vec()));
        let socket = directory.join(OsString::from_vec(socket_name.to_vec()));
        let config = directory.join("tmux.conf");
        let owner = directory.join("owner");
        std::os::unix::fs::symlink(&actual, &executable).expect("raw executable symlink");
        std::fs::write(&config, []).expect("empty fixture config");
        std::fs::write(&owner, std::process::id().to_string()).expect("fixture owner record");
        Self {
            directory,
            bootstrap_executable: actual,
            executable,
            socket,
            config,
            owner,
            running: false,
            cleaned: false,
        }
    }

    async fn start(&mut self, name: &str) -> (Server, String) {
        let server = Server::builder()
            .tmux_executable(self.bootstrap_executable.clone())
            .socket_path(self.socket.clone())
            .config_file(self.config.clone())
            .build()
            .expect("raw server config");
        self.running = true;
        let receipt = server
            .new_session(NewSession::new(name).command("/bin/sh"))
            .await
            .expect("raw-path server starts");
        let session = server
            .inspect_session(&receipt)
            .await
            .expect("inspect created session");
        let pane = session
            .panes()
            .await
            .expect("panes list")
            .remove(0)
            .id()
            .to_string();
        prompt_ready(&server, &pane).await;
        (server, pane)
    }

    fn route(&self) -> Server {
        Server::builder()
            .tmux_executable(self.executable.clone())
            .socket_path(self.socket.clone())
            .config_file(self.config.clone())
            .build()
            .expect("raw route config")
    }

    async fn shutdown(&mut self, server: &Server) {
        let outcome = server
            .cmd(Command::new("kill-server"))
            .await
            .expect("raw server stops");
        assert!(outcome.success(), "{outcome:?}");
        self.running = false;
        self.cleanup().expect("raw fixture files are removed");
        assert!(!self.directory.exists(), "raw fixture directory is gone");
    }

    fn cleanup(&mut self) -> io::Result<()> {
        if self.running {
            let status = std::process::Command::new(&self.bootstrap_executable)
                .arg("-S")
                .arg(&self.socket)
                .arg("kill-server")
                .status()?;
            if !status.success() && self.socket.exists() {
                return Err(io::Error::other("raw-path tmux server did not stop"));
            }
            self.running = false;
        }
        for path in [&self.socket, &self.executable, &self.config, &self.owner] {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        std::fs::remove_dir(&self.directory)?;
        self.cleaned = true;
        Ok(())
    }
}

impl Drop for RawServerFiles {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.cleanup();
        }
    }
}

async fn fixture(name: &str) -> (TestServer, TmuxTools) {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let tools = bare_tools(guard.server());
    tools
        .create_session(args(serde_json::json!({"name": name})))
        .await
        .expect("session is created");
    (guard, tools)
}

async fn panes(tools: &TmuxTools) -> Vec<Value> {
    json(tools.list_panes().await.expect("panes"))["panes"]
        .as_array()
        .expect("pane rows")
        .clone()
}

async fn typing_fixture(name: &str) -> (TestServer, TmuxTools, String) {
    let (guard, tools) = fixture(name).await;
    let pane = panes(&tools).await[0]["id"]
        .as_str()
        .expect("pane id")
        .to_owned();
    prompt_ready(guard.server(), &pane).await;
    (guard, tools, pane)
}

async fn split(server: &Server, pane: &str) -> String {
    let pane = server
        .panes()
        .await
        .expect("panes list")
        .into_iter()
        .find(|candidate| candidate.id().to_string() == pane)
        .expect("pane exists");
    pane.split(SplitOptions::new(SplitDirection::Below))
        .await
        .expect("pane splits")
        .id()
        .to_string()
}

/// What the server can still say about a pane once a run has settled.
enum PaneFate {
    /// The pane is still listed, dead process or not.
    Listed,
    /// The pane is gone and the server is still answering.
    Dropped,
    /// The pane is gone and took the server with it.
    ServerExited,
}

/// Ask what became of a pane, treating an exited server as an answer.
///
/// A fixture built by [`typing_fixture`] holds one session, one window and one
/// pane, so that pane is also the server's last. A pane tmux declines to retain
/// therefore takes the window, the session and the daemon with it, and
/// `list-panes` answers `no server running on <socket>` rather than an empty
/// list. That is this question answered -- the pane is certainly not there --
/// so it is a third outcome rather than a fault, and `.expect()` here turned it
/// into a panic that read as an unrelated infrastructure flake.
async fn pane_fate(server: &Server, pane: &str) -> PaneFate {
    match server.panes().await {
        Ok(panes) => {
            if panes
                .iter()
                .any(|candidate| candidate.id().to_string() == pane)
            {
                PaneFate::Listed
            } else {
                PaneFate::Dropped
            }
        }
        Err(Error::ServerGone {
            kind: ServerGoneKind::NotRunning,
            ..
        }) => PaneFate::ServerExited,
        Err(error) => panic!("panes list: {error}"),
    }
}

async fn pane_handle(server: &Server, pane: &str) -> libtmux::tokio::Pane {
    server
        .panes()
        .await
        .expect("panes list")
        .into_iter()
        .find(|candidate| candidate.id().to_string() == pane)
        .expect("pane exists")
}

async fn set_window_synchronized(server: &Server, pane: &str, enabled: bool) {
    let pane = pane_handle(server, pane).await;
    server
        .window_by_id(pane.window_id())
        .await
        .expect("window lookup")
        .expect("source window exists")
        .set_option("synchronize-panes", if enabled { "on" } else { "off" })
        .await
        .expect("window synchronization changes");
}

async fn set_pane_input(server: &Server, pane: &str, enabled: bool) {
    let result = server
        .cmd(
            Command::new("select-pane")
                .arg(if enabled { "-e" } else { "-d" })
                .arg("-t")
                .arg(pane),
        )
        .await
        .expect("pane input setting command runs");
    assert!(result.success(), "pane input setting changes");
}

struct TerminalClient(Child);

impl Drop for TerminalClient {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

fn shell_quote(value: &OsStr) -> String {
    format!("'{}'", value.to_string_lossy().replace('\'', "'\"'\"'"))
}

async fn attach_terminal_client(server: &Server, pane: &str) -> TerminalClient {
    let pane = pane_handle(server, pane).await;
    let executable = server
        .resolved_tmux_executable()
        .expect("fixture tmux resolves");
    let command = format!(
        "{} -S {} attach-session -t {}",
        shell_quote(executable.as_os_str()),
        shell_quote(server.socket_path().as_os_str()),
        shell_quote(OsStr::new(&pane.session_id().to_string())),
    );
    // util-linux takes the command behind `-c` and then the typescript file.
    // BSD `script`, which is what macOS ships, has no `-c` at all: the file
    // comes first and the command is the remaining arguments.
    let mut builder = std::process::Command::new("script");
    if cfg!(target_os = "macos") {
        builder
            .arg("-q")
            .arg("/dev/null")
            .arg("/bin/sh")
            .arg("-c")
            .arg(command);
    } else {
        builder.arg("-q").arg("-c").arg(command).arg("/dev/null");
    }
    let child = builder
        .env("TERM", "xterm")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("terminal client starts");
    libtmux::tokio::test::retry_until(Duration::from_secs(10), async || {
        server
            .clients()
            .await
            .is_ok_and(|clients| clients.iter().any(|client| !client.is_control_mode()))
    })
    .await
    .expect("terminal client attaches");
    TerminalClient(child)
}

async fn detach_terminal_clients(server: &Server) {
    for client in server.clients().await.expect("clients list") {
        if !client.is_control_mode() {
            client.detach().await.expect("terminal client detaches");
        }
    }
    libtmux::tokio::test::retry_until(Duration::from_secs(10), async || {
        server
            .clients()
            .await
            .is_ok_and(|clients| clients.iter().all(libtmux::tokio::Client::is_control_mode))
    })
    .await
    .expect("terminal client leaves the listing");
}

async fn synchronized_fixture(name: &str) -> (TestServer, TmuxTools, String, String) {
    let (guard, tools, source) = typing_fixture(name).await;
    let peer = split(guard.server(), &source).await;
    prompt_ready(guard.server(), &peer).await;
    set_window_synchronized(guard.server(), &source, true).await;
    (guard, tools, source, peer)
}

async fn socket_of(server: &Server) -> String {
    server
        .cmd(
            Command::new("display-message")
                .arg("-p")
                .arg("#{socket_path}"),
        )
        .await
        .expect("tmux reports its socket")
        .stdout_lossy()
        .trim()
        .to_owned()
}

async fn identity_for(server: &Server, pane: &str) -> CallerIdentity {
    let generation = server.generation().await.expect("server generation");
    let session_id = pane_handle(server, pane).await.session_id().to_string();
    let session = session_id
        .strip_prefix('$')
        .expect("tmux session ID has its canonical prefix");
    CallerIdentity::from_values(
        Some(
            format!(
                "{},{},{}",
                socket_of(server).await,
                generation.pid(),
                session
            )
            .into(),
        ),
        Some(pane.into()),
    )
    .expect("caller identity")
}

async fn caller_tools(server: &Server, pane: &str) -> TmuxTools {
    TmuxTools::builder(server.clone())
        .caller(Some(identity_for(server, pane).await))
        .build()
}

fn assert_self_protection(error: rmcp::model::ErrorData, pane: &str) {
    assert_eq!(error.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    assert!(error.message.contains(pane), "{}", error.message);
    assert_eq!(
        error.data.expect("typed refusal")["kind"],
        "self_protection"
    );
}

async fn client_count(server: &Server) -> usize {
    server.clients().await.map_or(0, |clients| clients.len())
}

async fn clients_settle(server: &Server, wanted: usize) -> usize {
    let mut seen = client_count(server).await;
    for _ in 0..200 {
        if seen == wanted {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
        seen = client_count(server).await;
    }
    seen
}

async fn run_view(tools: &TmuxTools, pane: &str, command: &str) -> Value {
    json(
        tools
            .run_command(
                args(serde_json::json!({
                    "pane": pane,
                    "command": command,
                    "seconds": 5
                })),
                CancellationToken::new(),
                tmux_mcp::Reporter::none(),
            )
            .await
            .expect("command run answers"),
    )
}

async fn run_error(tools: &TmuxTools, pane: &str, command: &str) -> rmcp::model::ErrorData {
    tools
        .run_command(
            args(serde_json::json!({
                "pane": pane,
                "command": command,
                "seconds": 2
            })),
            CancellationToken::new(),
            tmux_mcp::Reporter::none(),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("guarded run is refused: {command}"))
        .into_error_data()
}

type RunTask = tokio::task::JoinHandle<
    Result<rmcp::handler::server::wrapper::Json<tmux_mcp::RunView>, rmcp::model::ErrorData>,
>;

async fn waiting_run(
    server: &Server,
    tools: &TmuxTools,
    pane: &str,
    prefix: &str,
    seconds: u64,
    cancelled: CancellationToken,
) -> (RunTask, String) {
    let started = format!("{prefix}-started");
    let release = format!("{prefix}-release");
    let request = tokio::spawn({
        let tools = tools.clone();
        let pane = pane.to_owned();
        let started = started.clone();
        let release = release.clone();
        async move {
            tools
                .run_command(
                    args(serde_json::json!({
                        "pane": pane,
                        "command": format!(
                            "tmux wait-for -S {started}; tmux wait-for {release}"
                        ),
                        "seconds": seconds
                    })),
                    cancelled,
                    tmux_mcp::Reporter::none(),
                )
                .await
                .map_err(tmux_mcp::ToolError::into_error_data)
        }
    });
    await_channel(server, &started).await;
    (request, release)
}

fn assert_active_run(error: &rmcp::model::ErrorData, operation: &str) {
    assert_eq!(
        error.data.as_ref().expect("typed active-run refusal")["kind"],
        "active_run",
        "{operation}: {error}"
    );
}

async fn await_channel(server: &Server, channel: &str) {
    assert_eq!(
        server
            .wait_for_channel(channel, Duration::from_secs(2))
            .await
            .expect("channel wait answers"),
        libtmux::tokio::ChannelWait::Signalled,
        "channel was not signalled: {channel}"
    );
}

async fn signal_channel(server: &Server, channel: &str) {
    server
        .signal_channel(channel)
        .await
        .unwrap_or_else(|error| panic!("channel signal failed for {channel}: {error}"));
}

async fn assert_channel_quiet(server: &Server, channel: &str) {
    assert_eq!(
        server
            .wait_for_channel(channel, Duration::from_millis(250))
            .await
            .expect("channel wait answers"),
        libtmux::tokio::ChannelWait::TimedOut,
        "refused input signalled {channel}"
    );
}

async fn pane_screen(tools: &TmuxTools, pane: &str) -> String {
    json(
        tools
            .capture_pane(args(serde_json::json!({"pane": pane})))
            .await
            .expect("pane capture answers"),
    )["text"]
        .as_str()
        .expect("capture text")
        .to_owned()
}

async fn assert_paste_refused_unchanged(
    tools: &TmuxTools,
    server: &Server,
    pane: &str,
    kind: &str,
) {
    let buffers = server.buffer_names().await.expect("buffers list");
    let screen = pane_screen(tools, pane).await;
    let error = tools
        .paste_text(args(serde_json::json!({"pane": pane, "text": "guarded"})))
        .await
        .err()
        .expect("paste is refused")
        .into_error_data();
    assert_eq!(error.data.expect("typed refusal")["kind"], kind);
    assert_eq!(server.buffer_names().await.expect("buffers list"), buffers);
    assert_eq!(pane_screen(tools, pane).await, screen);
}

async fn send_and_wait(
    tools: &TmuxTools,
    server: &Server,
    pane: &str,
    command: &str,
    channel: &str,
) {
    let foreground = pane_handle(server, pane)
        .await
        .current_command()
        .cloned()
        .expect("fixture shell reports its foreground command");
    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": format!("{command}; tmux wait-for -S {channel}"),
            "enter": true
        })))
        .await
        .expect("fixture shell input is sent");
    assert_eq!(
        server
            .wait_for_channel(channel, Duration::from_secs(2))
            .await
            .expect("fixture signal is observed"),
        libtmux::tokio::ChannelWait::Signalled
    );
    libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
        pane_handle(server, pane).await.current_command() == Some(&foreground)
    })
    .await
    .expect("fixture shell regains the foreground after signalling");
}

#[tokio::test]
async fn send_keys_reports_synchronized_target_expansion() {
    let (guard, tools) = fixture("synchronized-targets").await;
    let first = panes(&tools).await[0]["id"]
        .as_str()
        .expect("pane id")
        .to_owned();
    split(guard.server(), &first).await;
    let listed = panes(&tools).await;
    let window = listed[0]["window_id"].as_str().expect("window id");
    let expected: BTreeSet<_> = listed
        .iter()
        .map(|pane| pane["id"].as_str().expect("pane id"))
        .collect();
    guard
        .server()
        .windows()
        .await
        .expect("windows list")
        .into_iter()
        .find(|candidate| candidate.id().to_string() == window)
        .expect("window exists")
        .set_option("synchronize-panes", "on")
        .await
        .expect("synchronized input is enabled");

    let result = json(
        tools
            .send_keys(args(serde_json::json!({"pane": first, "keys": ["C-l"]})))
            .await
            .expect("keys are sent"),
    );
    let actual: BTreeSet<_> = result["panes"]
        .as_array()
        .expect("resolved panes")
        .iter()
        .map(|pane| pane.as_str().expect("pane id"))
        .collect();

    assert_eq!(actual, expected);
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn send_keys_uses_the_effective_per_pane_cohort() {
    let (guard, tools, source) = typing_fixture("effective-cohort").await;
    let peer = split(guard.server(), &source).await;
    let excluded = split(guard.server(), &source).await;
    for pane in [&peer, &excluded] {
        prompt_ready(guard.server(), pane).await;
    }
    let source_handle = pane_handle(guard.server(), &source).await;
    let window = guard
        .server()
        .window_by_id(source_handle.window_id())
        .await
        .expect("window lookup")
        .expect("source window exists");
    window
        .set_option("synchronize-panes", "on")
        .await
        .expect("window synchronization is enabled");
    pane_handle(guard.server(), &excluded)
        .await
        .set_option("synchronize-panes", "off")
        .await
        .expect("one peer opts out");

    let linked = guard
        .session("effective-cohort-link")
        .await
        .expect("linked session starts");
    window
        .link_to(&linked, None)
        .await
        .expect("source window is linked");
    let other = linked
        .active_window()
        .await
        .expect("active window lookup")
        .expect("linked session has a window");
    other
        .set_option("synchronize-panes", "on")
        .await
        .expect("other window synchronizes independently");

    let result = json(
        tools
            .send_keys(args(serde_json::json!({"pane": source, "keys": ["C-l"]})))
            .await
            .expect("keys are sent"),
    );
    let actual: Vec<_> = result["panes"]
        .as_array()
        .expect("configured cohort")
        .iter()
        .map(|pane| pane.as_str().expect("pane id").to_owned())
        .collect();
    let mut expected = vec![source, peer];
    expected.sort_unstable();

    assert_eq!(actual, expected);
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn send_keys_refuses_modal_and_dead_configured_members_before_input() {
    let (guard, tools, source, peer) = synchronized_fixture("cohort-refusal").await;

    let peer_handle = pane_handle(guard.server(), &peer).await;
    peer_handle
        .copy_mode()
        .await
        .expect("fixture enters copy mode");
    let modal_channel = "mcp-modal-refusal";
    let modal_error = tools
        .send_keys(args(serde_json::json!({
            "pane": source,
            "text": format!("tmux wait-for -S {modal_channel}"),
            "enter": true
        })))
        .await
        .err()
        .expect("a modal configured peer refuses the whole input")
        .into_error_data();
    assert_eq!(
        modal_error.data.expect("typed refusal")["kind"],
        "invalid_input"
    );
    assert_channel_quiet(guard.server(), modal_channel).await;

    peer_handle
        .exit_mode()
        .await
        .expect("fixture leaves copy mode");
    peer_handle
        .set_option("remain-on-exit", "on")
        .await
        .expect("fixture retains a dead pane");
    let mut peer_handle = peer_handle;
    peer_handle
        .respawn(Some("exit 0"), libtmux::tokio::Respawn::Replacing)
        .await
        .expect("fixture command exits");
    libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
        pane_handle(guard.server(), &peer).await.is_dead()
    })
    .await
    .expect("peer becomes dead");
    let dead_channel = "mcp-dead-refusal";
    tools
        .send_keys(args(serde_json::json!({
            "pane": source,
            "text": format!("tmux wait-for -S {dead_channel}"),
            "enter": true
        })))
        .await
        .err()
        .expect("a dead configured peer refuses the whole input");
    assert_channel_quiet(guard.server(), dead_channel).await;
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn pane_input_refuses_input_disabled_configured_members() {
    let (guard, tools, source, peer) = synchronized_fixture("input-disabled").await;

    set_pane_input(guard.server(), &peer, false).await;
    assert!(pane_handle(guard.server(), &peer).await.is_input_disabled());
    let channel = "mcp-input-disabled-peer";
    let error = tools
        .send_keys(args(serde_json::json!({
            "pane": source,
            "text": format!("tmux wait-for -S {channel}"),
            "enter": true
        })))
        .await
        .err()
        .expect("an input-disabled configured peer refuses the whole input")
        .into_error_data();
    assert_eq!(error.data.expect("typed refusal")["kind"], "invalid_input");
    assert_channel_quiet(guard.server(), channel).await;

    set_pane_input(guard.server(), &peer, true).await;
    assert!(!pane_handle(guard.server(), &peer).await.is_input_disabled());
    set_pane_input(guard.server(), &source, false).await;
    assert_paste_refused_unchanged(&tools, guard.server(), &source, "invalid_input").await;
    set_pane_input(guard.server(), &source, true).await;

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn pane_input_refuses_terminal_attention_but_not_control_clients() {
    let (guard, tools, source, peer) = synchronized_fixture("attended-input").await;
    let mut source_handle = pane_handle(guard.server(), &source).await;
    source_handle
        .select()
        .await
        .expect("source pane becomes active");
    source_handle
        .toggle_zoom()
        .await
        .expect("source window zooms");
    let terminal = attach_terminal_client(guard.server(), &source).await;

    let source_channel = "mcp-attended-source";
    let error = tools
        .send_keys(args(serde_json::json!({
            "pane": source,
            "text": format!("tmux wait-for -S {source_channel}"),
            "enter": true
        })))
        .await
        .err()
        .expect("the attended active pane refuses input")
        .into_error_data();
    assert_eq!(error.data.expect("typed refusal")["kind"], "invalid_input");
    assert_channel_quiet(guard.server(), source_channel).await;
    assert_paste_refused_unchanged(&tools, guard.server(), &source, "invalid_input").await;

    let caller = caller_tools(guard.server(), &source).await;
    let error = caller
        .send_keys(args(serde_json::json!({"pane": source, "keys": ["C-l"]})))
        .await
        .err()
        .expect("caller protection still takes precedence")
        .into_error_data();
    assert_self_protection(error, &source);

    pane_handle(guard.server(), &source)
        .await
        .set_option("synchronize-panes", "off")
        .await
        .expect("active source opts out");
    send_and_wait(
        &tools,
        guard.server(),
        &peer,
        "true",
        "mcp-zoom-hidden-peer",
    )
    .await;

    source_handle
        .toggle_zoom()
        .await
        .expect("source window unzooms");
    let peer_channel = "mcp-attended-visible-peer";
    let error = tools
        .send_keys(args(serde_json::json!({
            "pane": peer,
            "text": format!("tmux wait-for -S {peer_channel}"),
            "enter": true
        })))
        .await
        .err()
        .expect("every pane visible to a terminal client refuses input")
        .into_error_data();
    assert_eq!(error.data.expect("typed refusal")["kind"], "invalid_input");
    assert_channel_quiet(guard.server(), peer_channel).await;

    detach_terminal_clients(guard.server()).await;
    drop(terminal);
    if support::supports_control(guard.server()).await {
        let control = libtmux::tokio::control::ControlMode::attach(
            guard.server(),
            pane_handle(guard.server(), &source).await.session_id(),
        )
        .await
        .expect("control-mode client attaches");
        tools
            .send_keys(args(serde_json::json!({"pane": source, "keys": ["C-l"]})))
            .await
            .expect("control-mode clients do not make a pane attended");
        control
            .shutdown()
            .await
            .expect("control-mode client shuts down");
    }

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn send_and_batch_use_one_dispatch_per_operation() {
    let logged = LoggedTmux::new();
    let guard = TestServer::builder()
        .tmux_executable(&logged.executable)
        .start()
        .await
        .expect("logging tmux starts");
    let tools = bare_tools(guard.server());
    tools
        .create_session(args(serde_json::json!({"name": "one-send-dispatch"})))
        .await
        .expect("session is created");
    let pane = panes(&tools).await[0]["id"]
        .as_str()
        .expect("pane id")
        .to_owned();
    prompt_ready(guard.server(), &pane).await;

    logged.clear();
    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "true",
            "keys": ["C-l"],
            "enter": true
        })))
        .await
        .expect("the whole input operation succeeds");
    assert_eq!(
        logged.send_dispatches(),
        1,
        "one operation crosses one tmux process boundary"
    );

    logged.clear();
    let response = call_tool(
        tools,
        "send_keys_batch",
        serde_json::json!({
            "operations": [
                {"pane": pane, "text": "true", "keys": ["C-l"], "enter": true},
                {"pane": pane, "text": "true", "keys": ["C-l"], "enter": true}
            ],
            "on_error": "stop"
        }),
    )
    .await;
    let result = response
        .structured_content
        .expect("the batch has structured content");
    assert_eq!(result["succeeded"], 2, "{result}");
    assert_eq!(result["failed"], 0, "{result}");
    assert_eq!(
        logged.send_dispatches(),
        2,
        "each batch operation crosses one tmux process boundary"
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn an_unsynchronized_source_ignores_unreached_modal_peers() {
    let (guard, tools, source, peer) = synchronized_fixture("unsynchronized-source").await;
    let source_handle = pane_handle(guard.server(), &source).await;
    source_handle
        .set_option("synchronize-panes", "off")
        .await
        .expect("source opts out");
    pane_handle(guard.server(), &peer)
        .await
        .copy_mode()
        .await
        .expect("unreached peer enters copy mode");

    let sent = json(
        tools
            .send_keys(args(serde_json::json!({"pane": source, "keys": ["C-l"]})))
            .await
            .expect("source-only input succeeds"),
    );
    assert_eq!(sent["panes"], serde_json::json!([source]));
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn pane_input_and_batch_protect_only_reached_caller_panes() {
    let (guard, _, source) = typing_fixture("input-caller").await;
    let direct = caller_tools(guard.server(), &source).await;
    let direct_channel = "mcp-input-direct-caller";
    let error = direct
        .send_keys(args(serde_json::json!({
            "pane": source,
            "text": format!("tmux wait-for -S {direct_channel}"),
            "enter": true
        })))
        .await
        .err()
        .expect("direct caller input is refused")
        .into_error_data();
    assert_self_protection(error, &source);
    assert_channel_quiet(guard.server(), direct_channel).await;

    let peer = split(guard.server(), &source).await;
    prompt_ready(guard.server(), &peer).await;
    set_window_synchronized(guard.server(), &source, true).await;
    let peer_caller = caller_tools(guard.server(), &peer).await;
    let peer_channel = "mcp-input-synchronized-caller";
    let error = peer_caller
        .send_keys(args(serde_json::json!({
            "pane": source,
            "text": format!("tmux wait-for -S {peer_channel}"),
            "enter": true
        })))
        .await
        .err()
        .expect("a synchronized caller peer refuses the whole input")
        .into_error_data();
    assert_self_protection(error, &peer);
    assert_channel_quiet(guard.server(), peer_channel).await;

    pane_handle(guard.server(), &source)
        .await
        .set_option("synchronize-panes", "off")
        .await
        .expect("source opts out");
    send_and_wait(
        &peer_caller,
        guard.server(),
        &source,
        "true",
        "mcp-input-unreached-caller",
    )
    .await;

    let batch_channel = "mcp-input-batch-caller";
    let response = call_tool(
        peer_caller,
        "send_keys_batch",
        serde_json::json!({
            "operations": [
                {"pane": source, "keys": ["C-l"], "enter": false},
                {
                    "pane": peer,
                    "text": format!("tmux wait-for -S {batch_channel}"),
                    "enter": true
                },
                {"pane": source, "keys": ["C-l"], "enter": false}
            ],
            "on_error": "continue"
        }),
    )
    .await;
    let result = response
        .structured_content
        .as_ref()
        .unwrap_or_else(|| panic!("batch has structured content: {response:?}"));
    assert_eq!(result["succeeded"], 2, "{result}");
    assert_eq!(result["failed"], 1, "{result}");
    assert_eq!(result["results"][0]["success"], true, "{result}");
    assert_eq!(
        result["results"][1]["error"]["data"]["kind"], "self_protection",
        "{result}"
    );
    assert_eq!(result["results"][2]["success"], true, "{result}");
    assert_channel_quiet(guard.server(), batch_channel).await;
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn pane_input_fails_closed_on_incomplete_or_inconsistent_caller_context() {
    let (guard, _, source, peer) = synchronized_fixture("input-caller-context").await;
    pane_handle(guard.server(), &source)
        .await
        .set_option("synchronize-panes", "off")
        .await
        .expect("source opts out");
    let socket = socket_of(guard.server()).await;
    let generation = guard
        .server()
        .generation()
        .await
        .expect("server generation");
    let session_id = pane_handle(guard.server(), &peer)
        .await
        .session_id()
        .to_string();
    let session = session_id
        .strip_prefix('$')
        .expect("tmux session ID has its canonical prefix");
    let wrong_pid = generation.pid().wrapping_add(1).max(1);
    let contexts = [
        ("missing TMUX", None, Some(peer.clone().into())),
        (
            "missing TMUX_PANE",
            Some(format!("{},{},{}", socket, generation.pid(), session).into()),
            None,
        ),
        (
            "truncated TMUX",
            Some(socket.clone().into()),
            Some(peer.clone().into()),
        ),
        (
            "wrong server pid",
            Some(format!("{socket},{wrong_pid},{session}").into()),
            Some(peer.clone().into()),
        ),
        (
            "wrong session",
            Some(format!("{socket},{},999999", generation.pid()).into()),
            Some(peer.clone().into()),
        ),
        (
            "missing claimed pane",
            Some(format!("{socket},{},{}", generation.pid(), session).into()),
            Some("%999999".into()),
        ),
    ];

    for (case, tmux, pane) in contexts {
        let caller = CallerIdentity::from_values(tmux, pane)
            .unwrap_or_else(|| panic!("{case} remains a non-detached caller context"));
        let tools = TmuxTools::builder(guard.server().clone())
            .caller(Some(caller))
            .build();
        let error = tools
            .paste_text(args(serde_json::json!({"pane": source, "text": ""})))
            .await
            .err()
            .unwrap_or_else(|| panic!("{case} must fail pane input closed"))
            .into_error_data();
        assert_eq!(
            error.data.as_ref().expect("typed caller refusal")["kind"],
            "self_protection",
            "{case}: {error:?}"
        );
    }

    let foreign_guard = TestServer::builder()
        .start()
        .await
        .expect("foreign tmux starts");
    let foreign_pane = foreign_guard
        .session("foreign-caller")
        .await
        .expect("foreign session starts")
        .panes()
        .await
        .expect("foreign panes list")
        .remove(0)
        .id()
        .to_string();
    let foreign = identity_for(foreign_guard.server(), &foreign_pane).await;
    let foreign_tools = TmuxTools::builder(guard.server().clone())
        .caller(Some(foreign))
        .build();
    foreign_tools
        .paste_text(args(serde_json::json!({"pane": source, "text": ""})))
        .await
        .expect("a complete caller on another socket is not selected");

    foreign_guard
        .shutdown()
        .await
        .expect("foreign tmux shuts down");
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn paste_text_is_target_only_and_guards_before_buffer_creation() {
    let (guard, _, source, peer) = synchronized_fixture("paste-preflight").await;
    let Some(guard) =
        support::feature_fixture(guard, &libtmux::tokio::since::NAMED_BUFFER_IDENTITY).await
    else {
        return;
    };
    let tools = caller_tools(guard.server(), &peer).await;
    let peer_screen = pane_screen(&tools, &peer).await;
    tools
        .paste_text(args(serde_json::json!({
            "pane": source,
            "text": "MCP-PASTE-TARGET"
        })))
        .await
        .expect("target-only paste succeeds");
    assert!(
        pane_screen(&tools, &source)
            .await
            .contains("MCP-PASTE-TARGET")
    );
    assert_eq!(pane_screen(&tools, &peer).await, peer_screen);

    let mut source_handle = pane_handle(guard.server(), &source).await;
    source_handle
        .copy_mode()
        .await
        .expect("fixture enters copy mode");
    assert_paste_refused_unchanged(&tools, guard.server(), &source, "invalid_input").await;

    source_handle
        .exit_mode()
        .await
        .expect("fixture leaves copy mode");
    source_handle
        .set_option("remain-on-exit", "on")
        .await
        .expect("fixture retains a dead pane");
    source_handle
        .respawn(Some("exit 0"), libtmux::tokio::Respawn::Replacing)
        .await
        .expect("fixture command exits");
    libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
        pane_handle(guard.server(), &source).await.is_dead()
    })
    .await
    .expect("source becomes dead");
    assert_paste_refused_unchanged(&tools, guard.server(), &source, "invalid_input").await;
    assert_paste_refused_unchanged(&tools, guard.server(), &peer, "self_protection").await;
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn paste_text_keeps_empty_input_buffer_free_and_cleans_late_refusal() {
    let (guard, tools, pane) = typing_fixture("paste-recheck").await;
    let Some(guard) =
        support::feature_fixture(guard, &libtmux::tokio::since::NAMED_BUFFER_IDENTITY).await
    else {
        return;
    };
    let buffers = guard.server().buffer_names().await.expect("buffers list");
    guard
        .server()
        .set_hook("after-set-buffer", format!("copy-mode -t {pane}"))
        .await
        .expect("late transition hook is installed");

    let empty = json(
        tools
            .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
            .await
            .expect("empty guarded paste is a no-op"),
    );
    assert_eq!(empty["bytes"], 0);
    assert_eq!(
        guard.server().buffer_names().await.expect("buffers list"),
        buffers
    );
    assert!(
        !pane_handle(guard.server(), &pane).await.is_in_mode(),
        "an empty paste never creates a buffer or fires its setup hook"
    );

    let screen = pane_screen(&tools, &pane).await;
    let error = tools
        .paste_text(args(serde_json::json!({"pane": pane, "text": "late"})))
        .await
        .err()
        .expect("a transition after setup refuses the paste")
        .into_error_data();
    assert_eq!(error.data.expect("typed refusal")["kind"], "invalid_input");
    assert!(pane_handle(guard.server(), &pane).await.is_in_mode());
    assert_eq!(
        guard.server().buffer_names().await.expect("buffers list"),
        buffers
    );
    assert_eq!(pane_screen(&tools, &pane).await, screen);

    let pane_handle = pane_handle(guard.server(), &pane).await;
    pane_handle
        .exit_mode()
        .await
        .expect("fixture leaves copy mode");
    guard
        .server()
        .unset_hook("after-set-buffer")
        .await
        .expect("transition hook is removed");
    set_pane_input(guard.server(), &pane, false).await;
    let error = tools
        .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
        .await
        .err()
        .expect("even an empty paste performs its target guard")
        .into_error_data();
    assert_eq!(error.data.expect("typed refusal")["kind"], "invalid_input");
    assert_eq!(
        guard.server().buffer_names().await.expect("buffers list"),
        buffers
    );
    set_pane_input(guard.server(), &pane, true).await;

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn paste_text_appends_enter_in_the_same_target_only_buffer() {
    let (guard, tools, source, peer) = synchronized_fixture("paste-enter").await;
    let Some(guard) =
        support::feature_fixture(guard, &libtmux::tokio::since::NAMED_BUFFER_IDENTITY).await
    else {
        return;
    };
    let buffers = guard.server().buffer_names().await.expect("buffers list");
    let peer_screen = pane_screen(&tools, &peer).await;
    let channel = "mcp-paste-enter";
    let command = format!("printf paste-enter-marker; tmux wait-for -S {channel}");

    let pasted = json(
        tools
            .paste_text(args(serde_json::json!({
                "pane": source,
                "text": command,
                "enter": true
            })))
            .await
            .expect("the pasted line is submitted"),
    );
    assert_eq!(pasted["bytes"], command.len());
    assert_eq!(
        guard
            .server()
            .wait_for_channel(channel, Duration::from_secs(2))
            .await
            .expect("pasted command signal is observed"),
        libtmux::tokio::ChannelWait::Signalled
    );
    assert!(
        pane_screen(&tools, &source)
            .await
            .contains("paste-enter-marker")
    );
    assert_eq!(pane_screen(&tools, &peer).await, peer_screen);
    assert_eq!(
        guard.server().buffer_names().await.expect("buffers list"),
        buffers
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn send_keys_batch_preflights_each_executed_row() {
    let (guard, tools, source, peer) = synchronized_fixture("batch-preflight").await;
    let target = guard
        .session("batch-target")
        .await
        .expect("independent target session starts")
        .active_window()
        .await
        .expect("active window lookup")
        .expect("target window exists")
        .active_pane()
        .await
        .expect("active pane lookup")
        .expect("target pane exists")
        .id()
        .to_string();
    prompt_ready(guard.server(), &target).await;
    guard
        .server()
        .set_hook("after-send-keys", format!("copy-mode -t {peer}"))
        .await
        .expect("row transition hook is installed");

    for on_error in ["continue", "stop"] {
        pane_handle(guard.server(), &peer)
            .await
            .exit_mode()
            .await
            .expect("peer mode is reset between cases");
        let channel = format!("mcp-batch-{on_error}");
        let response = call_tool(
            tools.clone(),
            "send_keys_batch",
            serde_json::json!({
                "operations": [
                    {"pane": source, "keys": ["C-l"], "enter": false},
                    {"pane": source, "keys": ["C-l"], "enter": false},
                    {
                        "pane": target,
                        "text": format!("tmux wait-for -S {channel}"),
                        "enter": true
                    }
                ],
                "on_error": on_error
            }),
        )
        .await;
        let result = response
            .structured_content
            .as_ref()
            .unwrap_or_else(|| panic!("batch has structured content: {response:?}"));
        assert_eq!(result["failed"], 1, "{on_error}: {result}");
        assert_eq!(
            result["succeeded"],
            if on_error == "continue" { 2 } else { 1 }
        );
        if on_error == "continue" {
            assert_eq!(
                guard
                    .server()
                    .wait_for_channel(&channel, Duration::from_secs(2))
                    .await
                    .expect("continued row signals"),
                libtmux::tokio::ChannelWait::Signalled
            );
        } else {
            assert_channel_quiet(guard.server(), &channel).await;
        }
    }
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn teardown_refuses_the_inherited_caller_pane() {
    let (guard, bare) = fixture("caller-guard").await;
    let own = panes(&bare).await[0]["id"]
        .as_str()
        .expect("pane id")
        .to_owned();
    let tools = TmuxTools::builder(guard.server().clone())
        .caller(Some(identity_for(guard.server(), &own).await))
        .build();

    let error = tools
        .kill_pane(args(serde_json::json!({"pane": own})))
        .await
        .map(|_| ())
        .expect_err("caller pane is protected")
        .into_error_data();

    assert!(error.message.contains(&own), "{}", error.message);
    assert_eq!(panes(&tools).await.len(), 1);
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn real_tmux_compat_run_shell_command_reports_output_status_and_cancellation() {
    let (guard, tools, pane) = typing_fixture("run").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    let baseline_clients = client_count(guard.server()).await;
    let finished = json(
        tools
            .run_command(
                args(serde_json::json!({
                    "pane": pane,
                    "command": "printf retained-output; exit 3",
                    "seconds": 20
                })),
                CancellationToken::new(),
                tmux_mcp::Reporter::none(),
            )
            .await
            .expect("command runs"),
    );
    assert_eq!(finished["outcome"], "completed");
    assert_eq!(finished["exit_status"], 3);
    assert_eq!(finished["bytes"], b"retained-output".len());
    assert_eq!(finished["truncated"], false);
    assert!(
        finished["output"]
            .as_str()
            .expect("output")
            .contains("retained-output")
    );

    for (outcome, seconds, cancel) in [("cancelled", 60, true), ("deadline", 1, false)] {
        let cancelled = CancellationToken::new();
        let (request, release) = waiting_run(
            guard.server(),
            &tools,
            &pane,
            &format!("mcp-run-{outcome}"),
            seconds,
            cancelled.clone(),
        )
        .await;
        if cancel {
            cancelled.cancel();
        }
        let stopped = json(request.await.expect("request joins").expect("run answers"));
        assert_eq!(stopped["outcome"], outcome);
        assert_eq!(
            clients_settle(guard.server(), baseline_clients + 1).await,
            baseline_clients + 1,
            "{outcome} keeps the watcher until completion proof"
        );
        let refusal = tools
            .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
            .await
            .err()
            .expect("the interrupted command still reserves the pane")
            .into_error_data();
        assert_active_run(&refusal, outcome);
        signal_channel(guard.server(), &release).await;
        assert_eq!(
            clients_settle(guard.server(), baseline_clients).await,
            baseline_clients,
            "{outcome} reaps the watcher before reservation release"
        );
        prompt_ready(guard.server(), &pane).await;
    }
    let silent = run_view(&tools, &pane, "true").await;
    assert_eq!(silent["exit_status"], 0);
    assert_eq!(silent["bytes"], 0);
    assert_eq!(silent["truncated"], false);
    assert!(
        !json(tools.list_panes().await.expect("server still answers"))["panes"]
            .as_array()
            .expect("pane list")
            .is_empty()
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// A run that outlives its deadline keeps its pane reserved, and the recovery
/// the README prescribes has to reach it: `C-c` alone passes the reservation,
/// the frame survives the interrupt to report completion, and the pane is
/// free for the next run. Before this the interrupt was refused, and when it
/// did land the whole frame died without a marker, reserving the pane until
/// it closed.
#[tokio::test]
async fn an_interrupt_ends_a_run_that_outlived_its_deadline() {
    for (shell, flags) in [
        ("/bin/sh", None),
        ("/bin/bash", Some("--noprofile --norc")),
        ("/bin/zsh", Some("-f")),
    ] {
        if !std::path::Path::new(shell).is_file() {
            continue;
        }
        let shell_name = shell.rsplit('/').next().expect("shell basename");
        let (guard, tools, pane) = typing_fixture(&format!("interrupt-{shell_name}")).await;
        let Some(guard) = support::control_fixture(guard).await else {
            return;
        };
        if let Some(flags) = flags {
            pane_handle(guard.server(), &pane)
                .await
                .respawn(
                    Some(&format!("exec {shell} {flags}")),
                    libtmux::tokio::Respawn::Replacing,
                )
                .await
                .expect("fixture pane changes shell");
            libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
                pane_handle(guard.server(), &pane)
                    .await
                    .current_command()
                    .is_some_and(|command| command.as_bytes() == shell_name.as_bytes())
            })
            .await
            .unwrap_or_else(|_| panic!("{shell_name} becomes the foreground shell"));
            prompt_ready(guard.server(), &pane).await;
        }
        let baseline = client_count(guard.server()).await;
        // `sleep`, not `tmux wait-for`: a tmux command client ignores SIGINT.
        let started = format!("mcp-interrupt-{shell_name}-started");
        let request = tokio::spawn({
            let tools = tools.clone();
            let pane = pane.clone();
            let command = format!("tmux wait-for -S {started}; sleep 30");
            async move {
                tools
                    .run_command(
                        args(serde_json::json!({
                            "pane": pane,
                            "command": command,
                            "seconds": 1
                        })),
                        CancellationToken::new(),
                        tmux_mcp::Reporter::none(),
                    )
                    .await
                    .map_err(tmux_mcp::ToolError::into_error_data)
            }
        });
        await_channel(guard.server(), &started).await;
        let stopped = json(request.await.expect("request joins").expect("run answers"));
        assert_eq!(stopped["outcome"], "deadline", "{shell_name}");
        let refused = tools
            .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
            .await
            .err()
            .expect("other input waits for the run")
            .into_error_data();
        assert_active_run(&refused, shell_name);

        tools
            .send_keys(args(serde_json::json!({"pane": pane, "keys": ["C-c"]})))
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "{shell_name}: the interrupt was refused: {}",
                    error.into_error_data()
                )
            });
        assert_eq!(
            clients_settle(guard.server(), baseline).await,
            baseline,
            "{shell_name}: the interrupted run never proved its completion"
        );
        libtmux::tokio::test::retry_until(Duration::from_secs(5), async || {
            tools
                .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
                .await
                .is_ok()
        })
        .await
        .unwrap_or_else(|_| panic!("{shell_name}: the reservation outlived the run"));
        prompt_ready(guard.server(), &pane).await;
        assert_eq!(
            run_view(&tools, &pane, "true").await["exit_status"],
            0,
            "{shell_name}"
        );

        guard.shutdown().await.expect("tmux fixture shuts down");
    }
}

/// A command that ignores both interrupts still leaves an escape short of
/// teardown: respawning the pane replaces the shell that ran the frame, and
/// the new process is the proof the run is over.
#[tokio::test]
async fn respawning_releases_a_run_that_ignores_interrupts() {
    let (guard, tools, pane) = typing_fixture("interrupt-ignored").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    let started = "mcp-interrupt-ignored-started";
    let request = tokio::spawn({
        let tools = tools.clone();
        let pane = pane.clone();
        async move {
            tools
                .run_command(
                    args(serde_json::json!({
                        "pane": pane,
                        "command": format!("trap '' INT QUIT; tmux wait-for -S {started}; sleep 30"),
                        "seconds": 1
                    })),
                    CancellationToken::new(),
                    tmux_mcp::Reporter::none(),
                )
                .await
                .map_err(tmux_mcp::ToolError::into_error_data)
        }
    });
    await_channel(guard.server(), started).await;
    let stopped = json(request.await.expect("request joins").expect("run answers"));
    assert_eq!(stopped["outcome"], "deadline");
    tools
        .send_keys(args(serde_json::json!({"pane": pane, "keys": ["C-c"]})))
        .await
        .expect("an interrupt passes the reservation");

    let respawned = call_tool(
        tools.clone(),
        "respawn_pane",
        serde_json::json!({"pane": pane, "kill_first": true}),
    )
    .await;
    assert_ne!(respawned.is_error, Some(true), "{respawned:?}");
    libtmux::tokio::test::retry_until(Duration::from_secs(5), async || {
        tools
            .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
            .await
            .is_ok()
    })
    .await
    .expect("respawning released the reservation");
    prompt_ready(guard.server(), &pane).await;
    assert_eq!(run_view(&tools, &pane, "true").await["exit_status"], 0);

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// A server that exited is an answer about its panes, not a fault.
///
/// The settlement test above reaches this branch only when tmux declines to
/// retain a `remain-on-exit` pane, which is rare and racy: it fired once in CI
/// against code that had passed the same job minutes earlier. So the branch is
/// proven here instead, by removing the server outright, which puts
/// `list-panes` in exactly the state the race produces.
#[tokio::test]
async fn real_tmux_compat_a_pane_query_survives_its_server_exiting() {
    let (guard, _tools, pane) = typing_fixture("pane-fate-server-exit").await;
    assert!(
        matches!(pane_fate(guard.server(), &pane).await, PaneFate::Listed),
        "the fixture pane is listed while the server runs"
    );

    let outcome = guard
        .server()
        .cmd(Command::new("kill-server"))
        .await
        .expect("kill-server runs");
    assert!(outcome.success(), "{outcome:?}");
    libtmux::tokio::test::retry_until(Duration::from_secs(5), async || {
        guard.server().panes().await.is_err()
    })
    .await
    .expect("the server stops answering");

    assert!(
        matches!(
            pane_fate(guard.server(), &pane).await,
            PaneFate::ServerExited
        ),
        "an exited server reports the pane gone rather than panicking"
    );

    guard
        .shutdown()
        .await
        .expect("the fixture shuts down after its server exited");
}

#[tokio::test]
async fn real_tmux_compat_dead_pane_settles_an_interrupted_run() {
    let (guard, tools, pane) = typing_fixture("run-dead-settlement").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    let baseline_clients = client_count(guard.server()).await;
    let configured = guard
        .server()
        .cmd(
            Command::new("set-option")
                .arg("-p")
                .arg("-t")
                .arg(&pane)
                .arg("remain-on-exit")
                .arg("on"),
        )
        .await
        .expect("remain-on-exit setting runs");
    assert!(configured.success(), "remain-on-exit is enabled");

    let stopped = json(
        tools
            .run_command(
                // The budget has to outlast the shell acknowledgement, not
                // just the command. `kill -KILL $$` leaves no completion
                // marker either way, so the deadline still fires; a budget
                // too tight for the handshake reports `no_shell` instead,
                // which is a true answer to a different question.
                args(serde_json::json!({
                    "pane": pane,
                    "command": "kill -KILL $$",
                    "seconds": 5
                })),
                CancellationToken::new(),
                tmux_mcp::Reporter::none(),
            )
            .await
            .expect("the interrupted run answers"),
    );
    // `kill -KILL $$` races its own frame, and all three settlements are
    // true observations of the same event. `remain-on-exit` keeps the pane,
    // so the budget can expire first and the answer is `deadline`. The shell
    // is gone, so the pane has "stopped writing for good" and `pane_closed`
    // is equally correct. And the kill can beat the opening marker out of the
    // pane, leaving nothing for the watcher to have seen, which is
    // `no_shell`. Each of the three has been observed here: `deadline` and
    // `pane_closed` against tmux 3.2a, `no_shell` on Linux CI.
    //
    // So the settlement *kind* is not what this test can pin down. What it
    // exists to catch is a run that never settles at all, and the two
    // invariants below, which hold whichever way the race went: the pane's
    // reservation is released, and the stalled watcher is dropped. A hang
    // still fails, because the call would not return.
    let outcome = stopped["outcome"].as_str().expect("run outcome");
    assert!(
        matches!(outcome, "deadline" | "pane_closed" | "no_shell"),
        "an interrupted run must settle, got {outcome}"
    );
    // tmux 3.2a sometimes drops the pane instead of retaining it once the
    // run's control-mode watcher is attached. Bare 3.2a keeps it twenty times
    // out of twenty under the same `remain-on-exit`, so this is the watcher
    // meeting an old server, not the option. Both worlds are checked rather
    // than assumed: a pane that survives must report its dead process, and a
    // pane that did not must have been reported as closed instead of the run
    // claiming it merely ran out of time.
    let fate = pane_fate(guard.server(), &pane).await;
    if !matches!(fate, PaneFate::Listed) {
        assert_ne!(
            outcome, "deadline",
            "a pane that went away must not be reported as a deadline"
        );
        // The watcher invariant is only assertable while there is a server to
        // count clients on. When the pane took the daemon with it the watcher
        // cannot have outlived it, which settles the same question more
        // strongly than the count could, and `client_count` would read 0
        // against a live baseline and fail a true case.
        if matches!(fate, PaneFate::Dropped) {
            assert_eq!(
                clients_settle(guard.server(), baseline_clients).await,
                baseline_clients,
                "a closed pane still drops the stalled watcher"
            );
        }
        // Still shut the fixture down either way: `TestServer::shutdown`
        // drains the local executor and reaps the daemon and its socket, and
        // none of that asks tmux anything.
        guard.shutdown().await.expect("tmux fixture shuts down");
        return;
    }

    libtmux::tokio::test::retry_until(Duration::from_secs(3), async || {
        pane_handle(guard.server(), &pane).await.is_dead()
    })
    .await
    .expect("the retained pane reports its dead process");

    libtmux::tokio::test::retry_until(Duration::from_secs(3), async || {
        tools
            .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
            .await
            .err()
            .and_then(|error| error.into_error_data().data)
            .is_some_and(|data| data["kind"] == "invalid_input")
    })
    .await
    .expect("dead-pane proof releases the active-run reservation");
    assert_eq!(
        clients_settle(guard.server(), baseline_clients).await,
        baseline_clients,
        "dead-pane proof drops the stalled watcher"
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn run_requires_a_known_posix_shell_before_watcher_setup() {
    let (guard, tools, pane) = typing_fixture("run-known-shell").await;
    let mut target = pane_handle(guard.server(), &pane).await;
    target
        .respawn(Some("exec cat"), libtmux::tokio::Respawn::Replacing)
        .await
        .expect("the pane enters an input-reading non-shell");
    libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
        target.refresh().await.is_ok_and(|pane| {
            pane.current_command()
                .is_some_and(|value| value.as_bytes().ends_with(b"cat"))
        })
    })
    .await
    .expect("cat becomes the foreground program");
    let baseline_clients = client_count(guard.server()).await;

    let error = run_error(&tools, &pane, "printf should-not-run").await;

    assert_eq!(error.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    assert_eq!(
        error.data.expect("typed shell refusal")["kind"],
        "invalid_input"
    );
    assert!(
        error.message.contains("POSIX-compatible"),
        "{}",
        error.message
    );
    assert_eq!(client_count(guard.server()).await, baseline_clients);
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn active_run_reservation_is_process_wide_and_guards_all_input() {
    let (guard, first, pane) = typing_fixture("run-reservation").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    let second = bare_tools(guard.server());
    let (running, release) = waiting_run(
        guard.server(),
        &first,
        &pane,
        "mcp-run-reservation",
        10,
        CancellationToken::new(),
    )
    .await;

    let sent = second
        .send_keys(args(serde_json::json!({"pane": pane, "text": ""})))
        .await;
    let pasted = second
        .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
        .await;
    let overlapping = second
        .run_command(
            args(serde_json::json!({"pane": pane, "command": "true", "seconds": 1})),
            CancellationToken::new(),
            tmux_mcp::Reporter::none(),
        )
        .await;

    signal_channel(guard.server(), &release).await;
    let first_view = json(
        running
            .await
            .expect("first request joins")
            .expect("first run answers"),
    );
    assert_eq!(first_view["exit_status"], 0);

    for (operation, result) in [
        ("send", sent.map(|_| ())),
        ("paste", pasted.map(|_| ())),
        ("run", overlapping.map(|_| ())),
    ] {
        assert_active_run(
            &result
                .expect_err("active run guards every pane-input route")
                .into_error_data(),
            operation,
        );
    }

    prompt_ready(guard.server(), &pane).await;
    assert_eq!(run_view(&second, &pane, "true").await["exit_status"], 0);
    guard.shutdown().await.expect("tmux fixture shuts down");
}

async fn assert_input_reservation_blocks_run(operation: GuardedDispatch) {
    let logged = LoggedTmux::new();
    let guard = TestServer::builder()
        .tmux_executable(&logged.executable)
        .start()
        .await
        .expect("logging tmux starts");
    if matches!(operation, GuardedDispatch::Paste)
        && !support::supports(
            guard.server(),
            &libtmux::tokio::since::NAMED_BUFFER_IDENTITY,
        )
        .await
    {
        guard
            .shutdown()
            .await
            .expect("ineligible paste fixture closes");
        return;
    }
    let tools = bare_tools(guard.server());
    tools
        .create_session(args(serde_json::json!({
            "name": format!("{}-run-race", operation.name())
        })))
        .await
        .expect("session is created");
    let pane = panes(&tools).await[0]["id"]
        .as_str()
        .expect("pane id")
        .to_owned();
    prompt_ready(guard.server(), &pane).await;
    let mut barrier = logged.hold_next(operation.tmux_command());
    let run_started = format!("mcp-{}-race-run-started", operation.name());
    let release_run = format!("mcp-{}-race-run-release", operation.name());

    let input = operation.start(tools.clone(), pane.clone());
    barrier.wait().await;
    let running = tokio::spawn({
        let tools = tools.clone();
        let pane = pane.clone();
        let run_started = run_started.clone();
        let release_run = release_run.clone();
        async move {
            tools
                .run_command(
                    args(serde_json::json!({
                        "pane": pane,
                        "command": format!(
                            "tmux wait-for -S {run_started}; tmux wait-for {release_run}"
                        ),
                        "seconds": 10
                    })),
                    CancellationToken::new(),
                    tmux_mcp::Reporter::none(),
                )
                .await
        }
    });
    let raced = guard
        .server()
        .wait_for_channel(&run_started, Duration::from_millis(500))
        .await
        .expect("run-start channel wait answers")
        == libtmux::tokio::ChannelWait::Signalled;

    barrier.release();
    signal_channel(guard.server(), &release_run).await;
    let input = input.await.expect("input request joins");
    let run = running.await.expect("run request joins");
    input.expect("the reserved input completes");

    assert!(
        !raced,
        "the racing run reached the {}-owned pane",
        operation.name()
    );
    assert_active_run(
        &run.err()
            .expect("the input reservation refuses the racing run")
            .into_error_data(),
        &format!("run racing a {}", operation.name()),
    );
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn send_reservation_blocks_a_run_until_dispatch() {
    assert_input_reservation_blocks_run(GuardedDispatch::Send).await;
}

#[tokio::test]
async fn paste_reservation_blocks_a_run_until_dispatch() {
    assert_input_reservation_blocks_run(GuardedDispatch::Paste).await;
}

#[tokio::test]
async fn run_uses_exactly_two_complete_input_checkpoints() {
    let logged = LoggedTmux::new();
    let guard = TestServer::builder()
        .tmux_executable(&logged.executable)
        .start()
        .await
        .expect("logging tmux starts");
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    let tools = bare_tools(guard.server());
    tools
        .create_session(args(serde_json::json!({"name": "two-run-checkpoints"})))
        .await
        .expect("session is created");
    let pane = panes(&tools).await[0]["id"]
        .as_str()
        .expect("pane id")
        .to_owned();
    prompt_ready(guard.server(), &pane).await;
    logged.clear();

    assert_eq!(run_view(&tools, &pane, "true").await["exit_status"], 0);

    assert_eq!(
        logged.command_dispatches("list-clients"),
        2,
        "the operation performs exactly two complete attention checkpoints"
    );
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn uncertain_dispatch_keeps_the_run_reserved_until_proven() {
    let (guard, normal, pane) = typing_fixture("run-uncertain-reservation").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    let accepted = "mcp-run-uncertain-accepted";
    let acknowledge = "mcp-run-uncertain-acknowledge";
    let started = "mcp-run-uncertain-started";
    let release = "mcp-run-uncertain-release";
    guard
        .server()
        .set_hook(
            "after-send-keys",
            format!(
                "if-shell -F '#{{==:#{{hook_flag_l}},1}}' \
                 'wait-for -S {accepted}; wait-for {acknowledge}'"
            ),
        )
        .await
        .expect("the dispatch acknowledgement is held");
    let executable = guard
        .server()
        .resolved_tmux_executable()
        .expect("fixture tmux resolves");
    let short = Server::builder()
        .tmux_executable(executable)
        .socket_path(guard.server().socket_path())
        .default_timeout(Duration::from_millis(500))
        .build()
        .expect("short-timeout route builds");
    let short_tools = bare_tools(&short);
    let baseline_clients = client_count(guard.server()).await;

    let error = short_tools
        .run_command(
            args(serde_json::json!({
                "pane": pane,
                "command": format!(
                    "tmux wait-for -S {started}; tmux wait-for {release}"
                ),
                "seconds": 5
            })),
            CancellationToken::new(),
            tmux_mcp::Reporter::none(),
        )
        .await
        .err()
        .expect("the accepted send times out before acknowledgement")
        .into_error_data();
    assert_eq!(
        error.data.expect("typed uncertain dispatch")["kind"],
        "dispatch_unknown"
    );
    await_channel(guard.server(), accepted).await;
    signal_channel(guard.server(), acknowledge).await;
    await_channel(guard.server(), started).await;
    let refusal = normal
        .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
        .await
        .err()
        .expect("uncertain delivery reserves the pane")
        .into_error_data();
    assert_active_run(&refusal, "paste after uncertain dispatch");

    signal_channel(guard.server(), release).await;
    libtmux::tokio::test::retry_until(Duration::from_secs(3), async || {
        normal
            .paste_text(args(serde_json::json!({"pane": pane, "text": ""})))
            .await
            .is_ok()
    })
    .await
    .expect("the completion proof releases the pane");
    assert_eq!(client_count(guard.server()).await, baseline_clients);
    guard
        .server()
        .unset_hook("after-send-keys")
        .await
        .expect("the dispatch hook is removed");
    drop(short_tools);
    short
        .shutdown()
        .await
        .expect("short-timeout route shuts down");
    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn run_refuses_initial_input_before_watcher_setup() {
    for boundary in ["cohort", "caller"] {
        let (guard, bare, source) = typing_fixture(&format!("run-initial-{boundary}")).await;
        let (tools, expected_kind) = if boundary == "cohort" {
            let peer = split(guard.server(), &source).await;
            prompt_ready(guard.server(), &peer).await;
            set_window_synchronized(guard.server(), &source, true).await;
            (bare, "invalid_input")
        } else {
            (
                caller_tools(guard.server(), &source).await,
                "self_protection",
            )
        };
        guard
            .server()
            .set_hook(
                "client-attached",
                "set-option -g @mcp-initial-watcher attached",
            )
            .await
            .expect("watcher hook is installed");
        let baseline_clients = client_count(guard.server()).await;
        let channel = format!("mcp-initial-run-{boundary}");

        let error = run_error(&tools, &source, &format!("tmux wait-for -S {channel}")).await;

        assert_eq!(
            error.data.as_ref().expect("typed refusal")["kind"],
            expected_kind,
            "{boundary}"
        );
        assert_eq!(client_count(guard.server()).await, baseline_clients);
        assert_eq!(
            guard
                .server()
                .typed_global_option("@mcp-initial-watcher")
                .await
                .expect("hook record is read"),
            None,
            "{boundary}: the initial guard runs before watcher attachment"
        );
        assert_channel_quiet(guard.server(), &channel).await;
        guard.shutdown().await.expect("tmux fixture shuts down");
    }
}

#[tokio::test]
async fn run_rechecks_state_immediately_before_dispatch() {
    for transition in ["cohort", "mode", "shell", "placement"] {
        let name = format!("run-final-{transition}");
        let (guard, tools, source) = typing_fixture(&name).await;
        let Some(guard) = support::control_fixture(guard).await else {
            return;
        };
        let source_handle = pane_handle(guard.server(), &source).await;
        let hook = match transition {
            "cohort" => {
                let peer = split(guard.server(), &source).await;
                prompt_ready(guard.server(), &peer).await;
                format!(
                    "set-option -w -t {} synchronize-panes on",
                    source_handle.window_id()
                )
            }
            "mode" => format!("copy-mode -t {source}"),
            "shell" => format!("respawn-pane -k -t {source} 'exec cat'"),
            "placement" => format!(
                "move-window -s {} -t {}:7",
                source_handle.window_id(),
                source_handle.session_id()
            ),
            _ => unreachable!(),
        };
        guard
            .server()
            .set_hook("client-attached", hook)
            .await
            .expect("transition hook is installed");
        let baseline_clients = client_count(guard.server()).await;
        let channel = format!("mcp-final-{transition}");

        let error = run_error(&tools, &source, &format!("tmux wait-for -S {channel}")).await;

        assert_eq!(
            error.data.as_ref().expect("typed refusal")["kind"],
            "invalid_input",
            "{transition}"
        );
        if transition == "shell" {
            assert!(error.message.contains("POSIX-compatible"), "{error}");
        }
        assert_eq!(
            clients_settle(guard.server(), baseline_clients).await,
            baseline_clients,
            "{transition}: final refusal closes the watcher"
        );
        assert_channel_quiet(guard.server(), &channel).await;
        guard.shutdown().await.expect("tmux fixture shuts down");
    }
}

#[tokio::test]
async fn run_reports_phase_aware_source_disappearance() {
    let (guard, tools, source) = typing_fixture("run-disappearance").await;
    if support::supports_control(guard.server()).await {
        split(guard.server(), &source).await;
        guard
            .server()
            .set_hook("client-attached", format!("kill-pane -t {source}"))
            .await
            .expect("transition hook is installed");
        let baseline_clients = client_count(guard.server()).await;

        let final_error = tools
            .run_command(
                args(serde_json::json!({
                    "pane": source,
                    "command": "printf should-not-run",
                    "seconds": 2
                })),
                CancellationToken::new(),
                tmux_mcp::Reporter::none(),
            )
            .await
            .err()
            .expect("a pane killed after the initial checkpoint is refused")
            .into_error_data();
        let final_detail = final_error.data.expect("transition detail");
        assert_eq!(final_error.code, rmcp::model::ErrorCode::INTERNAL_ERROR);
        assert_eq!(final_detail["kind"], "object_gone");
        assert_eq!(final_detail["retryable"], false);
        assert_eq!(final_detail["stale"], true);
        assert_eq!(
            clients_settle(guard.server(), baseline_clients).await,
            baseline_clients,
            "the prepared watcher is closed"
        );
    }

    let initial_error = tools
        .run_command(
            args(serde_json::json!({
                "pane": "%4294967295",
                "command": "printf unknown",
                "seconds": 2
            })),
            CancellationToken::new(),
            tmux_mcp::Reporter::none(),
        )
        .await
        .err()
        .expect("an initially unknown pane is caller input")
        .into_error_data();
    assert_eq!(initial_error.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    assert_eq!(
        initial_error.data.expect("caller detail")["kind"],
        "object_gone"
    );
    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// The raw bytes here cannot be a filename on macOS.
///
/// APFS and HFS+ reject a name that is not valid UTF-8, so the fixture fails
/// with `EILSEQ` before the transport is reached. A control byte would be
/// portable but would change the assertion: those are exactly what
/// `pane_input_rejects_terminal_control_in_the_socket_route` requires the
/// route to refuse, and this test requires it to succeed. So the case needs
/// a byte that is neither ASCII-control nor valid UTF-8, which is the one
/// macOS will not store.
#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn run_transport_preserves_raw_executable_and_socket_paths() {
    let mut files = RawServerFiles::create(b"tmux-\'\xff", b"socket-\'\xfe");
    let (bootstrap, pane) = files.start("raw-transport").await;
    if !support::supports_control(&bootstrap).await {
        files.shutdown(&bootstrap).await;
        return;
    }
    let route = files.route();
    let result = run_view(&bare_tools(&route), &pane, "printf RAW-TRANSPORT; false").await;

    assert_eq!(
        route
            .resolved_tmux_executable()
            .expect("raw executable resolves")
            .as_os_str()
            .as_bytes(),
        files.executable.as_os_str().as_bytes()
    );
    assert_eq!(
        route.socket_path().as_os_str().as_bytes(),
        files.socket.as_os_str().as_bytes()
    );
    assert_eq!(result["exit_status"], 1, "{result}");
    assert!(
        result["output"]
            .as_str()
            .expect("output")
            .contains("RAW-TRANSPORT")
    );
    files.shutdown(&bootstrap).await;
}

async fn assert_terminal_control_route_is_preflight_failure(
    executable_name: &[u8],
    socket_name: &[u8],
    case: &str,
) {
    let mut files = RawServerFiles::create(executable_name, socket_name);
    let (bootstrap, pane) = files.start(&format!("route-control-{case}")).await;
    let tools = bare_tools(&files.route());
    bootstrap
        .set_hook(
            "client-attached",
            "set-option -g @mcp-route-watcher attached",
        )
        .await
        .expect("watcher attachment is observable");
    bootstrap
        .set_hook(
            "after-display-message",
            "set-option -g @mcp-route-display seen",
        )
        .await
        .expect("display transport is observable");
    let baseline_clients = client_count(&bootstrap).await;
    let bootstrap_tools = bare_tools(&bootstrap);
    let screen = pane_screen(&bootstrap_tools, &pane).await;
    let channel = format!("mcp-route-control-{case}");

    let error = run_error(&tools, &pane, &format!("tmux wait-for -S {channel}")).await;

    assert_eq!(error.code, rmcp::model::ErrorCode::INTERNAL_ERROR);
    assert_eq!(error.data.expect("typed refusal")["kind"], "unreachable");
    assert_eq!(client_count(&bootstrap).await, baseline_clients);
    assert_eq!(
        bootstrap
            .typed_global_option("@mcp-route-watcher")
            .await
            .expect("watcher record is read"),
        None,
        "{case}: route validation precedes watcher attachment"
    );
    assert_eq!(
        bootstrap
            .typed_global_option("@mcp-route-display")
            .await
            .expect("display record is read"),
        None,
        "{case}: no completion display payload ran"
    );
    assert_eq!(pane_screen(&bootstrap_tools, &pane).await, screen);
    assert_channel_quiet(&bootstrap, &channel).await;
    files.shutdown(&bootstrap).await;
}

#[tokio::test]
async fn run_rejects_terminal_control_in_the_executable_route() {
    assert_terminal_control_route_is_preflight_failure(b"tmux-\x03", b"socket", "executable").await;
}

#[tokio::test]
async fn run_rejects_terminal_control_in_the_socket_route() {
    assert_terminal_control_route_is_preflight_failure(b"tmux", b"socket-\x03", "socket").await;
}

#[tokio::test]
async fn pane_input_rejects_terminal_control_in_the_socket_route() {
    let mut files = RawServerFiles::create(b"tmux", b"socket-\x03");
    let (bootstrap, pane) = files.start("input-route-control").await;
    let bootstrap_tools = bare_tools(&bootstrap);
    let before = pane_screen(&bootstrap_tools, &pane).await;

    let error = bare_tools(&files.route())
        .paste_text(args(serde_json::json!({
            "pane": pane,
            "text": "blocked-route"
        })))
        .await
        .err()
        .expect("pane input rejects a terminal-control socket")
        .into_error_data();

    assert_eq!(error.data.expect("typed refusal")["kind"], "decode");
    assert_eq!(pane_screen(&bootstrap_tools, &pane).await, before);
    assert!(
        bootstrap
            .buffer_names()
            .await
            .expect("buffers list")
            .is_empty()
    );
    files.shutdown(&bootstrap).await;
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one pane must retain state across the framing cases"
)]
async fn run_framing_preserves_parent_shell_state_and_status() {
    let (guard, tools, pane) = typing_fixture("run-frame-state").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    send_and_wait(
        &tools,
        guard.server(),
        &pane,
        "set -- original-positional; readonly __tmux_mcp=parent; readonly __tmux_mcp_status=parent; readonly MCP_PARENT_PWD=$PWD",
        "mcp-frame-state-ready",
    )
    .await;

    let changed = run_view(
        &tools,
        &pane,
        "printf 'POS:%s' \"$1\"; cd /; export MCP_FRAME_CHILD=changed; false",
    )
    .await;
    assert_eq!(changed["outcome"], "completed");
    assert_eq!(changed["exit_status"], 1);
    assert!(
        changed["output"]
            .as_str()
            .expect("output")
            .contains("POS:original-positional")
    );

    let parent = run_view(
        &tools,
        &pane,
        "test \"$PWD\" = \"$MCP_PARENT_PWD\"; printf 'STATE:%s:%s:%s' \"$1\" \"$__tmux_mcp\" \"${MCP_FRAME_CHILD-unset}\"",
    )
    .await;
    assert_eq!(parent["exit_status"], 0);
    assert!(
        parent["output"]
            .as_str()
            .expect("output")
            .contains("STATE:original-positional:parent:unset")
    );

    let exited = run_view(&tools, &pane, "exit 7").await;
    assert_eq!(exited["outcome"], "completed");
    assert_eq!(exited["exit_status"], 7);
    let trailing = run_view(&tools, &pane, "printf COMMENT # valid trailing comment").await;
    assert_eq!(trailing["exit_status"], 0);
    assert!(
        trailing["output"]
            .as_str()
            .expect("output")
            .contains("COMMENT")
    );
    let invalid = run_view(&tools, &pane, "if then").await;
    assert_eq!(invalid["outcome"], "completed");
    assert_ne!(invalid["exit_status"], 0);
    let defined = run_view(&tools, &pane, "printf() { :; }; trap ':' 0; false").await;
    assert_eq!(defined["exit_status"], 1);

    send_and_wait(
        &tools,
        guard.server(),
        &pane,
        "stty -onlcr",
        "mcp-frame-lf-ready",
    )
    .await;
    let lf = run_view(&tools, &pane, "printf LF").await;
    assert_eq!(lf["exit_status"], 0);
    assert!(lf["output"].as_str().expect("output").contains("LF"));
    send_and_wait(
        &tools,
        guard.server(),
        &pane,
        "stty onlcr",
        "mcp-frame-crlf-ready",
    )
    .await;

    let executable = guard
        .server()
        .resolved_tmux_executable()
        .expect("fixture tmux resolves");
    let executable = executable
        .to_str()
        .expect("fixture path supports a shell alias");
    send_and_wait(
        &tools,
        guard.server(),
        &pane,
        &format!("printf() {{ :; }}; command() {{ :; }}; alias printf=: command=: {executable}=:"),
        "mcp-frame-shadows-ready",
    )
    .await;
    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "cd /; PATH=/libtmux-mcp-missing; echo MCP-DRIFT-READY",
            "enter": true
        })))
        .await
        .expect("pane launch context is changed");
    libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
        pane_screen(&tools, &pane).await.contains("MCP-DRIFT-READY")
    })
    .await
    .expect("pane launch-context drift is visible");
    let shadowed = run_view(&tools, &pane, "/usr/bin/printf BODY; false").await;
    assert_eq!(shadowed["outcome"], "completed");
    assert_eq!(shadowed["exit_status"], 1);
    assert!(
        shadowed["output"]
            .as_str()
            .expect("output")
            .contains("BODY")
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn run_frame_preserves_inherited_xtrace_without_frame_trace() {
    let (guard, tools, pane) = typing_fixture("run-frame-xtrace").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    let executable = guard
        .server()
        .resolved_tmux_executable()
        .expect("fixture tmux resolves");
    let executable = executable.as_os_str().to_string_lossy().into_owned();
    let socket = guard
        .server()
        .socket_path()
        .as_os_str()
        .to_string_lossy()
        .into_owned();

    for (name, enable_errexit) in [("x", false), ("xe", true)] {
        let options = if enable_errexit {
            "set -ex"
        } else {
            "set +e; set -x"
        };
        send_and_wait(
            &tools,
            guard.server(),
            &pane,
            &format!("PS4='MCP-USER-TRACE-{name}:'; {options}"),
            &format!("mcp-frame-{name}-ready"),
        )
        .await;
        let command = if enable_errexit {
            "case $- in *x*) printf XSEEN;; *) printf XLOST;; esac; printf BODY; false; printf AFTER"
        } else {
            "case $- in *x*) printf XSEEN;; *) printf XLOST;; esac; printf BODY; false"
        };
        let result = run_view(&tools, &pane, command).await;
        let output = result["output"].as_str().expect("output");
        assert_eq!(result["outcome"], "completed", "{name}: {result}");
        assert_eq!(result["exit_status"], 1, "{name}: {result}");
        assert!(output.contains("MCP-USER-TRACE"), "{name}: {output:?}");
        assert!(output.contains("XSEEN"), "{name}: {output:?}");
        assert!(output.contains("BODY"), "{name}: {output:?}");
        if enable_errexit {
            assert!(!output.contains("AFTER"), "{name}: {output:?}");
        }
        for forbidden in [
            "set +e",
            "set -e",
            "set --",
            "run-shell",
            "eval ",
            executable.as_str(),
            socket.as_str(),
        ] {
            assert!(
                !output.contains(forbidden),
                "{name}: leaked {forbidden:?} in {output:?}"
            );
        }

        send_and_wait(
            &tools,
            guard.server(),
            &pane,
            "case $- in *x*) :;; *) false;; esac; set +ex",
            &format!("mcp-frame-{name}-parent-x"),
        )
        .await;
    }

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one shell must retain traps and options across every command outcome"
)]
async fn run_frame_preserves_inherited_error_and_debug_traps() {
    for (shell, flags) in [("/bin/bash", "--noprofile --norc"), ("/bin/zsh", "-f")] {
        if !std::path::Path::new(shell).is_file() {
            continue;
        }
        let shell_name = shell.rsplit('/').next().expect("shell basename");
        let (guard, tools, pane) = typing_fixture(&format!("run-frame-traps-{shell_name}")).await;
        let Some(guard) = support::control_fixture(guard).await else {
            return;
        };
        pane_handle(guard.server(), &pane)
            .await
            .respawn(
                Some(&format!("exec {shell} {flags}")),
                libtmux::tokio::Respawn::Replacing,
            )
            .await
            .expect("fixture pane changes shell");
        libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
            pane_handle(guard.server(), &pane)
                .await
                .current_command()
                .is_some_and(|command| command.as_bytes() == shell_name.as_bytes())
        })
        .await
        .unwrap_or_else(|_| panic!("{shell_name} becomes the foreground shell"));
        prompt_ready(guard.server(), &pane).await;

        let debug_action = r#"
if ( : >&8 ) 2>/dev/null; then
    /usr/bin/printf 'MCP-CAPTURE-DEBUG-OUT\n'
    /usr/bin/printf 'MCP-CAPTURE-DEBUG-ERR\n' >&2
fi
/usr/bin/printf 'MCP-DEBUG-OUT:%s:"quoted"\n' "$MCP_TRAP_PHASE"
/usr/bin/printf "MCP-DEBUG-ERR:%s:'quoted'\n" "$MCP_TRAP_PHASE" >&2
"#;
        let error_action = r#"
/usr/bin/printf 'MCP-ERR-OUT:%s:"quoted"\n' "$MCP_TRAP_PHASE"
/usr/bin/printf "MCP-ERR-ERR:%s:'quoted'\n" "$MCP_TRAP_PHASE" >&2
"#;
        let exit_channel = format!("mcp-frame-traps-{shell_name}-exit");
        let exit_action = format!(
            "/usr/bin/printf 'MCP-PARENT-EXIT:{shell_name}\\n'; tmux wait-for -S {exit_channel}"
        );
        send_and_wait(
            &tools,
            guard.server(),
            &pane,
            &format!(
                "MCP_TRAP_PHASE=run; trap {} DEBUG; trap {} ERR; trap {} EXIT; set -e; set -x; set -f",
                shell_quote(OsStr::new(debug_action)),
                shell_quote(OsStr::new(error_action)),
                shell_quote(OsStr::new(&exit_action)),
            ),
            &format!("mcp-frame-traps-{shell_name}-ready"),
        )
        .await;

        for (case, command, expected_status) in [
            (
                "success",
                "if ( : >&8 ) 2>/dev/null || ( : <&9 ) 2>/dev/null; then /usr/bin/printf 'MCP-FD-LEAK\\n'; fi; /usr/bin/printf 'MCP-COMMAND-SUCCESS\\n'",
                Some(0),
            ),
            (
                "failure",
                "false; /usr/bin/printf 'MCP-UNREACHABLE\\n'",
                None,
            ),
            ("syntax", "if then", None),
            ("exit", "exit 23", Some(23)),
        ] {
            let result = run_view(&tools, &pane, command).await;
            let output = result["output"].as_str().expect("run output");
            if let Some(status) = expected_status {
                assert_eq!(result["exit_status"], status, "{shell_name}/{case}");
            } else {
                assert_ne!(result["exit_status"], 0, "{shell_name}/{case}");
            }
            if case == "success" {
                for marker in [
                    "MCP-DEBUG-OUT:run:\"quoted\"",
                    "MCP-DEBUG-ERR:run:'quoted'",
                    "MCP-COMMAND-SUCCESS",
                ] {
                    assert!(
                        output.contains(marker),
                        "{shell_name}: {marker}: {output:?}"
                    );
                }
                assert!(!output.contains("MCP-FD-LEAK"), "{shell_name}: {output:?}");
            }
            if case == "failure" {
                for marker in ["MCP-ERR-OUT:run:\"quoted\"", "MCP-ERR-ERR:run:'quoted'"] {
                    assert!(
                        output.contains(marker),
                        "{shell_name}: {marker}: {output:?}"
                    );
                }
                assert!(
                    !output.contains("MCP-UNREACHABLE"),
                    "{shell_name}: {output:?}"
                );
            }
            assert!(
                !output.contains("MCP-PARENT-EXIT"),
                "{shell_name}/{case}: parent EXIT leaked into child: {output:?}"
            );
            for capture_only in [
                "MCP-CAPTURE-DEBUG-OUT",
                "MCP-CAPTURE-DEBUG-ERR",
                "libtmux-mcp-traps-",
            ] {
                assert!(
                    !output.contains(capture_only),
                    "{shell_name}/{case}: capture output leaked: {output:?}"
                );
            }
            assert_channel_quiet(guard.server(), &exit_channel).await;

            let flags = run_view(
                &tools,
                &pane,
                "case $- in *e*) :;; *) exit 90;; esac; case $- in *x*) :;; *) exit 91;; esac; case $- in *f*) :;; *) exit 92;; esac",
            )
            .await;
            assert_eq!(flags["exit_status"], 0, "{shell_name}/{case}: {flags}");
        }

        let opened = json(
            tools
                .capture_since(args(serde_json::json!({"pane": pane})))
                .await
                .expect("parent-trap tail opens"),
        );
        let cursor = opened["cursor"].as_str().expect("tail cursor").to_owned();
        send_and_wait(
            &tools,
            guard.server(),
            &pane,
            "MCP_TRAP_PHASE=parent; set +e; false; set -e",
            &format!("mcp-frame-traps-{shell_name}-parent"),
        )
        .await;
        let parent = json(
            tools
                .capture_since(args(serde_json::json!({"pane": pane, "cursor": cursor})))
                .await
                .expect("parent-trap tail reads"),
        );
        let parent = parent["text"].as_str().expect("parent-trap text");
        for marker in [
            "MCP-DEBUG-OUT:parent:\"quoted\"",
            "MCP-DEBUG-ERR:parent:'quoted'",
            "MCP-ERR-OUT:parent:\"quoted\"",
            "MCP-ERR-ERR:parent:'quoted'",
        ] {
            assert!(
                parent.contains(marker),
                "{shell_name}: parent trap lost {marker}: {parent:?}"
            );
        }
        tools
            .send_keys(args(serde_json::json!({
                "pane": pane,
                "text": "exit",
                "enter": true
            })))
            .await
            .expect("the parent shell exits");
        await_channel(guard.server(), &exit_channel).await;
        guard.shutdown().await.expect("tmux fixture shuts down");
    }
}

// The wait opens its stream before reading the entry screen. Only a later
// marker exercises the live match instead of present_at_entry.
async fn watch_live_text(
    server: &Server,
    tools: &TmuxTools,
    pane: &str,
    pattern: &str,
    seconds: u64,
) -> tokio::task::JoinHandle<Value> {
    server
        .set_hook("after-capture-pane", "wait-for -S entry-read")
        .await
        .expect("signal after the entry capture");
    let request = args(serde_json::json!({
        "pane": pane,
        "patterns": [pattern],
        "seconds": seconds
    }));
    let tools = tools.clone();
    let waiting = tokio::spawn(async move {
        json(
            tools
                .wait_for_text(
                    request,
                    CancellationToken::new(),
                    tmux_mcp::Reporter::none(),
                )
                .await
                .expect("wait answers"),
        )
    });
    await_channel(server, "entry-read").await;
    server
        .unset_hook("after-capture-pane")
        .await
        .expect("remove the entry capture hook");
    waiting
}

#[tokio::test]
async fn wait_and_cursor_tools_observe_live_output() {
    let (guard, tools, pane) = typing_fixture("observe").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    let opened = json(
        tools
            .capture_since(args(serde_json::json!({"pane": pane})))
            .await
            .expect("tail opens"),
    );
    let cursor = opened["cursor"].as_str().expect("cursor").to_owned();
    let waiting = watch_live_text(guard.server(), &tools, &pane, "live-marker", 20).await;
    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "printf 'live-%s\\n' marker",
            "enter": true
        })))
        .await
        .expect("input is sent");

    let waited = waiting.await.expect("wait joins");
    let observed = libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
        let since = json(
            tools
                .capture_since(args(serde_json::json!({"pane": pane, "cursor": cursor})))
                .await
                .expect("tail reads"),
        );
        since["text"]
            .as_str()
            .is_some_and(|text| text.contains("live-marker"))
    })
    .await;

    guard.shutdown().await.expect("tmux fixture shuts down");
    assert_eq!(waited["outcome"], "matched");
    observed.expect("the cursor also sees the live marker");
}

/// `list_sessions` must not read a session as attached while this server's
/// own `wait_for_text` is the only client there.
///
/// tmux really does count the wait's control connection as an attached
/// client, so the test waits for that raw count to prove the wait is
/// attached before asserting `list_sessions` excludes it -- the property
/// under test is the exclusion, not a delay long enough for a client to
/// show up.
#[tokio::test]
async fn list_sessions_excludes_this_processs_own_observation_client() {
    let (guard, tools, pane) = typing_fixture("watch-excludes-own-client").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };
    let name = "watch-excludes-own-client";

    let listed_before = json(tools.list_sessions().await.expect("sessions"));
    assert_eq!(listed_before["sessions"][0]["attached"], false);

    let waiting = tokio::spawn({
        let tools = tools.clone();
        let pane = pane.clone();
        async move {
            tools
                .wait_for_text(
                    args(serde_json::json!({
                        "pane": pane,
                        "patterns": ["mcp-rs2-11-never-matches"],
                        "seconds": 5
                    })),
                    CancellationToken::new(),
                    tmux_mcp::Reporter::none(),
                )
                .await
        }
    });

    let raw_attached = libtmux::tokio::test::retry_until(Duration::from_secs(3), async || {
        guard
            .server()
            .session(name)
            .await
            .is_ok_and(|session| session.is_some_and(|found| found.is_attached()))
    })
    .await;
    assert!(
        raw_attached.is_ok(),
        "the wait's own control client attaches, which is what tmux itself counts",
    );

    let listed_during = json(tools.list_sessions().await.expect("sessions"));
    assert_eq!(
        listed_during["sessions"][0]["attached"], false,
        "this server's own observation client is not an attached client: {listed_during}",
    );

    waiting
        .await
        .expect("the wait task joins")
        .expect("wait_for_text answers");

    // The other half of D2: excluding this server's own clients must not
    // widen into excluding every client. A foreign control connection this
    // test spawns directly, outside TmuxTools, still reads as attached.
    let executable = guard
        .server()
        .resolved_tmux_executable()
        .expect("fixture tmux resolves");
    let mut foreign = std::process::Command::new(executable)
        .arg("-S")
        .arg(guard.server().socket_path())
        .arg("-C")
        .arg("attach")
        .arg("-t")
        .arg(name)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("a foreign control client starts");

    let listed_with_foreign =
        libtmux::tokio::test::retry_until(Duration::from_secs(5), async || {
            json(
                tools
                    .list_sessions()
                    .await
                    .expect("sessions answers while a foreign client is attached"),
            )["sessions"][0]["attached"]
                == true
        })
        .await;
    let _ = foreign.kill();
    let _ = foreign.wait();
    assert!(
        listed_with_foreign.is_ok(),
        "a genuinely foreign client is not excluded",
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// `send_keys` then `wait_for_text` for a pattern the typed line's own echo
/// already shows must not report `matched`.
///
/// The line is typed without Enter and the wait begins only once the echo is
/// on screen, so the pattern sits on the row still being typed into on every
/// run rather than on whichever runs the shell happened to echo first, and
/// is reported `pending` rather than `present_at_entry`: nothing has
/// run yet.
#[tokio::test]
async fn send_then_wait_does_not_match_the_commands_own_echo() {
    let (guard, tools, pane) = typing_fixture("send-then-wait").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };

    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "echo MCPMARKER",
            "enter": false
        })))
        .await
        .expect("input is sent");
    let server = guard.server();
    libtmux::tokio::test::retry_until(Duration::from_secs(5), async || {
        server
            .cmd(Command::new("capture-pane").arg("-p").arg("-t").arg(&pane))
            .await
            .is_ok_and(|captured| captured.stdout_lossy().contains("MCPMARKER"))
    })
    .await
    .expect("the shell echoes the typed line");

    let waited = json(
        tools
            .wait_for_text(
                args(serde_json::json!({
                    "pane": pane,
                    "patterns": ["MCPMARKER"],
                    "seconds": 5
                })),
                CancellationToken::new(),
                tmux_mcp::Reporter::none(),
            )
            .await
            .expect("wait answers"),
    );
    assert_eq!(
        waited["outcome"], "pending",
        "a pattern only on the row still being typed into is not a match: {waited}",
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// Waiting again for the same marker after submitting it reports the
/// command's own output, not the same `pending` answer as before it ran.
///
/// `echo MCPMARKER2` puts the marker in both the typed line and the line's
/// own output, which is exactly the shape that used to make both waits
/// answer identically: `present_at_entry`/`pending` is a screen-snapshot
/// check with no notion of a row still being typed into, so it could not
/// tell "only the unsubmitted echo" apart from "the command's own output,
/// already printed."
#[tokio::test]
async fn waiting_again_after_submitting_reports_the_output_not_the_echo() {
    let (guard, tools, pane) = typing_fixture("send-then-wait-again").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };

    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "echo MCPMARKER2",
            "enter": false
        })))
        .await
        .expect("input is sent");
    let waited = json(
        tools
            .wait_for_text(
                args(serde_json::json!({
                    "pane": pane,
                    "patterns": ["MCPMARKER2"],
                    "seconds": 5
                })),
                CancellationToken::new(),
                tmux_mcp::Reporter::none(),
            )
            .await
            .expect("wait answers"),
    );
    assert_eq!(waited["outcome"], "pending", "{waited}");

    tools
        .send_keys(args(serde_json::json!({"pane": pane, "enter": true})))
        .await
        .expect("the line is submitted");

    let waited_again = json(
        tools
            .wait_for_text(
                args(serde_json::json!({
                    "pane": pane,
                    "patterns": ["MCPMARKER2"],
                    "seconds": 5
                })),
                CancellationToken::new(),
                tmux_mcp::Reporter::none(),
            )
            .await
            .expect("wait answers"),
    );
    assert_eq!(
        waited_again["outcome"], "present_at_entry",
        "the command genuinely ran, so this is its output, not the unsubmitted echo: {waited_again}",
    );
    let text = waited_again["text"].as_str().expect("text field");
    assert!(
        text.matches("MCPMARKER2").count() >= 2,
        "the report includes both the echoed command line and its own printed output: {text:?}",
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// A pattern that arrives genuinely after the wait attached is still
/// reported `matched`, even though the same text sat unsubmitted on the
/// pending line moments earlier: a later confirmed match must not be
/// swallowed by the earlier pending one.
#[tokio::test]
async fn a_match_after_the_wait_attaches_is_still_reported() {
    let (guard, tools, pane) = typing_fixture("wait-then-submit").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };

    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "echo MCPMARKER3",
            "enter": false
        })))
        .await
        .expect("input is sent");
    libtmux::tokio::test::retry_until(Duration::from_secs(5), async || {
        guard
            .server()
            .cmd(Command::new("capture-pane").arg("-p").arg("-t").arg(&pane))
            .await
            .is_ok_and(|captured| captured.stdout_lossy().contains("MCPMARKER3"))
    })
    .await
    .expect("the shell echoes the typed line");

    let waiting = watch_live_text(guard.server(), &tools, &pane, "submitted-MCPMARKER3", 10).await;
    tools
        .send_keys(args(serde_json::json!({"pane": pane, "enter": true})))
        .await
        .expect("the line is submitted");
    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "echo submitted-MCPMARKER3",
            "enter": true
        })))
        .await
        .expect("a second command runs and prints the awaited marker");

    let waited = waiting.await.expect("wait joins");
    guard.shutdown().await.expect("tmux fixture shuts down");
    assert_eq!(waited["outcome"], "matched", "{waited}");
}

/// Typing a marker without submitting it while a wait is already attached
/// must not report `matched`, even though the kernel's echo of the typed
/// keys is genuinely new output on this connection.
///
/// This is the same trap `send_then_wait_does_not_match_the_commands_own_echo`
/// closes at attach time, reproduced against the stream-reading loop
/// instead of the entry screen: `patterns.first_match` on the accumulated
/// stream bytes alone cannot tell "the pane's own not-yet-submitted line"
/// apart from real output, only a check against the current screen's row
/// still being typed into can.
#[tokio::test]
async fn typing_a_marker_without_submitting_while_a_wait_is_open_is_not_matched() {
    let (guard, tools, pane) = typing_fixture("type-while-waiting").await;
    let Some(guard) = support::control_fixture(guard).await else {
        return;
    };

    let waiting = watch_live_text(guard.server(), &tools, &pane, "MCPMARKER4", 3).await;
    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "echo MCPMARKER4",
            "enter": false
        })))
        .await
        .expect("input is sent, not submitted");

    let waited = waiting.await.expect("wait joins");
    guard.shutdown().await.expect("tmux fixture shuts down");
    assert_eq!(
        waited["outcome"], "deadline",
        "typed but never submitted text must not be reported matched: {waited}",
    );
}

#[tokio::test]
async fn search_snapshot_and_configuration_reads_are_structured() {
    let (guard, tools, pane) = typing_fixture("inspect").await;
    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "echo searchable-marker",
            "enter": true
        })))
        .await
        .expect("ordinary input is sent");
    let target = guard
        .server()
        .pane_by_id(&pane.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        target
            .wait_for_text("searchable-marker", Duration::from_secs(5))
            .await
            .expect("polling capture"),
        libtmux::tokio::PaneWait::Arrived
    );
    guard
        .server()
        .set_global_option("@probe", "configured")
        .await
        .expect("fixture option is set");
    guard
        .server()
        .set_environment("TMUX_MCP_PROBE", "secret-like")
        .await
        .expect("fixture environment is set");

    let found = json(
        tools
            .search_panes(args(serde_json::json!({"pattern": "searchable-marker"})))
            .await
            .expect("search runs"),
    );
    assert!(!found["matches"].as_array().unwrap().is_empty());
    let snapshot = json(
        tools
            .snapshot_pane(args(serde_json::json!({"pane": pane, "max_lines": 5})))
            .await
            .expect("snapshot reads"),
    );
    assert_eq!(snapshot["pane"]["id"], pane);
    let variables = json(
        tools
            .get_tmux_variables(args(serde_json::json!({
                "names": ["pane_id", "session_name"],
                "pane": pane
            })))
            .await
            .expect("tmux variables read"),
    );
    assert_eq!(variables["values"]["pane_id"], pane);
    assert_eq!(variables["values"]["session_name"], "inspect");
    let option = json(
        tools
            .show_option(args(serde_json::json!({
                "name": "@probe",
                "scope": "global-session"
            })))
            .await
            .expect("option reads"),
    );
    assert_eq!(option["value"], "configured");
    let environment = json(
        tools
            .show_environment(args(serde_json::json!({})))
            .await
            .expect("environment reads"),
    );
    assert!(
        environment["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| { entry["name"] == "TMUX_MCP_PROBE" && entry["withheld"] == true })
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn search_panes_and_list_panes_deduplicate_linked_windows() {
    let (guard, tools, pane) = typing_fixture("inspect-primary").await;
    let window_id = guard
        .server()
        .pane_by_id(&pane.parse().unwrap())
        .await
        .unwrap()
        .unwrap()
        .window_id()
        .to_string();
    let _linked_session = guard
        .server()
        .new_session("inspect-secondary")
        .await
        .expect("secondary session creates");
    let outcome = guard
        .server()
        .cmd(
            Command::new("link-window")
                .arg("-s")
                .arg(&window_id)
                .arg("-t")
                .arg("inspect-secondary:9"),
        )
        .await
        .expect("window links into second session");
    assert!(outcome.success(), "{outcome:?}");

    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "printf 'LINKED_%s\\n' $((400 + 41))",
            "enter": true
        })))
        .await
        .expect("marker script runs");
    let target = guard
        .server()
        .pane_by_id(&pane.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        target
            .wait_for_text("LINKED_441", Duration::from_secs(5))
            .await
            .expect("marker appears"),
        libtmux::tokio::PaneWait::Arrived
    );

    let listed = json(tools.list_panes().await.expect("list_panes succeeds"));
    let listed_panes = listed["panes"].as_array().unwrap();
    assert_eq!(listed_panes.len(), 2, "{listed}");
    assert_eq!(
        listed_panes.iter().filter(|row| row["id"] == pane).count(),
        1,
        "{listed}"
    );

    let found = json(
        tools
            .search_panes(args(serde_json::json!({"pattern": "LINKED_441"})))
            .await
            .expect("search_panes succeeds"),
    );
    assert_eq!(found["panes_searched"], 2, "{found}");
    assert_eq!(found["matches"].as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found["matches"][0]["pane"], pane, "{found}");

    let outcome = guard
        .server()
        .cmd(
            Command::new("link-window")
                .arg("-s")
                .arg(&window_id)
                .arg("-t")
                .arg("inspect-secondary:10"),
        )
        .await
        .expect("window links a second time into the same session");
    assert!(outcome.success(), "{outcome:?}");

    let session_found = json(
        tools
            .search_panes(args(serde_json::json!({
                "pattern": "LINKED_441",
                "session": "inspect-secondary"
            })))
            .await
            .expect("session-scoped search_panes succeeds"),
    );
    assert_eq!(session_found["panes_searched"], 2, "{session_found}");
    assert_eq!(
        session_found["matches"].as_array().unwrap().len(),
        1,
        "{session_found}"
    );
    assert_eq!(session_found["matches"][0]["pane"], pane, "{session_found}");

    guard.shutdown().await.expect("tmux fixture shuts down");
}

const PLANTED_SECRET: &str = "planted-secret-9c41";

/// Plant a server secret, a session secret, an allowed value, and a removal.
async fn plant_environment(server: &Server) {
    let receipt = server
        .new_session("withheld")
        .await
        .expect("session starts");
    let session = server
        .inspect_session(&receipt)
        .await
        .expect("inspect created session");
    server
        .set_environment("PLANTED_API_KEY", PLANTED_SECRET)
        .await
        .expect("server secret is planted");
    session
        .set_environment("PLANTED_SESSION_TOKEN", PLANTED_SECRET)
        .await
        .expect("session secret is planted");
    server
        .set_environment("PLANTED_ALLOWED", "allowed-value")
        .await
        .expect("allowed value is planted");
    server
        .hide_environment("PLANTED_REMOVED")
        .await
        .expect("removal is planted");
}

/// Find one entry without printing the listing, which may hold real tokens.
fn environment_entry(listing: &Value, name: &str) -> Value {
    listing["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|entry| entry["name"] == name)
        .cloned()
        .unwrap_or_else(|| panic!("{name} is not listed"))
}

/// A tmux server holds the environment of the shell that started it, so the
/// default answer names each variable and returns no value, and a format
/// that falls back to the environment is refused the same way.
///
/// The fixture daemon inherits this test's own environment, so no failure
/// message here prints a listing: a regression would print real tokens.
#[tokio::test]
async fn environment_values_are_withheld_by_default() {
    const SECRET: &str = PLANTED_SECRET;
    let logged = LoggedTmux::new();
    let guard = TestServer::builder()
        .tmux_executable(&logged.executable)
        .start()
        .await
        .expect("logging tmux starts");
    let server = guard.server();
    plant_environment(server).await;
    let entry = environment_entry;

    let tools = bare_tools(server);
    logged.clear();
    let listing = call_tool(tools.clone(), "show_environment", serde_json::json!({})).await;
    let dispatches = logged.command_dispatches("show-environment");
    let wire = serde_json::to_string(&listing).expect("result serializes");
    assert!(
        !wire.contains(SECRET),
        "a withheld value reached the client"
    );
    assert_eq!(dispatches, 1, "the listing is one tmux command");
    let listing = listing.structured_content.expect("structured listing");
    assert!(
        listing["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .all(|entry| entry["value"].is_null()),
        "a value was returned for a name nobody allowed"
    );
    let secret = entry(&listing, "PLANTED_API_KEY");
    assert_eq!(secret["state"], "set");
    assert_eq!(secret["withheld"], true);
    let removed = entry(&listing, "PLANTED_REMOVED");
    assert_eq!(removed["state"], "removed");
    assert_eq!(removed["withheld"], false);

    let session_listing = call_tool(
        tools.clone(),
        "show_environment",
        serde_json::json!({"session": "withheld"}),
    )
    .await;
    let wire = serde_json::to_string(&session_listing).expect("result serializes");
    assert!(!wire.contains(SECRET), "a session value reached the client");

    for name in ["PLANTED_API_KEY", "PLANTED_SESSION_TOKEN"] {
        let refused = call_tool(
            tools.clone(),
            "get_tmux_variables",
            serde_json::json!({"names": ["session_name", name]}),
        )
        .await;
        let wire = serde_json::to_string(&refused).expect("result serializes");
        assert!(
            !wire.contains(SECRET),
            "{name} reached the client as a format"
        );
        assert_eq!(refused.is_error, Some(true), "{name} was not refused");
        assert!(wire.contains("invalid_input"), "{name} was refused untyped");
    }
    let formats = call_tool(
        tools.clone(),
        "get_tmux_variables",
        serde_json::json!({"names": ["session_name"]}),
    )
    .await;
    assert_eq!(
        formats.structured_content.expect("variables")["values"]["session_name"],
        "withheld"
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// The operator's allowance releases the names it lists and no others.
#[tokio::test]
async fn an_allowed_environment_name_returns_its_value() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let server = guard.server();
    plant_environment(server).await;

    let allowed = TmuxTools::builder(server.clone())
        .caller(None)
        .environment_values(BTreeSet::from(["PLANTED_ALLOWED".to_owned()]))
        .build();
    let listing = call_tool(allowed.clone(), "show_environment", serde_json::json!({})).await;
    let wire = serde_json::to_string(&listing).expect("result serializes");
    assert!(
        !wire.contains(PLANTED_SECRET),
        "allowing one name released another"
    );
    let listing = listing.structured_content.expect("structured listing");
    let named = environment_entry(&listing, "PLANTED_ALLOWED");
    assert_eq!(named["value"], "allowed-value");
    assert_eq!(named["withheld"], false);
    let variables = call_tool(
        allowed,
        "get_tmux_variables",
        serde_json::json!({"names": ["PLANTED_ALLOWED"]}),
    )
    .await;
    assert_eq!(
        variables.structured_content.expect("variables")["values"]["PLANTED_ALLOWED"],
        "allowed-value"
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn selection_paste_and_channel_handlers_change_tmux() {
    let (guard, tools, first) = typing_fixture("manage").await;
    let second = split(guard.server(), &first).await;
    let selected = json(
        tools
            .select_pane(args(serde_json::json!({"pane": second})))
            .await
            .expect("pane selects"),
    );
    assert_eq!(selected["id"], second);

    if support::supports(
        guard.server(),
        &libtmux::tokio::since::NAMED_BUFFER_IDENTITY,
    )
    .await
    {
        tools
            .paste_text(args(serde_json::json!({
                "pane": first,
                "text": "printf pasted-marker\n"
            })))
            .await
            .expect("text pastes");
        libtmux::tokio::test::retry_until(Duration::from_secs(2), async || {
            tools
                .capture_pane(args(serde_json::json!({"pane": first})))
                .await
                .is_ok_and(|capture| {
                    json(capture)["text"]
                        .as_str()
                        .unwrap()
                        .contains("pasted-marker")
                })
        })
        .await
        .expect("pasted text reaches the pane");
        assert!(
            guard
                .server()
                .buffer_names()
                .await
                .expect("temporary buffers are listed")
                .is_empty(),
            "paste_text must delete its temporary buffer"
        );
    }

    let waiting = tokio::spawn({
        let tools = tools.clone();
        async move {
            tools
                .wait_for_channel(args(serde_json::json!({
                    "channel": "retained-channel",
                    "seconds": 20
                })))
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    tools
        .signal_channel(args(serde_json::json!({"channel": "retained-channel"})))
        .await
        .expect("channel signals");
    let released = json(waiting.await.expect("wait joins").expect("wait answers"));
    assert_eq!(released["outcome"], "signalled");

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn mcp_flag_shaped_metadata_operands_stay_literal() {
    let (guard, tools) = fixture("literal-operands").await;
    let session = guard
        .server()
        .sessions()
        .await
        .expect("sessions list")
        .remove(0);
    let window = session
        .active_window()
        .await
        .expect("active window resolves")
        .expect("a window exists");

    let renamed_session = call_tool(
        tools.clone(),
        "rename_session",
        serde_json::json!({
            "session": "literal-operands",
            "name": "-mcp-session"
        }),
    )
    .await
    .structured_content
    .expect("flag-shaped session name stays literal");
    assert_eq!(renamed_session["name"], "-mcp-session");

    let renamed_window = call_tool(
        tools.clone(),
        "rename_window",
        serde_json::json!({
            "window": window.id().to_string(),
            "name": "-mcp-window"
        }),
    )
    .await
    .structured_content
    .expect("flag-shaped window name stays literal");
    assert_eq!(renamed_window["name"], "-mcp-window");

    let Err(layout_error) = tools
        .select_layout(args(serde_json::json!({
            "window": window.id().to_string(),
            "layout": "-E"
        })))
        .await
    else {
        panic!("a flag-shaped invalid layout was executed as an option");
    };
    let layout_error = layout_error.into_error_data();
    assert!(
        !layout_error.message.contains("unknown flag"),
        "the layout must never be parsed as an option: {layout_error:?}"
    );

    tools
        .signal_channel(args(serde_json::json!({"channel": "-mcp-channel"})))
        .await
        .expect("flag-shaped MCP channel signals");
    let waited = json(
        tools
            .wait_for_channel(args(serde_json::json!({
                "channel": "-mcp-channel",
                "seconds": 5
            })))
            .await
            .expect("flag-shaped MCP channel waits"),
    );
    assert_eq!(waited["outcome"], "signalled");

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn mcp_flag_shaped_input_operands_stay_literal() {
    let (guard, tools, pane) = typing_fixture("literal-input").await;

    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "text": "-mcp-text",
            "enter": true
        })))
        .await
        .expect("flag-shaped MCP text stays literal");
    tools
        .send_keys(args(serde_json::json!({
            "pane": pane,
            "keys": ["-mcp-key"],
            "enter": true
        })))
        .await
        .expect("flag-shaped MCP key names stay operands");
    if support::supports(
        guard.server(),
        &libtmux::tokio::since::NAMED_BUFFER_IDENTITY,
    )
    .await
    {
        tools
            .paste_text(args(serde_json::json!({
                "pane": pane,
                "text": "-mcp-paste\n"
            })))
            .await
            .expect("flag-shaped MCP paste text stays literal");
    }

    let batch = call_tool(
        tools.clone(),
        "send_keys_batch",
        serde_json::json!({
            "operations": [{
                "pane": pane,
                "text": "-mcp-batch",
                "enter": true
            }]
        }),
    )
    .await;
    let batch = batch
        .structured_content
        .expect("batch has structured content");
    assert_eq!(batch["succeeded"], 1, "{batch}");
    assert_eq!(batch["failed"], 0, "{batch}");

    libtmux::tokio::test::retry_until(Duration::from_secs(5), async || {
        let screen = pane_screen(&tools, &pane).await;
        let mut expected = vec!["-mcp-text", "-mcp-key", "-mcp-batch"];
        if support::supports(
            guard.server(),
            &libtmux::tokio::since::NAMED_BUFFER_IDENTITY,
        )
        .await
        {
            expected.push("-mcp-paste");
        }
        expected.iter().all(|needle| screen.contains(needle))
    })
    .await
    .expect("all MCP literal input reaches the pane");

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn window_selection_uses_core_fixture_setup() {
    let (guard, tools) = fixture("windows").await;
    let session = guard
        .server()
        .sessions()
        .await
        .expect("sessions list")
        .remove(0);
    let second = session
        .new_window(NewWindowOptions::new("second"))
        .await
        .expect("window starts");
    let link = support::listed_window_link(&tools, &second).await;

    let selected = json(
        tools
            .select_window(args(serde_json::json!({"link": link})))
            .await
            .expect("window selects"),
    );
    assert!(
        selected["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|window| window["id"] == second.id().as_ref() && window["active"] == true)
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

#[tokio::test]
async fn a_link_withdrawn_after_resolution_is_refused_by_each_command_queue() {
    for (tool, direction, command) in [
        ("select_window", None, "select-window"),
        ("select_window", Some("next"), "select-window"),
        ("select_window", Some("previous"), "select-window"),
        ("select_window", Some("last"), "select-window"),
        ("move_window", None, "move-window"),
    ] {
        let logged = LoggedTmux::new();
        let guard = TestServer::builder()
            .tmux_executable(&logged.executable)
            .start()
            .await
            .expect("guarded link fixture starts");
        let source = guard.session("source").await.expect("source session");
        let target = guard.session("target").await.expect("target session");
        let window = source.new_window("shared").await.expect("source window");
        window.link_to(&target, Some(7)).await.expect("second link");
        let linked = target.window_at(7).await.unwrap().unwrap();
        let tools = bare_tools(guard.server());
        let saved = support::listed_window_link(&tools, &linked).await;
        let mut arguments = serde_json::json!({"link": saved});
        if tool == "move_window" {
            arguments["destination_session"] = source.id().as_ref().into();
            arguments["destination_index"] = 9.into();
        } else if let Some(direction) = direction {
            arguments["direction"] = direction.into();
        }
        let mut barrier = logged.hold_next(command);
        let pending = tokio::spawn(call_tool(tools.clone(), tool, arguments));
        barrier.wait().await;
        linked
            .link()
            .unlink()
            .await
            .expect("withdraw resolved placement");
        let placements = |windows: tmux_mcp::Windows| {
            windows
                .windows
                .into_iter()
                .map(|window| (window.link, window.active))
                .collect::<Vec<_>>()
        };
        let before = placements(
            tools
                .list_windows()
                .await
                .expect("state after withdrawal")
                .0,
        );
        barrier.release();
        let result = pending.await.expect("placement call joins");
        assert_eq!(
            result.is_error,
            Some(true),
            "{tool} {direction:?}: {result:?}"
        );
        let wire = serde_json::to_value(result).unwrap();
        let body: Value =
            serde_json::from_str(wire["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            body["data"]["kind"], "link_gone",
            "{tool} {direction:?}: {body}"
        );
        assert_eq!(body["data"]["retryable"], false);
        assert_eq!(body["data"]["stale"], true);
        assert_eq!(
            placements(tools.list_windows().await.expect("state after refusal").0),
            before
        );
        guard
            .shutdown()
            .await
            .expect("guarded link fixture cleanup");
    }
}

/// The server's instructions tell an agent to prefer ids, so every tool that
/// names a session takes the id `list_sessions` returned, not only its name.
#[tokio::test]
async fn every_session_input_accepts_the_listed_id() {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let server = guard.server();
    let tools = TmuxTools::builder(server.clone())
        .caller(None)
        .selection(
            Selection::parse(Some("inspect,manage,execute,teardown"), None, None)
                .expect("every toolset"),
        )
        .build();
    server.new_session("by-id").await.expect("session starts");
    let donor = guard.session("donor").await.expect("donor starts");
    let moving = donor
        .new_window(NewWindowOptions::new("moving"))
        .await
        .expect("donor gains a second window");
    let moving_link = support::listed_window_link(&tools, &moving).await;
    let listed = call_tool(tools.clone(), "list_sessions", serde_json::json!({})).await;
    let id = listed.structured_content.expect("session listing")["sessions"]
        .as_array()
        .expect("sessions")
        .iter()
        .find(|session| session["name"] == "by-id")
        .expect("the session is listed")["id"]
        .as_str()
        .expect("session id")
        .to_owned();

    for (tool, arguments) in [
        ("get_session_info", serde_json::json!({"session": id})),
        ("show_environment", serde_json::json!({"session": id})),
        ("show_hooks", serde_json::json!({"session": id})),
        (
            "search_panes",
            serde_json::json!({"pattern": "unmatched", "session": id}),
        ),
        (
            "show_option",
            serde_json::json!({"name": "status", "scope": "session", "target": id}),
        ),
        (
            "set_history_limit",
            serde_json::json!({"session": id, "limit": 5000}),
        ),
        (
            "set_mouse_enabled",
            serde_json::json!({"session": id, "enabled": true}),
        ),
        ("create_window", serde_json::json!({"session": id})),
        (
            "move_window",
            serde_json::json!({"link": moving_link, "destination_session": id, "destination_index": 7}),
        ),
        (
            "rename_session",
            serde_json::json!({"session": id, "name": "renamed"}),
        ),
        ("kill_session", serde_json::json!({"session": id})),
    ] {
        let result = call_tool(tools.clone(), tool, arguments).await;
        assert_ne!(result.is_error, Some(true), "{tool}: {result:?}");
    }

    let malformed = call_tool(
        tools,
        "get_session_info",
        serde_json::json!({"session": "$not-an-id"}),
    )
    .await;
    let wire = serde_json::to_string(&malformed).expect("result serializes");
    assert_eq!(malformed.is_error, Some(true), "{wire}");
    assert!(wire.contains("invalid_input"), "{wire}");

    guard.shutdown().await.expect("tmux fixture shuts down");
}
