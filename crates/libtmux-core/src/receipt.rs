use std::ffi::OsString;
use std::path::Path;

use crate::{
    CaptureOptions, Error, NewSession, OrdinaryGenerationProbe, PaneId, ServerGeneration,
    ServerIdentity, SessionId, TmuxVersion, WindowId, framed, parse_number,
};

const KEY_FORMAT: &str = "#{pid} #{start_time} #{pane_id}";

/// An object ID together with the endpoint and daemon generation that supplied it.
///
/// A daemon may reuse the same ID after a restart. Both execution drivers
/// compare the generation before acting on a key.
///
/// # Examples
///
/// ```
/// use libtmux_core::{NewSession, PaneKey};
/// let created = NewSession::new("work")
///     .decode("/example/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// let pane: &PaneKey = created.pane();
/// assert_eq!(pane.id().to_string(), "%7");
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ObjectKey<I> {
    server: ServerIdentity,
    generation: ServerGeneration,
    id: I,
}

/// A session observed on one daemon generation.
///
/// # Examples
///
/// ```
/// use libtmux_core::{NewSession, SessionKey};
///
/// let created = NewSession::new("work")
///     .decode("/example/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// let session: SessionKey = created.session_key();
/// assert_eq!(session.id().to_string(), "$8");
/// # Ok::<(), libtmux_core::Error>(())
/// ```
pub type SessionKey = ObjectKey<SessionId>;
/// A window observed on one daemon, independent of its links into sessions.
///
/// # Examples
///
/// ```
/// use libtmux_core::{NewSession, WindowKey};
///
/// let created = NewSession::new("work")
///     .decode("/example/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// let window: WindowKey = created.window_key();
/// assert_eq!(window.id().to_string(), "@9");
/// # Ok::<(), libtmux_core::Error>(())
/// ```
pub type WindowKey = ObjectKey<WindowId>;
/// A pane observed on one daemon generation.
///
/// # Examples
///
/// ```
/// use libtmux_core::{NewSession, PaneKey};
///
/// let created = NewSession::new("work")
///     .decode("/example/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// let pane: &PaneKey = created.pane();
/// assert_eq!(pane.id().to_string(), "%7");
/// # Ok::<(), libtmux_core::Error>(())
/// ```
pub type PaneKey = ObjectKey<PaneId>;

impl<I> ObjectKey<I> {
    /// Restore an identity from an observation on the named daemon.
    #[must_use]
    pub const fn new(server: ServerIdentity, generation: ServerGeneration, id: I) -> Self {
        Self {
            server,
            generation,
            id,
        }
    }

    /// Borrow the object's tmux ID without cloning.
    #[must_use]
    pub const fn id_ref(&self) -> &I {
        &self.id
    }

    /// The object's tmux ID.
    #[must_use]
    pub fn id(&self) -> I
    where
        I: Clone,
    {
        self.id.clone()
    }

    /// The daemon generation that supplied the ID.
    #[must_use]
    pub const fn generation(&self) -> ServerGeneration {
        self.generation
    }

    /// The socket endpoint at which the object was observed.
    #[must_use]
    pub const fn server_identity(&self) -> &ServerIdentity {
        &self.server
    }

    fn on_same_daemon<T>(&self, id: T) -> ObjectKey<T> {
        ObjectKey::new(self.server.clone(), self.generation, id)
    }
}

fn decode_key(socket: &Path, row: &[u8]) -> Option<PaneKey> {
    let mut fields = std::str::from_utf8(row).ok()?.split(' ');
    let pid = parse_number(fields.next()?)?;
    let started = parse_number(fields.next()?)?;
    let pane = fields.next()?.parse().ok()?;
    if fields.next().is_some() {
        return None;
    }
    Some(PaneKey {
        server: ServerIdentity::from_socket_path(socket.to_owned()),
        generation: ServerGeneration::from_raw(pid, started),
        id: pane,
    })
}

/// Session, window and pane identities acknowledged by one detached creation.
///
/// All IDs and the daemon generation come from the same creation action. They
/// remain available when a later hook or client exit fails.
///
/// # Examples
///
/// ```
/// use libtmux_core::NewSession;
/// use std::path::Path;
///
/// let receipt = NewSession::new("work")
///     .decode(Path::new("/example/socket"), b"123 456 %7 $8 @9\n")?;
/// assert_eq!(receipt.session().to_string(), "$8");
/// assert_eq!(receipt.window().to_string(), "@9");
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatedSession {
    session: SessionId,
    window: WindowId,
    pane: PaneKey,
}

impl CreatedSession {
    /// Borrow the created session's ID without cloning.
    #[must_use]
    pub const fn session_id(&self) -> &SessionId {
        &self.session
    }

    /// The created session's ID.
    #[must_use]
    pub fn session(&self) -> SessionId {
        self.session.clone()
    }

    /// Borrow the first window's ID without cloning.
    #[must_use]
    pub const fn window_id(&self) -> &WindowId {
        &self.window
    }

    /// The first window's ID.
    #[must_use]
    pub fn window(&self) -> WindowId {
        self.window.clone()
    }

    /// The created session bound to the daemon that acknowledged it.
    #[must_use]
    pub fn session_key(&self) -> SessionKey {
        self.pane.on_same_daemon(self.session())
    }

    /// The created window bound to the same daemon as its first pane.
    #[must_use]
    pub fn window_key(&self) -> WindowKey {
        self.pane.on_same_daemon(self.window())
    }

    /// The generation-stamped key for the first pane.
    #[must_use]
    pub const fn pane(&self) -> &PaneKey {
        &self.pane
    }

    /// Prepare removal of this session on the daemon that created it.
    ///
    /// Both drivers run this queue with a non-starting client at the receipt's
    /// endpoint. If a new daemon reuses the socket and session ID, the guard
    /// stops the queue before tmux reaches `kill-session`.
    pub fn kill_session_command(&self) -> crate::CommandChain {
        crate::CommandChain::new(self.generation().queue_guard()).then(
            crate::Command::new("kill-session")
                .arg("-t")
                .arg(self.session.as_ref()),
        )
    }

    /// The daemon generation reported by the creation action.
    #[must_use]
    pub const fn generation(&self) -> ServerGeneration {
        self.pane.generation
    }
}

/// A detached session created by this request or observed by exact name.
///
/// Only the creator receives a receipt for cleanup. Both outcomes carry
/// the session's endpoint, daemon generation and ID.
///
/// Exact lookup accepts a literal UTF-8 [`crate::SessionName`] without control
/// characters, backslashes or a dollar sign before an ASCII letter,
/// underscore or opening brace. Some supported tmux releases rewrite those
/// names during creation. A name such as `$1` matches the literal name.
///
/// # Examples
///
/// ```
/// use libtmux_core::{NewSession, SessionOutcome};
///
/// let created = NewSession::new("work")
///     .decode("/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// let reuse = SessionOutcome::Reused(created.session_key());
/// assert_eq!(reuse.session_key(), created.session_key());
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[must_use = "only a newly created session carries a cleanup receipt"]
pub enum SessionOutcome {
    /// This request created the session, first window and first pane.
    Created(CreatedSession),
    /// The session already existed. Its owner retains responsibility for cleanup.
    Reused(SessionKey),
}

impl SessionOutcome {
    /// The session identity observed by this request.
    #[must_use]
    pub fn session_key(&self) -> SessionKey {
        match self {
            Self::Created(receipt) => receipt.session_key(),
            Self::Reused(key) => key.clone(),
        }
    }
}

/// A newly created window and its first pane on one daemon generation.
///
/// # Examples
///
/// ```
/// use libtmux_core::NewWindow;
/// let receipt = NewWindow::new("build")
///     .decode("/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// assert_eq!(receipt.window().to_string(), "@9");
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatedWindow(CreatedSession);

/// A pane created by splitting an observed window or pane.
///
/// # Examples
///
/// ```
/// use libtmux_core::{SplitDirection, SplitPane};
/// let receipt = SplitPane::new(SplitDirection::Right)
///     .decode("/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// assert_eq!(receipt.pane().id().to_string(), "%7");
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatedPane(CreatedSession);

macro_rules! created_identity {
    ($receipt:ty) => {
        impl $receipt {
            /// Borrow the session ID reported by the creation action.
            #[must_use]
            pub const fn session_id(&self) -> &SessionId {
                self.0.session_id()
            }
            /// The session reported by the creation action.
            #[must_use]
            pub fn session(&self) -> SessionId {
                self.0.session()
            }
            /// Borrow the window ID reported by the creation action.
            #[must_use]
            pub const fn window_id(&self) -> &WindowId {
                self.0.window_id()
            }
            /// The window reported by the creation action.
            #[must_use]
            pub fn window(&self) -> WindowId {
                self.0.window()
            }
            /// The session bound to the daemon that acknowledged creation.
            #[must_use]
            pub fn session_key(&self) -> SessionKey {
                self.0.session_key()
            }
            /// The window bound to the daemon that acknowledged creation.
            #[must_use]
            pub fn window_key(&self) -> WindowKey {
                self.0.window_key()
            }
            /// The created pane bound to its daemon generation.
            #[must_use]
            pub const fn pane(&self) -> &PaneKey {
                self.0.pane()
            }
            /// The daemon generation from the creation action.
            #[must_use]
            pub const fn generation(&self) -> ServerGeneration {
                self.0.generation()
            }
        }
    };
}
created_identity!(CreatedWindow);
created_identity!(CreatedPane);

impl CreatedWindow {
    /// Prepare removal of this window, guarded against a replacement daemon.
    pub fn kill_window_command(&self) -> crate::CommandChain {
        crate::CommandChain::new(self.generation().queue_guard()).then(
            crate::Command::new("kill-window")
                .arg("-t")
                .arg(self.window().as_ref()),
        )
    }
}

impl CreatedPane {
    /// Prepare removal of this pane, guarded against a replacement daemon.
    pub fn kill_pane_command(&self) -> crate::CommandChain {
        crate::CommandChain::new(self.generation().queue_guard()).then(
            crate::Command::new("kill-pane")
                .arg("-t")
                .arg(self.pane().id().as_ref()),
        )
    }
}

/// The operation whose verified receipt supplied creation evidence.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationReceipt, NewSession};
///
/// let created = NewSession::new("work")
///     .decode("/example/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// let receipt = CreationReceipt::from(created);
/// assert!(receipt.as_session().is_some());
/// assert!(receipt.as_pane().is_none());
/// assert_eq!(receipt.pane().id().to_string(), "%7");
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreationReceipt {
    /// A session and its initial window and pane.
    Session(CreatedSession),
    /// A window and its initial pane.
    Window(CreatedWindow),
    /// A newly split pane.
    Pane(CreatedPane),
}

impl CreationReceipt {
    /// The session context reported by the creation action.
    #[must_use]
    pub fn session(&self) -> SessionId {
        match self {
            Self::Session(receipt) => receipt.session(),
            Self::Window(receipt) => receipt.session(),
            Self::Pane(receipt) => receipt.session(),
        }
    }
    /// The window context reported by the creation action.
    #[must_use]
    pub fn window(&self) -> WindowId {
        match self {
            Self::Session(receipt) => receipt.window(),
            Self::Window(receipt) => receipt.window(),
            Self::Pane(receipt) => receipt.window(),
        }
    }
    /// Borrow a session creation receipt, preserving its operation kind.
    #[must_use]
    pub const fn as_session(&self) -> Option<&CreatedSession> {
        if let Self::Session(receipt) = self {
            Some(receipt)
        } else {
            None
        }
    }
    /// Borrow a window creation receipt.
    #[must_use]
    pub const fn as_window(&self) -> Option<&CreatedWindow> {
        if let Self::Window(receipt) = self {
            Some(receipt)
        } else {
            None
        }
    }
    /// Borrow a split pane creation receipt.
    #[must_use]
    pub const fn as_pane(&self) -> Option<&CreatedPane> {
        if let Self::Pane(receipt) = self {
            Some(receipt)
        } else {
            None
        }
    }
    /// The pane whose ID the creation action acknowledged.
    #[must_use]
    pub const fn pane(&self) -> &PaneKey {
        match self {
            Self::Session(receipt) => receipt.pane(),
            Self::Window(receipt) => receipt.pane(),
            Self::Pane(receipt) => receipt.pane(),
        }
    }
    /// The daemon generation that acknowledged creation.
    #[must_use]
    pub const fn generation(&self) -> ServerGeneration {
        self.pane().generation()
    }
}

impl From<CreatedSession> for CreationReceipt {
    fn from(receipt: CreatedSession) -> Self {
        Self::Session(receipt)
    }
}
impl From<CreatedWindow> for CreationReceipt {
    fn from(receipt: CreatedWindow) -> Self {
        Self::Window(receipt)
    }
}
impl From<CreatedPane> for CreationReceipt {
    fn from(receipt: CreatedPane) -> Self {
        Self::Pane(receipt)
    }
}

/// Selects the decoder for a native creation collection.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreationKind {
    /// Session creation.
    Session,
    /// Window creation.
    Window,
    /// Pane creation.
    Pane,
}

impl CreationKind {
    /// Decode one complete identity row from the selected creation action.
    ///
    /// # Errors
    ///
    /// Refuses malformed or incomplete generation and object identities.
    pub fn decode(self, socket: &Path, row: &[u8]) -> Result<CreationReceipt, Error> {
        let receipt = NewSession::new("").decode(socket, row)?;
        Ok(match self {
            Self::Session => CreationReceipt::Session(receipt),
            Self::Window => CreationReceipt::Window(CreatedWindow(receipt)),
            Self::Pane => CreationReceipt::Pane(CreatedPane(receipt)),
        })
    }
}

impl crate::NewWindow {
    /// Decode the identities printed by this successful creation action.
    ///
    /// # Errors
    ///
    /// Refuses incomplete or malformed generation and object identities.
    pub fn decode(&self, socket: &Path, row: &[u8]) -> Result<CreatedWindow, Error> {
        NewSession::new("").decode(socket, row).map(CreatedWindow)
    }
}

impl crate::SplitPane {
    /// Decode the identities printed by this successful split action.
    ///
    /// # Errors
    ///
    /// Refuses incomplete or malformed generation and object identities.
    pub fn decode(&self, socket: &Path, row: &[u8]) -> Result<CreatedPane, Error> {
        NewSession::new("").decode(socket, row).map(CreatedPane)
    }
}

impl NewSession {
    /// Decode an identity row after the caller has verified action success.
    ///
    /// Native drivers use [`crate::Reply::creation`] to verify control frames
    /// and preserve creation evidence across later failures.
    ///
    /// # Errors
    ///
    /// Returns [`Error::AfterCreate`] when a successful action did not return
    /// exactly one complete row with a daemon generation and three valid IDs.
    pub fn decode(&self, socket: &Path, reply: &[u8]) -> Result<CreatedSession, Error> {
        let row = reply.strip_suffix(b"\n").ok_or(Error::AfterCreate)?;
        let mut fields = std::str::from_utf8(row)
            .map_err(|_| Error::AfterCreate)?
            .rsplitn(3, ' ');
        let window = fields
            .next()
            .and_then(|id| id.parse().ok())
            .ok_or(Error::AfterCreate)?;
        let session = fields
            .next()
            .and_then(|id| id.parse().ok())
            .ok_or(Error::AfterCreate)?;
        let pane = decode_key(socket, fields.next().ok_or(Error::AfterCreate)?.as_bytes())
            .ok_or(Error::AfterCreate)?;
        Ok(CreatedSession {
            session,
            window,
            pane,
        })
    }
}

/// An exact pane observation that refuses tmux target fallbacks.
///
/// A window linked into several sessions can produce repeated identical rows;
/// inconsistent rows and rows for another pane are refused.
///
/// # Examples
///
/// ```
/// use libtmux_core::{ObservePane, PaneId};
///
/// let pane: PaneId = "%7".parse()?;
/// let arguments = ObservePane::arguments(pane);
/// assert_eq!(arguments[2], "list-panes");
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Copy, Debug)]
pub struct ObservePane;

impl ObservePane {
    /// Encode a non-starting one-shot client with an exact pane filter.
    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "the encoded observation consumes its submitted pane ID"
    )]
    pub fn arguments(pane: PaneId) -> [OsString; 8] {
        [
            "-N",
            "-C",
            "list-panes",
            "-a",
            "-f",
            &format!("#{{==:#{{pane_id}},{pane}}}"),
            "-F",
            KEY_FORMAT,
        ]
        .map(OsString::from)
    }

    pub(crate) fn decode_frames(
        socket: &Path,
        pane: &PaneId,
        status: Option<i32>,
        stdout: &[u8],
    ) -> Result<PaneKey, Error> {
        if status != Some(0) {
            return Err(Error::FramedRead);
        }
        let (listing, _) = framed::first(stdout)?.take(None)?;
        Self::decode_rows(socket, pane, listing.success_bytes()?)
    }

    pub(crate) fn decode_rows(
        socket: &Path,
        pane: &PaneId,
        reply: &[u8],
    ) -> Result<PaneKey, Error> {
        if reply.is_empty() {
            return Err(Error::PaneNotFound(pane.clone()));
        }

        let rows = reply.strip_suffix(b"\n").ok_or(Error::InvalidKey)?;
        let mut observed = None;
        for row in rows.split(|&byte| byte == b'\n') {
            let key = decode_key(socket, row).ok_or(Error::InvalidKey)?;
            if &key.id != pane || observed.as_ref().is_some_and(|prior| prior != &key) {
                return Err(Error::InvalidKey);
            }
            // A pane appears once per session that links its window.
            observed = Some(key);
        }
        observed.ok_or(Error::InvalidKey)
    }
}

/// A pane capture guarded by its endpoint, daemon generation and exact ID.
///
/// The generation check and capture occupy one tmux command queue. Screen bytes
/// are returned only from a complete, unambiguous capture action frame.
///
/// # Examples
///
/// ```
/// use libtmux_core::{Capture, NewSession};
/// use std::path::Path;
///
/// let socket = Path::new("/example/socket");
/// let receipt = NewSession::new("work").decode(socket, b"123 456 %7 $8 @9\n")?;
/// let arguments = Capture::arguments(socket, receipt.pane())?;
/// assert!(arguments.iter().any(|argument| argument == "capture-pane"));
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Capture;

impl Capture {
    // A syntax error aborts the queue; an unknown name can resolve through an alias.
    const STALE_BRANCH: &'static str = "}";

    /// Encode a same-queue generation guard followed by a pane capture.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongEndpoint`] before dispatch when the key belongs to
    /// another captured socket path.
    pub fn arguments(socket: &Path, key: &PaneKey) -> Result<Vec<OsString>, Error> {
        Self::encode(socket, key, false)
    }

    /// Encode a generation guard, dead-state observation and pane capture.
    ///
    /// The dead-state conditional is hook-free and emits one additional empty
    /// frame when the pane is retained after its process exits. The native
    /// client must be qualified to emit a nonempty capture frame, including a
    /// line feed when partial capture has no bytes. The observation precedes
    /// capture; it is not an atomic process-liveness snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongEndpoint`] before dispatch when the key belongs to
    /// another captured socket path.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::{Capture, NewSession};
    /// use std::path::Path;
    ///
    /// let socket = Path::new("/example/socket");
    /// let receipt = NewSession::new("work").decode(socket, b"123 456 %7 $8 @9\n")?;
    /// let arguments = Capture::arguments_with_dead(socket, receipt.pane())?;
    /// assert!(arguments.iter().any(|word| word == "#{pane_dead}"));
    /// assert!(arguments.iter().any(|word| word == "capture-pane"));
    /// # Ok::<(), libtmux_core::Error>(())
    /// ```
    #[doc(hidden)]
    pub fn arguments_with_dead(socket: &Path, key: &PaneKey) -> Result<Vec<OsString>, Error> {
        Self::encode(socket, key, true)
    }

    /// Check the daemon before tmux resolves the target. On the original
    /// daemon, check the pane and version before reading its screen.
    ///
    /// # Errors
    ///
    /// Rejects a different endpoint, unsupported version or unavailable options.
    #[doc(hidden)]
    pub fn joined_arguments(
        socket: &Path,
        key: &PaneKey,
        version: &TmuxVersion,
        options: CaptureOptions,
        probe: &OrdinaryGenerationProbe,
    ) -> Result<Vec<OsString>, crate::driver::Error> {
        version.ensure_supported()?;
        let version_test = format!("#{{==:#{{version}},{}}}", version.raw());
        let condition = Self::pane_condition(socket, key, &version_test)?;
        let read = crate::CommandChain::new(Self::dead_condition(key))
            .then(options.lower(key.id.as_ref(), version)?)
            .control_mode_line()
            .ok_or(Error::FramedRead)?;
        let refusal = probe.capture_refusal();
        let guarded = condition
            .arg(read)
            .sensitive_arg(&refusal)
            .control_mode_line()
            .ok_or(Error::FramedRead)?;
        let mut arguments = vec!["-N".into(), "-C".into()];
        key.generation
            .queue_condition()
            .sensitive_arg(guarded)
            .sensitive_arg(refusal)
            .extend_argv(&mut arguments);
        Ok(arguments)
    }

    fn encode(socket: &Path, key: &PaneKey, with_dead: bool) -> Result<Vec<OsString>, Error> {
        let mut arguments = vec!["-N".into(), "-C".into()];
        Self::pane_condition(socket, key, &key.generation.queue_predicate())?
            .arg("")
            .arg(Self::STALE_BRANCH)
            .extend_argv(&mut arguments);
        arguments.push(";".into());
        if with_dead {
            Self::dead_condition(key).extend_argv(&mut arguments);
            arguments.push(";".into());
        }
        arguments.extend(["capture-pane", "-p", "-t", key.id.as_ref()].map(OsString::from));
        Ok(arguments)
    }

    fn dead_condition(key: &PaneKey) -> crate::Command {
        crate::Command::new("if-shell")
            .arg("-F")
            .arg("-t")
            .arg(key.id.as_ref())
            .arg("#{pane_dead}")
            .arg("if-shell -F 1 '' ''")
            .arg("")
    }

    fn pane_condition(socket: &Path, key: &PaneKey, check: &str) -> Result<crate::Command, Error> {
        if socket.as_os_str() != key.server.socket_path().as_os_str() {
            return Err(Error::WrongEndpoint);
        }
        let pane = key.id.to_string();
        let predicate = format!("#{{&&:#{{==:#{{pane_id}},{pane}}},{check}}}");
        Ok(crate::Command::new("if-shell")
            .arg("-F")
            .arg("-t")
            .arg(pane)
            .arg(predicate))
    }

    fn after_guard(status: Option<i32>, stdout: &[u8]) -> Result<(u64, framed::Frames<'_>), Error> {
        let (guard, rest) = framed::first(stdout)?.take(None)?;
        if status == Some(1)
            && !guard.success
            && guard.bytes == b"syntax error\n"
            && rest.is_empty()
        {
            return Err(Error::StalePane);
        }
        if status != Some(0) || !guard.success_bytes()?.is_empty() {
            return Err(Error::FramedRead);
        }
        Ok((guard.number, rest))
    }

    pub(crate) fn decode_frames(status: Option<i32>, stdout: &[u8]) -> Result<Vec<u8>, Error> {
        let (previous, frames) = Self::after_guard(status, stdout)?;
        let (capture, rest) = frames.take(Some(previous))?;
        let bytes = capture.success_bytes()?;
        if !rest.followups_succeeded(capture.number) {
            return Err(Error::FramedRead);
        }
        Ok(bytes.to_vec())
    }

    pub(crate) fn decode_frames_with_dead(
        status: Option<i32>,
        stdout: &[u8],
    ) -> Result<(bool, Vec<u8>), Error> {
        let (condition, frames) = Self::condition_frame(status, stdout)?;
        if !condition.success_bytes()?.is_empty() {
            return Err(Error::FramedRead);
        }
        Self::after_condition(condition.number, frames)
    }

    pub(crate) fn condition_frame(
        status: Option<i32>,
        stdout: &[u8],
    ) -> Result<(framed::Block<'_>, framed::Frames<'_>), Error> {
        let (previous, frames) = Self::after_guard(status, stdout)?;
        frames.take(Some(previous))
    }

    pub(crate) fn after_condition(
        previous: u64,
        frames: framed::Frames<'_>,
    ) -> Result<(bool, Vec<u8>), Error> {
        let (candidate, frames) = frames.take(Some(previous))?;
        let (dead, capture, rest) = if candidate.success_bytes()?.is_empty() {
            let (capture, rest) = frames.take(Some(candidate.number))?;
            (true, capture, rest)
        } else {
            (false, candidate, frames)
        };
        let bytes = capture.success_bytes()?;
        if bytes.is_empty() || !rest.followups_succeeded(capture.number) {
            return Err(Error::FramedRead);
        }
        Ok((dead, bytes.to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INVALID_CAPTURE_FOLLOWUPS: &[(&str, &[u8])] = &[
        ("failed hook", b"%begin 1 6 0\nhook\n%error 1 6 0\n"),
        ("unfinished hook", b"%begin 1 6 0\nhook\n"),
        ("unframed hook", b"hook\n"),
        ("invalid header", b"%begin 1 6 1\nhook\n%end 1 6 1\n"),
        ("reused command", b"%begin 1 3 0\n%end 1 3 0\n"),
        ("wrong close", b"%begin 1 6 0\n%end 1 7 0\n"),
        ("incomplete notice", b"%config-error private"),
        (
            "duplicate hook close inside a later hook",
            b"%begin 1 6 0\n%end 1 6 0\n%begin 1 7 0\n%end 1 6 0\n%end 1 7 0\n",
        ),
        (
            "duplicate hook error inside a later hook",
            b"%begin 1 6 0\n%end 1 6 0\n%begin 1 7 0\n%error 1 6 0\n%end 1 7 0\n",
        ),
    ];

    fn frame(number: u64, payload: &[u8], success: bool) -> Vec<u8> {
        let mut bytes = format!("%begin 1 {number} 0\n").into_bytes();
        bytes.extend_from_slice(payload);
        let close = if success { "end" } else { "error" };
        bytes.extend_from_slice(format!("%{close} 1 {number} 0\n").as_bytes());
        bytes
    }

    fn dead_capture(dead: bool, screen: &[u8], followups: &[u8]) -> Vec<u8> {
        let mut bytes = [frame(2, b"", true), frame(3, b"", true)].concat();
        if dead {
            bytes.extend(frame(4, b"", true));
        }
        bytes.extend(frame(5, screen, true));
        bytes.extend_from_slice(followups);
        bytes.extend_from_slice(b"%exit\n");
        bytes
    }

    #[test]
    fn creation_receipt_binds_shared_ids_generation_and_redacted_endpoint() {
        let receipt = NewSession::new("work")
            .decode(Path::new("/private/socket"), b"123 456 %7 $8 @9\n")
            .unwrap();
        assert_eq!(receipt.session().to_string(), "$8");
        assert_eq!(receipt.window().to_string(), "@9");
        assert_eq!(receipt.pane().id().to_string(), "%7");
        assert_eq!(receipt.generation().pid(), 123);
        assert_eq!(receipt.generation().unix_start_time(), 456);
        assert!(!format!("{receipt:?} {receipt:#?}").contains("/private/socket"));
        assert!(matches!(
            Capture::arguments(Path::new("/another/socket"), receipt.pane()),
            Err(Error::WrongEndpoint)
        ));
    }

    #[test]
    fn acknowledged_creation_does_not_guess_ids_from_malformed_rows() {
        for unreadable in [
            &b""[..],
            b"123 456 %7 $8 @9",
            b"123 456 %7 $8 @bad\n",
            b"+123 456 %7 $8 @9\n",
            b"123 456 %7 $8 @9\n123 456 %7 $8 @9\n",
            b"123 456 %4294967296 $8 @9\n",
            b"123 456 %7 $8 @9 \n",
        ] {
            assert!(matches!(
                NewSession::new("work").decode(Path::new("/socket"), unreadable),
                Err(Error::AfterCreate)
            ));
        }
    }

    #[test]
    fn observation_refuses_target_fallback_and_accepts_identical_link_rows() {
        let pane: PaneId = "%7".parse().unwrap();
        let socket = Path::new("/socket");
        let single = ObservePane::decode_rows(socket, &pane, b"123 456 %7\n").unwrap();
        assert_eq!(
            ObservePane::decode_rows(socket, &pane, b"123 456 %7\n123 456 %7\n").unwrap(),
            single
        );
        assert!(matches!(
            ObservePane::decode_rows(socket, &pane, b""),
            Err(Error::PaneNotFound(found)) if found == pane
        ));
        for malformed in [&b"123 456 %0\n"[..], b"123 456 %7\n124 456 %7\n"] {
            assert!(matches!(
                ObservePane::decode_rows(socket, &pane, malformed),
                Err(Error::InvalidKey)
            ));
        }
    }

    #[test]
    fn capture_keeps_screen_bytes_inside_its_unique_frame() {
        let output = b"%begin 1 2 0\n%end 1 2 0\n%begin 1 4 0\n%pause %0\n%end 0 0 0\n\xff\n\x00\n%end 1 4 0\n%begin 1 5 0\nhook\n%end 1 5 0\n%exit\n";
        assert_eq!(
            Capture::decode_frames(Some(0), output).unwrap(),
            b"%pause %0\n%end 0 0 0\n\xff\n\x00\n"
        );
        assert!(matches!(
            Capture::decode_frames(
                Some(1),
                b"%begin 1 2 0\nsyntax error\n%error 1 2 0\n%exit\n"
            ),
            Err(Error::StalePane)
        ));
    }

    #[test]
    fn capture_requires_complete_successful_unique_followup_frames() {
        let action = b"%begin 1 2 0\n%end 1 2 0\n%begin 1 3 0\nscreen\n%end 1 3 0\n";
        for &(case, tail) in INVALID_CAPTURE_FOLLOWUPS {
            let output = [action.as_slice(), tail, b"%exit\n"].concat();
            assert!(
                matches!(
                    Capture::decode_frames(Some(0), &output),
                    Err(Error::FramedRead)
                ),
                "{case}",
            );
        }
    }

    #[test]
    fn dead_capture_arguments_preserve_the_guard_and_hook_free_branch() {
        let socket = Path::new("/example/socket");
        let receipt = NewSession::new("work")
            .decode(socket, b"123 456 %7 $8 @9\n")
            .unwrap();
        let original = Capture::arguments(socket, receipt.pane()).unwrap();
        let arguments = Capture::arguments_with_dead(socket, receipt.pane()).unwrap();
        assert_eq!(arguments[..10], original[..10]);
        assert_eq!(arguments[18..], original[10..]);
        assert_eq!(
            arguments[10..18],
            [
                "if-shell",
                "-F",
                "-t",
                "%7",
                "#{pane_dead}",
                "if-shell -F 1 '' ''",
                "",
                ";"
            ]
            .map(OsString::from),
        );
        let version = TmuxVersion::parse_output(b"tmux 3.3a\n").unwrap();
        let probe = OrdinaryGenerationProbe::new(crate::CreationNonce::from_bytes([0x42; 16]));
        let joined = |version| {
            Capture::joined_arguments(
                socket,
                receipt.pane(),
                version,
                CaptureOptions::history().join_wrapped(),
                &probe,
            )
        };
        let guarded = joined(&version).unwrap();
        assert_eq!(guarded[..4], ["-N", "-C", "if-shell", "-F"]);
        assert_eq!(
            guarded[4],
            OsString::from(receipt.generation().queue_predicate())
        );
        let branch = guarded[5].to_str().unwrap();
        assert!(branch.contains("#{==:#{version},3.3a}"));
        assert!(branch.contains("capture-pane -p -t %7"));
        assert!(branch.contains("-J"));
        assert_eq!(guarded[6], OsString::from(probe.capture_refusal()));
        let unsupported = TmuxVersion::parse_output(b"tmux 3.2a\n").unwrap();
        assert!(joined(&unsupported).is_err());
        assert!(matches!(
            Capture::arguments_with_dead(Path::new("/another/socket"), receipt.pane()),
            Err(Error::WrongEndpoint),
        ));
    }

    #[test]
    fn joined_capture_requires_a_complete_refusal_in_the_right_frame() {
        use crate::driver::Error as DriverError;
        use crate::{CreationNonce, Reply};

        let expected = ServerGeneration::from_raw(123, 456);
        let probe = OrdinaryGenerationProbe::new(CreationNonce::from_bytes([0x42; 16]));
        let decode = |bytes, status, diagnostic_len, late| {
            Reply::new(status, bytes, diagnostic_len, late).joined_capture(expected, &probe)
        };
        let report = b"libtmux-generation:42424242424242424242424242424242:123,789\n";
        let refusal = |body: &[u8], success, tail: &[u8]| {
            [frame(2, b"", true), frame(3, body, success), tail.to_vec()].concat()
        };
        let clean = refusal(report, true, b"%exit\n");
        let same = b"libtmux-generation:42424242424242424242424242424242:123,456\n";
        let after_pane = |body| [frame(1, b"", true), refusal(body, true, b"%exit\n")].concat();
        assert!(
            decode(after_pane(same), Some(0), 0, false)
                .unwrap_err()
                .is_object_gone()
        );
        assert!(matches!(
            decode(clean.clone(), Some(0), 0, false),
            Err(DriverError::ServerGenerationChanged { expected: old, found })
                if old == expected && found == ServerGeneration::from_raw(123, 789)
        ));
        for dead in [false, true] {
            let bytes = [frame(1, b"", true), dead_capture(dead, report, b"")].concat();
            assert!(decode(bytes.clone(), Some(0), 0, true).is_err());
            assert_eq!(
                decode(bytes, Some(0), 0, false).unwrap(),
                (dead, report.to_vec())
            );
        }
        for (bytes, status, diagnostic_len, late) in [
            (clean.clone(), Some(0), 0, true),
            (clean.clone(), Some(0), 1, false),
            (clean.clone(), None, 0, false),
            (clean, Some(1), 0, false),
            (refusal(same, true, b"%exit\n"), Some(0), 0, false),
            (after_pane(report), Some(0), 0, false),
            (after_pane(same), Some(0), 1, false),
            (after_pane(same), Some(0), 0, true),
            (
                refusal(
                    b"libtmux-generation:42424242424242424242424242424242:0,789\n",
                    true,
                    b"%exit\n",
                ),
                Some(0),
                0,
                false,
            ),
            (
                [
                    frame(2, b"", false),
                    frame(3, report, true),
                    b"%exit\n".to_vec(),
                ]
                .concat(),
                Some(0),
                0,
                false,
            ),
            (
                [
                    frame(2, b"", true),
                    frame(2, report, true),
                    b"%exit\n".to_vec(),
                ]
                .concat(),
                Some(0),
                0,
                false,
            ),
            (refusal(report, false, b"%exit\n"), Some(0), 0, false),
            (refusal(report, true, b""), Some(0), 0, false),
            (
                refusal(report, true, b"%begin 1 4 0\n%end 1 4 0\n%exit\n"),
                Some(0),
                0,
                false,
            ),
            (
                refusal(b"libtmux-generation:other:123,789\n", true, b"%exit\n"),
                Some(0),
                0,
                false,
            ),
            (
                refusal(&[report.as_slice(), report].concat(), true, b"%exit\n"),
                Some(0),
                0,
                false,
            ),
        ] {
            let error = decode(bytes, status, diagnostic_len, late).unwrap_err();
            assert!(!error.is_object_gone(), "{error:?}");
            assert!(!format!("{error} {error:?}").contains("libtmux-generation"));
        }
    }

    #[test]
    fn dead_capture_returns_only_screen_bytes_and_the_ordered_dead_observation() {
        let hooks = b"%begin 1 6 0\nprivate-hook\n%end 1 6 0\n%begin 1 7 0\n%end 9 99 0\n%end 1 7 0\n%sessions-changed\n";
        for dead in [false, true] {
            for screen in [&b"\n"[..], b"screen\n", b"%pause %7\n%end 9 99 0\n\xff\0\n"] {
                assert_eq!(
                    Capture::decode_frames_with_dead(Some(0), &dead_capture(dead, screen, hooks))
                        .unwrap(),
                    (dead, screen.to_vec()),
                );
            }
        }
        let historical = [
            frame(2, b"", true),
            frame(3, b"", true),
            b"%exit\n".to_vec(),
        ]
        .concat();
        assert_eq!(Capture::decode_frames(Some(0), &historical).unwrap(), b"");
    }

    #[test]
    fn dead_capture_refuses_failed_prologues_and_incomplete_shapes() {
        let guard = frame(2, b"", true);
        let condition = frame(3, b"", true);
        let marker = frame(4, b"", true);
        let capture = frame(5, b"screen\n", true);
        for (case, mut bytes) in [
            (
                "nonempty guard",
                [
                    frame(2, b"guard\n", true),
                    condition.clone(),
                    capture.clone(),
                ]
                .concat(),
            ),
            (
                "failed guard",
                [frame(2, b"", false), condition.clone(), capture.clone()].concat(),
            ),
            (
                "nonempty condition",
                [
                    guard.clone(),
                    frame(3, b"condition\n", true),
                    capture.clone(),
                ]
                .concat(),
            ),
            (
                "failed condition",
                [guard.clone(), frame(3, b"", false), capture.clone()].concat(),
            ),
            (
                "missing condition",
                [guard.clone(), capture.clone()].concat(),
            ),
            (
                "missing capture",
                [guard.clone(), condition.clone()].concat(),
            ),
            (
                "empty capture",
                [guard.clone(), condition.clone(), frame(5, b"", true)].concat(),
            ),
            (
                "empty dead capture",
                [
                    guard.clone(),
                    condition.clone(),
                    marker.clone(),
                    frame(5, b"", true),
                ]
                .concat(),
            ),
            (
                "extra marker",
                [
                    guard.clone(),
                    condition.clone(),
                    marker.clone(),
                    frame(5, b"", true),
                    frame(6, b"screen\n", true),
                ]
                .concat(),
            ),
            (
                "failed marker",
                [
                    guard.clone(),
                    condition.clone(),
                    frame(4, b"", false),
                    capture.clone(),
                ]
                .concat(),
            ),
            (
                "failed capture",
                [
                    guard.clone(),
                    condition.clone(),
                    frame(5, b"screen\n", false),
                ]
                .concat(),
            ),
            (
                "failed dead capture",
                [guard, condition, marker, frame(5, b"screen\n", false)].concat(),
            ),
        ] {
            bytes.extend_from_slice(b"%exit\n");
            assert!(
                matches!(
                    Capture::decode_frames_with_dead(Some(0), &bytes),
                    Err(Error::FramedRead)
                ),
                "{case}"
            );
        }
    }

    #[test]
    fn dead_capture_keeps_process_failure_distinct_from_complete_guard_refusal() {
        for dead in [false, true] {
            for status in [None, Some(1)] {
                assert!(matches!(
                    Capture::decode_frames_with_dead(status, &dead_capture(dead, b"screen\n", b"")),
                    Err(Error::FramedRead),
                ));
            }
        }
        let refused = b"%begin 1 2 0\nsyntax error\n%error 1 2 0\n%exit\n";
        assert!(matches!(
            Capture::decode_frames_with_dead(Some(1), refused),
            Err(Error::StalePane)
        ));
        let unconfirmed = [
            refused.strip_suffix(b"%exit\n").unwrap(),
            &frame(3, b"", true),
            b"%exit\n",
        ]
        .concat();
        assert!(matches!(
            Capture::decode_frames_with_dead(Some(1), &unconfirmed),
            Err(Error::FramedRead)
        ));
    }

    #[test]
    fn dead_capture_refuses_duplicate_closes_and_invalid_hook_tails() {
        for dead in [false, true] {
            for &(case, tail) in INVALID_CAPTURE_FOLLOWUPS {
                assert!(
                    matches!(
                        Capture::decode_frames_with_dead(
                            Some(0),
                            &dead_capture(dead, b"screen\n", tail)
                        ),
                        Err(Error::FramedRead),
                    ),
                    "{case}"
                );
            }
            for number in [2, 3, 4, 5] {
                if number == 4 && !dead {
                    continue;
                }
                for close in ["end", "error"] {
                    let screen = format!("%{close} 1 {number} 0\n");
                    assert!(
                        matches!(
                            Capture::decode_frames_with_dead(
                                Some(0),
                                &dead_capture(dead, screen.as_bytes(), b"")
                            ),
                            Err(Error::FramedRead),
                        ),
                        "{dead} {close} {number}"
                    );
                }
            }
        }
    }

    #[test]
    fn capture_refuses_duplicate_terminators_anywhere_in_the_collected_reply() {
        let start = b"%begin 1 2 0\n%end 1 2 0\n%begin 1 3 0\n";
        for rest in [
            &b"first\n%end 1 3 0\nmore\n%end 1 3 0\n%exit\n"[..],
            b"first\n%error 1 3 0\nmore\n%end 1 3 0\n%exit\n",
            b"first\n%end 1 3 0\n%begin 1 4 0\n%end 1 3 0\n%end 1 4 0\n%exit\n",
            b"first\n%end 1 8 0\n%exit\n",
        ] {
            let output = [start.as_slice(), rest].concat();
            assert!(matches!(
                Capture::decode_frames(Some(0), &output),
                Err(Error::FramedRead)
            ));
        }
    }
}
