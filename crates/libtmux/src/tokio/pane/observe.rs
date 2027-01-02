//! Pane output streaming, capture, and bounded polling waits.

use std::ffi::OsStr;
use std::sync::Arc;
use std::time::Duration;

use libtmux_core::supervision::{ProgramPane, ProgramStage};
use libtmux_core::{CreationNonce, ProgramOutput, ProgramOutputLimits};

use crate::tokio::formats::TmuxText;
use crate::tokio::internal::time::{Instant, sleep};
use crate::tokio::{Command, Error, ObjectKind, TmuxVersion};

use super::{CaptureOptions, CapturedLine, POLL_INTERVAL, Pane, PaneExit, PaneWait, contains};

impl Pane {
    /// Watch what this pane writes, as it writes it.
    ///
    /// Open a control-mode connection to the session currently holding the pane.
    /// The stream receives new output as tmux delivers it, including text that
    /// scrolls away before a [`Pane::capture`].
    /// A checked move outside the connection's current session ends the
    /// stream with [`crate::tokio::control::PaneOutputEnd::PaneOutsideSession`].
    /// Windows linked into that session retain coverage. Leaving and returning
    /// between checks can go undetected, so topology checks do not establish
    /// uninterrupted coverage.
    ///
    /// Other panes in the session are muted on this private connection. If
    /// every attached client is a control client unable to consume one of
    /// those panes, tmux may stop reading its pty. An attached human client
    /// keeps those reads enabled.
    ///
    /// The bytes are the pane's own, terminal escapes included. tmux reports
    /// them in whatever sized chunks it has, so a caller wanting lines has to
    /// buffer.
    ///
    /// A slow reader can miss bytes. The stream returns a gap error when its
    /// queue overflows or tmux pauses the pane. A fresh capture shows the
    /// current grid. Bytes that scrolled off during the gap cannot be recovered.
    ///
    /// tmux discards what a pane has buffered when the pane exits, so a
    /// command that writes and returns immediately may be reported as nothing
    /// at all.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ObjectGone`] when the pane no longer exists, a listing
    /// error when tmux could not be read, or an error when the control-mode
    /// connection cannot be opened. If the pane moves or dies during opening,
    /// returns [`Error::PaneOutputEnded`] with the checked cause.
    ///
    /// # Cancel safety
    ///
    /// Nothing is left held: a dropped call closes the connection it opened,
    /// and the mutes it set end with that connection.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # async fn watch(pane: &libtmux::tokio::Pane) -> Result<(), libtmux::tokio::Error> {
    /// let mut output = pane.stream_output().await?;
    ///
    /// while let Some(chunk) = output.next_chunk().await {
    ///     println!("{} bytes", chunk?.len());
    /// }
    ///
    /// output.shutdown().await
    /// # }
    /// ```
    #[cfg(feature = "control-mode")]
    pub async fn stream_output(&self) -> Result<crate::tokio::control::PaneOutput, Error> {
        self.stream_output_with_limits(crate::tokio::ControlLimits::default())
            .await
    }

    /// Like [`Self::stream_output`], with explicit frame budgets.
    ///
    /// The connection this opens is a whole `%begin`/`%end`-framed
    /// control-mode session, not only this one pane's bytes, so a budget set
    /// here bounds every frame that connection reads -- the same tradeoff
    /// [`crate::tokio::control::ControlMode::attach_with_limits`] documents.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::stream_output`].
    ///
    /// # Cancel safety
    ///
    /// Nothing is left held, as for [`Self::stream_output`].
    #[cfg(feature = "control-mode")]
    pub async fn stream_output_with_limits(
        &self,
        limits: crate::tokio::ControlLimits,
    ) -> Result<crate::tokio::control::PaneOutput, Error> {
        // tmux reports a pane only to a client attached to a session that
        // links its window, so attaching through this handle's cached session
        // would deliver silence after the pane was joined elsewhere.
        let window = self
            .window()
            .await?
            .ok_or_else(|| Error::from_object_gone(ObjectKind::Pane, self.id().to_string()))?;
        let key = self.key().clone();
        let server =
            crate::tokio::Server::from_core(Arc::clone(&self.core)).bound_to(key.generation())?;
        let (sender, events) = crate::tokio::control::ControlMode::attach_with_limits(
            &server,
            window.session_id(),
            limits,
        )
        .await?
        .split();

        // One session can hold many panes, and the connection carries all of
        // them, so narrowing happens before the caller reads.
        let watched = sender
            .watch_pane(self.id())
            .await
            .and_then(|ending| match ending {
                Some(cause) => Err(Error::PaneOutputEnded { cause }),
                None => Ok(()),
            });
        if let Err(error) = watched {
            drop(sender);
            return Err(events.shutdown_after_error(error).await);
        }

        Ok(
            crate::tokio::control::PaneOutput::new(self.id().clone(), events, sender)
                .with_capture(server, key),
        )
    }

    /// Capture the pane's visible contents, one entry per line.
    ///
    /// Lines are [`TmuxText`] because a terminal's contents are arbitrary
    /// bytes, not guaranteed UTF-8.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn capture(&self) -> Result<Vec<TmuxText>, Error> {
        self.capture_with(CaptureOptions::visible()).await
    }

    /// Read the pane's contents, choosing how much and in what form.
    ///
    /// [`Pane::capture`] reads the visible screen. This reaches into
    /// scrollback, which is where the output a caller is looking for has
    /// usually gone by the time anyone asks.
    /// Hook output is excluded. A joined capture with an unqualified client
    /// and daemon pair requires empty `after-capture-pane` hooks.
    ///
    /// # Errors
    ///
    /// Returns an error for a closed pane, a failed hook, an incomplete or late
    /// observation, or joined output that cannot be isolated with this client.
    /// [`Error::CaptureRangeChanged`] means scrollback changed before the
    /// range could be captured. A retry observes the current extent.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-pane-capture-with-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40).command("cat"), async |session| {
    /// use libtmux::tokio::CaptureOptions;
    ///
    /// let pane = session.panes().await?.remove(0);
    ///
    /// let visible = pane.capture_with(CaptureOptions::visible()).await?;
    /// let everything = pane.capture_with(CaptureOptions::history()).await?;
    /// assert!(everything.len() >= visible.len());
    ///
    /// let last_ten = pane.capture_with(CaptureOptions::visible().start(-10)).await?;
    /// assert!(last_ten.len() >= visible.len());
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn capture_with(&self, options: CaptureOptions) -> Result<Vec<TmuxText>, Error> {
        let deadline = self.core.operation_deadline();
        let version = self.capture_version_until(deadline).await?;
        let pending = options.is_pending_escape();
        let (_, bytes) = self.capture_until(options, &version, deadline).await?;
        if pending && (bytes.is_empty() || bytes == b"\n") {
            return Ok(Vec::new());
        }
        Ok(split_lines(&bytes))
    }

    /// Read the output of the program that `start` put here, while the pane holds it.
    ///
    /// The pane had `height` rows when the program started.
    pub(in crate::tokio) async fn capture_program(
        &self,
        start: CreationNonce,
        options: CaptureOptions,
        limits: ProgramOutputLimits,
        height: u32,
    ) -> Result<ProgramOutput, Error> {
        let deadline = self.core.operation_deadline();
        let version = self.capture_version_until(deadline).await?;
        let command = options.lower(self.id().as_ref(), &version)?;
        let (first, last) = options.range_arguments();
        let server = crate::tokio::Server::from_core(Arc::clone(&self.core));
        let pane = ProgramPane::new(self.id(), start);
        let (observed, program) = server.observe_program_until(pane, deadline).await?;
        let read = server.capture_observed_until(
            &observed,
            self.key(),
            &command,
            (first.as_deref(), last.as_deref()),
            false,
            deadline,
        );
        match read.await {
            Err(error) if !matches!(error, Error::CaptureRangeChanged) => {
                // tmux does not say that it refused the read because of what the pane holds.
                match server.observe_program_until(pane, deadline).await {
                    Err(changed) if changed.is_object_gone() => Err(changed),
                    _ => Err(error),
                }
            }
            read => {
                let rows = split_lines(&read?);
                // Looked for after the rows were read. Nothing puts the mark back, so they were
                // complete when it is still there now.
                let marked = server.program_is_marked(pane).await?;
                Ok(program.output(rows, limits, height, marked))
            }
        }
    }

    async fn capture_version_until(&self, deadline: Option<Instant>) -> Result<TmuxVersion, Error> {
        self.core.format_version_until(deadline).await
    }

    async fn capture_until(
        &self,
        options: CaptureOptions,
        version: &TmuxVersion,
        deadline: Option<Instant>,
    ) -> Result<(bool, Vec<u8>), Error> {
        let server = crate::tokio::Server::from_core(Arc::clone(&self.core));
        if !options.is_joined() || options.is_pending_escape() {
            let command = options.lower(self.id().as_ref(), version)?;
            let (start, end) = options.range_arguments();
            let bytes = server
                .capture_ordinary_until(
                    self.key(),
                    &command,
                    (start.as_deref(), end.as_deref()),
                    options.is_pending_escape(),
                    deadline,
                )
                .await?;
            return Ok((false, bytes));
        }
        options.require_supported(version)?;
        let binary = self
            .core
            .capabilities_until(deadline)
            .await?
            .tmux_version()
            .clone();
        binary.ensure_supported()?;
        if capture_pair_qualified(&binary, version) {
            let probe = libtmux_core::OrdinaryGenerationProbe::new(
                crate::tokio::internal::operation::nonce()?,
            );
            let arguments = libtmux_core::Capture::joined_arguments(
                server.socket_path(),
                self.key(),
                version,
                options,
                &probe,
            )?;
            let (result, late) = self
                .core
                .execute_guarded_observation(
                    arguments,
                    Command::new("capture-pane").summary(),
                    crate::tokio::internal::operation::OperationContext::observation(deadline),
                )
                .await?;
            if let Some(error) = crate::tokio::CommandResult::server_gone_for_observation(
                server.socket_path(),
                "capture-pane",
                &result,
                late,
            ) {
                return Err(error);
            }
            let status = result.exit_code();
            let (stdout, stderr) = result.into_streams();
            return libtmux_core::Reply::new(status, stdout, stderr.len(), late)
                .joined_capture(self.key().generation(), &probe);
        }
        let command = options.lower(self.id().as_ref(), version)?;
        let observed = server
            .observe_pane_until(self.id().clone(), deadline)
            .await?;
        let mut arguments = observed.capture_look_arguments(server.socket_path(), self.key())?;
        arguments.extend(command.logical_words().skip(4).map(OsStr::to_os_string));
        let prefix =
            libtmux_core::OrdinaryCapturePrefix::new(crate::tokio::internal::operation::nonce()?);
        prefix.insert(&mut arguments, self.id())?;
        let (result, late) = server
            .execute_pane_read(
                arguments,
                "capture-pane",
                Some(self.key().generation()),
                deadline,
            )
            .await?;
        if let Some(error) = crate::tokio::CommandResult::server_gone_for_observation(
            server.socket_path(),
            "capture-pane",
            &result,
            late,
        ) {
            return Err(error);
        }
        let status = result.exit_code();
        let (stdout, stderr) = result.into_streams();
        prefix
            .decode(status, stdout, &stderr, late)
            .map(|bytes| (observed.pane_dead(), bytes))
            .map_err(Into::into)
    }

    /// Capture with the per-line flags tmux records, marking shell prompts.
    ///
    /// tmux records where a prompt and its output begin from the OSC 133
    /// sequences a shell emits, and keeps those marks as lines scroll into
    /// history. That is what answers "show me the last command's output"
    /// exactly, rather than by guessing at a prompt's shape.
    ///
    /// Every [`CapturedLine::starts_prompt`] is `false` when the pane's shell
    /// does not emit OSC 133, which is the common case: fish does, bash and
    /// zsh do not without shell integration installed. An empty result is a
    /// real answer about the shell, not a failure.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedCapability`] below tmux 3.7, which is where
    /// `capture-pane -F` arrived, and an error when tmux refuses the capture.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::CaptureOptions;
    ///
    /// # let name = format!("doc-pane-capture-lines-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40).command("exec /bin/sh"), async |session| {
    /// let pane = session.panes().await?.remove(0);
    ///
    /// if server.daemon_version().await?.has_behavior(&libtmux::tokio::since::CAPTURE_LINE_FLAGS) {
    ///     let lines = pane.capture_lines(CaptureOptions::history()).await?;
    ///     // Without shell integration nothing is marked, which is an answer.
    ///     let prompts = lines.iter().filter(|line| line.starts_prompt).count();
    ///     assert!(prompts <= lines.len());
    /// }
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn capture_lines(&self, options: CaptureOptions) -> Result<Vec<CapturedLine>, Error> {
        Ok(self
            .capture_with(options.line_flags())
            .await?
            .into_iter()
            .map(|row| CapturedLine::parse(&row))
            .collect())
    }

    /// Wait until this pane's output contains `needle`.
    ///
    /// [`Pane::wait_until`] takes a predicate over the lines instead.
    ///
    /// Polls rather than streams, so it needs no feature: a caller who
    /// dispatches a command needs to know when it finished, and
    /// [`Pane::send_keys`] without that is half an operation. A control-mode
    /// subscription would answer sooner and is not available in a default
    /// build.
    ///
    /// Looks are 120ms apart, keeping a wait under ten looks a second. Each
    /// includes one capture and may include metadata or qualification reads.
    /// The first look runs before the first sleep, so any matching text already
    /// in scrollback or on the visible screen — including an interactive shell
    /// echoing the command just sent — satisfies the wait at once. Wait on text
    /// computed or assembled at runtime when confirming fresh output rather
    /// than echoed command lines; use [`Pane::wait_until`] for structured line
    /// predicates and [`Pane::wait_for_exit`] for process completion.
    /// A positive `within` shorter than one interval allows at most one look.
    /// A zero duration checks the current screen once.
    ///
    /// Each look reads the scrollback rather than the visible screen, and
    /// joins lines tmux wrapped. Both matter for correctness rather than
    /// completeness: text that scrolled off before the look would otherwise
    /// be missed and reported as absent, and a line wider than the pane
    /// arrives split, so a needle spanning the wrap point would never match.
    ///
    /// A pane whose process ends answers [`PaneWait::Dead`] rather than
    /// running to the deadline, because waiting longer cannot change it. So
    /// does a pane that tmux removes mid-wait and a server that exits
    /// mid-wait. The answer carries no text: the wait keeps none, so output seen
    /// before the pane or server ended is not recoverable from it.
    ///
    /// A [`Pane::capture`] called immediately after this returns can
    /// occasionally miss the very output that satisfied the wait: tmux's own
    /// redraw of the screen a fast, multi-byte-heavy write produced can still
    /// be in flight when the next `capture-pane` reads it, independent of
    /// this crate. Raw tmux shows the same gap running the equivalent
    /// `send-keys`/`capture-pane` sequence directly. A caller sensitive to
    /// this should retry the capture rather than trust it on the first look.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses a capture for a
    /// reason other than the pane or server ending, which is [`PaneWait::Dead`].
    /// Running out of time is [`PaneWait::TimedOut`], not an error.
    ///
    /// # Cancel safety
    ///
    /// Nothing happened. A look only reads, so output a dropped wait missed
    /// stays in the scrollback, up to `history-limit`, for the next wait.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::PaneWait;
    /// use std::time::Duration;
    ///
    /// # let name = format!("doc-pane-wait-for-text-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40).command("exec /bin/sh"), async |session| {
    /// # let pane = session.panes().await?.remove(0);
    /// // Compute the waited text so shell command echo cannot satisfy the wait.
    /// pane.send_line("printf '%s\\n' $((20 + 22))").await?;
    ///
    /// let seen = pane.wait_for_text("42", Duration::from_secs(10)).await?;
    /// assert_eq!(seen, PaneWait::Arrived);
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn wait_for_text(
        &self,
        needle: impl AsRef<[u8]>,
        within: Duration,
    ) -> Result<PaneWait, Error> {
        let needle = needle.as_ref();
        self.look_until(within, |text, _| contains(text, needle))
            .await
    }

    /// Wait for tmux to retain this pane's exit status or signal.
    ///
    /// Set `remain-on-exit` before the process ends to keep the report.
    /// This method leaves the option unchanged. If tmux removes the pane
    /// first, the result is [`PaneExit::Gone`].
    ///
    /// Each look reads the current pane on the original daemon. A respawn
    /// between looks can hide an exit or replace it with the new process's
    /// result. A pane handle identifies the pane across those respawns.
    ///
    /// Looks start immediately and repeat after 120 ms. A positive `within`
    /// bounds every read and pause together. Zero allows one read under the
    /// server's request timeout. A dead pane may still lack an exit report.
    /// If neither report nor removal is visible in time, the result is
    /// [`PaneExit::TimedOut`]. Reaping the client may take additional time.
    ///
    /// # Errors
    ///
    /// Returns an error if the daemon disappears or changes, a read fails,
    /// a shorter request timeout expires, or client cleanup fails.
    ///
    /// # Cancel safety
    ///
    /// Dropping the wait cancels its client read and leaves the pane unchanged.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # async fn example(pane: &libtmux::tokio::Pane) -> Result<(), libtmux::tokio::Error> {
    /// use libtmux::tokio::PaneExit;
    /// use std::time::Duration;
    ///
    /// if let PaneExit::Exited(status) = pane.wait_for_exit(Duration::from_secs(5)).await? {
    ///     println!("status {status}");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn wait_for_exit(&self, within: Duration) -> Result<PaneExit, Error> {
        self.wait_for_exit_of(None, within).await
    }

    /// Wait for the program that `start` put here, and refuse another's exit.
    pub(in crate::tokio) async fn wait_for_program_exit(
        &self,
        start: CreationNonce,
        within: Duration,
    ) -> Result<PaneExit, Error> {
        self.wait_for_exit_of(Some(start), within).await
    }

    async fn wait_for_exit_of(
        &self,
        start: Option<CreationNonce>,
        within: Duration,
    ) -> Result<PaneExit, Error> {
        let wait = PollDeadline::new(within);
        let server = crate::tokio::Server::from_core(Arc::clone(&self.core));
        // The exit of a program whose pane is still open.
        let mut recorded = None;
        let mut open_looks = OPEN_LOOKS;
        loop {
            let limit = wait.look_limit(self);
            let look = if let Some(start) = start {
                let pane = ProgramPane::new(self.id(), start);
                let look = server.observe_program_until(pane, limit).await;
                look.map(|(observed, program)| (observed, Some(program.stage)))
            } else {
                let probe = libtmux_core::OrdinaryPaneProbe::new(
                    self.id().clone(),
                    crate::tokio::internal::operation::nonce()?,
                )
                .with_exit();
                let look = server.probe_pane_until(probe, limit).await;
                look.map(|observed| (observed, None))
            };
            let exit = match look {
                Ok((observed, stage)) if observed.key() == self.key() => {
                    let exit = observed.into_exit();
                    let again = match stage {
                        // Removing the pane would cut off what the pipe has yet to take.
                        Some(ProgramStage::Ended { piped: true }) => true,
                        Some(ProgramStage::Ended { piped: false }) if open_looks > 0 => {
                            open_looks -= 1;
                            true
                        }
                        _ => false,
                    };
                    if again {
                        recorded = exit;
                        None
                    } else {
                        exit
                    }
                }
                Ok(_) => return Err(libtmux_core::Error::InvalidKey.into()),
                Err(Error::ObjectGone { kind, .. }) if kind != ObjectKind::Program => {
                    Some(PaneExit::Gone)
                }
                Err(Error::CoreOperation { source }) if core_is_gone(&source) => {
                    Some(PaneExit::Gone)
                }
                Err(error) if wait_limit_expired(&error, wait.read_limit, limit) => {
                    return Ok(at_deadline(recorded));
                }
                Err(error) => return Err(error),
            };
            if limit.is_some_and(|end| Instant::now() >= end) {
                return if limit == wait.read_limit {
                    Ok(at_deadline(recorded))
                } else {
                    Err(libtmux_core::Error::LateObservation {
                        operation: libtmux_core::CommandKind::ListPanes,
                    }
                    .into())
                };
            }
            if let Some(exit) = exit {
                return Ok(exit);
            }
            if !wait.next_look().await {
                return Ok(at_deadline(recorded));
            }
        }
    }

    /// Wait until this pane stops producing output for `quiet_for`.
    ///
    /// For work that prints nothing recognisable at its end. Quiet is measured
    /// from the last change this saw, so it cannot be shorter than the 120ms
    /// interval [`Pane::wait_for_text`] describes: a smaller `quiet_for` is
    /// rounded up to it rather than refused. A caller wanting a specific
    /// string should say so with [`Pane::wait_for_text`], which answers as
    /// soon as it appears rather than after a silence.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses a capture.
    /// Running out of time is [`PaneWait::TimedOut`], not an error.
    ///
    /// # Cancel safety
    ///
    /// Nothing happened: a look only reads. A retry measures quiet afresh,
    /// from its own first look.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::PaneWait;
    /// use std::time::Duration;
    ///
    /// # let name = format!("doc-pane-wait-for-quiet-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40).command("exec /bin/sh"), async |session| {
    /// # let pane = session.panes().await?.remove(0);
    /// let settled = pane
    ///     .wait_for_quiet(Duration::from_millis(300), Duration::from_secs(10))
    ///     .await?;
    /// assert_eq!(settled, PaneWait::Arrived);
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn wait_for_quiet(
        &self,
        quiet_for: Duration,
        within: Duration,
    ) -> Result<PaneWait, Error> {
        let mut last_change = Instant::now();
        let mut previous: Option<Vec<u8>> = None;
        self.look_until(within, move |text, now| {
            if previous.as_deref() == Some(text) {
                return now.duration_since(last_change) >= quiet_for;
            }
            previous = Some(text.to_vec());
            last_change = now;
            false
        })
        .await
    }

    /// Wait until `settled` holds for this pane's captured lines.
    ///
    /// For what a literal [`Pane::wait_for_text`] cannot say: a line equal to
    /// something rather than containing it, a count, a pattern, the shape of
    /// the last line. `settled` sees what [`Pane::capture_with`] returns for
    /// `CaptureOptions::history().join_wrapped()`: scrollback and screen, one
    /// entry per line, a line tmux wrapped joined back into one, and the
    /// screen's unused rows as empty lines at the end.
    ///
    /// Looks are the ones [`Pane::wait_for_text`] describes: 120ms apart,
    /// the first before any sleep, so lines already there answer at once. A
    /// pane whose process ends answers [`PaneWait::Dead`] rather than running
    /// to the deadline. It polls even on a handle routed through
    /// `Server::over_control_mode`, because that connection's `%output`
    /// belongs to whoever reads its events, so waking on it would attach a
    /// second client per wait to save under three milliseconds on a marker
    /// (`benches/waits.rs`).
    ///
    /// A `query::Matcher` over one line fits as
    /// `|lines| lines.iter().any(|line| matcher.matches(line))`.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or refuses a look, which
    /// includes a pane that has been closed. Running out of time is
    /// [`PaneWait::TimedOut`], not an error.
    ///
    /// # Cancel safety
    ///
    /// Nothing happened. A look only reads, so a future dropped mid-look
    /// leaves tmux as it was, and output produced in the meantime stays in the
    /// scrollback, up to `history-limit`, for the next wait to find.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::PaneWait;
    /// use std::time::Duration;
    ///
    /// # let name = format!("doc-pane-wait-until-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40).command("exec /bin/sh"), async |session| {
    /// # let pane = session.panes().await?.remove(0);
    /// // The leading `echo` starts the output on a row of its own: keys sent
    /// // before the shell's first prompt would otherwise print `$ tick`.
    /// pane.send_line("echo; for n in 1 2 3; do echo tick; done").await?;
    ///
    /// // The echoed command contains `tick`; only the output is a line equal to it.
    /// let ticked = pane
    ///     .wait_until(Duration::from_secs(10), |lines| {
    ///         lines.iter().filter(|line| **line == "tick").count() == 3
    ///     })
    ///     .await?;
    /// assert_eq!(ticked, PaneWait::Arrived);
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn wait_until(
        &self,
        within: Duration,
        mut settled: impl FnMut(&[TmuxText]) -> bool,
    ) -> Result<PaneWait, Error> {
        self.look_until(within, |text, _| {
            let lines = split_lines(text);
            settled(&lines)
        })
        .await
    }

    async fn ended_after_failed_look(&self, deadline: Instant) -> Result<bool, Error> {
        let socket = self.key().server_identity().socket_path();
        while Instant::now() < deadline {
            let Ok(nonce) = crate::tokio::internal::operation::nonce() else {
                return Ok(false);
            };
            let probe = libtmux_core::OrdinaryPaneProbe::new(self.id().clone(), nonce);
            let (result, late) = self
                .core
                .execute_guarded_observation(
                    probe.arguments(),
                    Command::new("run-shell").summary(),
                    crate::tokio::internal::operation::OperationContext::observation(Some(
                        deadline,
                    )),
                )
                .await?;
            if crate::tokio::CommandResult::server_gone_for_observation(
                socket,
                "pane wait",
                &result,
                late,
            )
            .is_some()
            {
                return Ok(true);
            }
            // During shutdown tmux can close a newly accepted client before
            // it reports the selected socket. A later probe can confirm absence.
            if !late
                && result.exit_code() == Some(1)
                && result.stdout().is_empty()
                && result.stderr() == b"server exited unexpectedly\n"
            {
                if deadline.saturating_duration_since(Instant::now()) <= POLL_INTERVAL {
                    break;
                }
                sleep(POLL_INTERVAL).await;
                continue;
            }
            return Ok(
                match probe.decode(
                    socket,
                    result.exit_code(),
                    result.stdout(),
                    result.stderr(),
                    late,
                ) {
                    Ok(observed) => observed.key() != self.key(),
                    Err(libtmux_core::Error::PaneNotFound(_) | libtmux_core::Error::StalePane) => {
                        true
                    }
                    Err(_) => false,
                },
            );
        }
        Ok(false)
    }

    /// The shared loop: look, decide, sleep, repeat until the deadline.
    async fn look_until(
        &self,
        within: Duration,
        mut settled: impl FnMut(&[u8], Instant) -> bool,
    ) -> Result<PaneWait, Error> {
        // Scrollback rather than the visible screen, and wrapped lines joined:
        // output that scrolled away would read as absent, and a needle
        // spanning a wrap point would never match.
        let options = CaptureOptions::history().join_wrapped();
        let wait = PollDeadline::new(within);
        let wait_limit = wait.read_limit;
        let mut observation_deadline = wait.look_limit(self);
        let version = match self.capture_version_until(observation_deadline).await {
            Err(error) if wait_limit_expired(&error, wait_limit, observation_deadline) => {
                return Ok(PaneWait::TimedOut);
            }
            other => other?,
        };

        loop {
            let (dead, text) = match self
                .capture_until(options, &version, observation_deadline)
                .await
            {
                Ok(result) => result,
                Err(error) if is_gone(&error) => return Ok(PaneWait::Dead),
                Err(error) if wait_limit_expired(&error, wait_limit, observation_deadline) => {
                    return Ok(PaneWait::TimedOut);
                }
                Err(error) => {
                    if let Some(end) =
                        confirmation_deadline(&error, observation_deadline, wait.retry_limit)
                    {
                        return finish_confirmation(error, self.ended_after_failed_look(end).await);
                    }
                    return Err(error);
                }
            };

            let now = Instant::now();
            if wait_limit.is_some_and(|end| now >= end) {
                return Ok(PaneWait::TimedOut);
            }
            if settled(&text, now) {
                return Ok(if wait_limit.is_some_and(|end| Instant::now() >= end) {
                    PaneWait::TimedOut
                } else {
                    PaneWait::Arrived
                });
            }

            // A pane whose process ended will not produce more, so holding it
            // to the deadline reports the wrong thing slowly.
            if dead {
                return Ok(PaneWait::Dead);
            }

            if !wait.next_look().await {
                return Ok(PaneWait::TimedOut);
            }
            observation_deadline = wait.look_limit(self);
        }
    }
}

/// How many looks find an exit in an open pane without a pipe before the wait returns it.
///
/// tmux can record a program's exit before it has read the last of the output,
/// and closes the pane once it has. A process the program left on the terminal
/// can keep the pane open for good. While the pane has a pipe that is read,
/// tmux closes it at the first moment when neither has output left.
const OPEN_LOOKS: u8 = 3;

struct PollDeadline {
    retry_limit: Option<Instant>,
    read_limit: Option<Instant>,
}

impl PollDeadline {
    fn new(within: Duration) -> Self {
        let retry_limit = Instant::now().checked_add(within);
        // Zero permits one read under the server's own deadline.
        Self {
            retry_limit,
            read_limit: retry_limit.filter(|_| !within.is_zero()),
        }
    }

    fn look_limit(&self, pane: &Pane) -> Option<Instant> {
        pane.core
            .operation_deadline()
            .into_iter()
            .chain(self.read_limit)
            .min()
    }

    async fn next_look(&self) -> bool {
        let pause = self.retry_limit.map_or(POLL_INTERVAL, |end| {
            POLL_INTERVAL.min(end.saturating_duration_since(Instant::now()))
        });
        if pause.is_zero() {
            return false;
        }
        sleep(pause).await;
        self.retry_limit.is_none_or(|end| Instant::now() < end)
    }
}

fn at_deadline(recorded: Option<PaneExit>) -> PaneExit {
    recorded.unwrap_or(PaneExit::TimedOut)
}

fn wait_limit_expired(error: &Error, wait: Option<Instant>, look: Option<Instant>) -> bool {
    wait == look && wait.is_some_and(|end| Instant::now() >= end) && error.is_wait_timeout()
}

fn finish_confirmation(
    primary: Error,
    confirmation: Result<bool, Error>,
) -> Result<PaneWait, Error> {
    match confirmation {
        Ok(true) => Ok(PaneWait::Dead),
        Err(Error::OperationAndCleanup { cleanup, .. }) => {
            Error::after_cleanup(Err(primary), Err(*cleanup))
        }
        Err(cleanup @ Error::WaitChild { .. }) => Error::after_cleanup(Err(primary), Err(cleanup)),
        Err(Error::OperationCleanupPending { .. } | Error::ShutdownPending) => {
            Err(Error::OperationCleanupPending {
                source: Box::new(primary),
            })
        }
        Ok(false) | Err(_) => Err(primary),
    }
}

fn confirmation_deadline(
    error: &Error,
    observation: Option<Instant>,
    wait: Option<Instant>,
) -> Option<Instant> {
    // A disappearing daemon can end a control read without a complete block.
    // Only an independent, timely metadata read may settle that ambiguity.
    if !matches!(error, Error::CoreOperation { source } if matches!(source.as_ref(),
        libtmux_core::Error::FramedRead
        | libtmux_core::Error::Command { operation: libtmux_core::CommandKind::CapturePane, late: false, .. }
    )) {
        return None;
    }
    observation
        .into_iter()
        .chain(wait)
        .min()
        .filter(|deadline| Instant::now() < *deadline)
}

/// Whether a failed look means the pane, or the server holding it, ended.
///
/// Waiting longer cannot change either, so both answer [`PaneWait::Dead`].
fn is_gone(error: &Error) -> bool {
    match error {
        Error::ObjectGone { .. }
        | Error::ServerGenerationChanged { .. }
        | Error::ServerGone { .. } => true,
        Error::OperationFailure { source, .. } => is_gone(source),
        Error::CoreOperation { source } => core_is_gone(source),
        _ => false,
    }
}

fn core_is_gone(error: &libtmux_core::Error) -> bool {
    match error {
        libtmux_core::Error::PaneNotFound(_) | libtmux_core::Error::StalePane => true,
        libtmux_core::Error::ObservationFailed { source, .. }
        | libtmux_core::Error::AdmissionFailed { source } => core_is_gone(source),
        _ => false,
    }
}

fn capture_pair_qualified(client: &TmuxVersion, daemon: &TmuxVersion) -> bool {
    // One-shot EOF and file acknowledgements changed without a protocol bump.
    client == daemon
        || matches!(
            (client.raw(), daemon.raw()),
            ("3.3a", "3.4") | ("3.7", "3.8") | ("3.8", "3.7")
        )
}

/// Split `capture-pane` output into lines.
///
/// Check emptiness before stripping tmux's terminating newline so an empty
/// byte slice produces no lines while a single blank row (`b"\n"`) retains
/// cardinality 1 (`[""]`).
fn split_lines(stdout: &[u8]) -> Vec<TmuxText> {
    if stdout.is_empty() {
        return Vec::new();
    }
    let stdout = stdout.strip_suffix(b"\n").unwrap_or(stdout);

    stdout
        .split(|byte| *byte == b'\n')
        .map(|line| TmuxText::from(line.to_vec()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_lines_preserves_blank_row_cardinality() {
        assert!(split_lines(b"").is_empty());
        assert_eq!(split_lines(b"\n"), vec![TmuxText::from("")]);
        assert_eq!(
            split_lines(b"\n\n"),
            vec![TmuxText::from(""), TmuxText::from("")]
        );
        assert_eq!(split_lines(b"abc\n"), vec![TmuxText::from("abc")]);
        assert_eq!(
            split_lines(b"abc\n\n"),
            vec![TmuxText::from("abc"), TmuxText::from("")]
        );
    }

    #[test]
    fn missing_objects_do_not_hide_nested_cleanup_evidence() {
        let gone = || Error::from(libtmux_core::Error::StalePane);
        let cleanup = || {
            Error::wait_child(
                1,
                Command::new("capture-pane").summary(),
                std::io::ErrorKind::PermissionDenied.into(),
            )
        };
        for error in [
            Error::after_cleanup::<()>(Err(gone()), Err(cleanup())).unwrap_err(),
            Error::OperationCleanupPending {
                source: Box::new(gone()),
            },
            Error::from(libtmux_core::Error::CleanupPending(Box::new(
                libtmux_core::Error::StalePane,
            ))),
            Error::from(libtmux_core::Error::ObservationFailed {
                operation: libtmux_core::CommandKind::CapturePane,
                source: Box::new(libtmux_core::Error::Cleanup {
                    primary: Box::new(libtmux_core::Error::StalePane),
                    errors: libtmux_core::supervision::CleanupErrors {
                        kill: Some(std::io::ErrorKind::PermissionDenied.into()),
                        reap: None,
                    },
                }),
            }),
        ] {
            assert!(
                error.is_object_gone(),
                "the public kind follows the primary"
            );
            assert!(
                !is_gone(&error),
                "a wait must retain cleanup evidence: {error:?}"
            );
            assert!(!is_gone(&Error::OperationFailure {
                effect: libtmux_core::Effect::Observation,
                receipt: None,
                source: Box::new(error)
            }));
        }
        assert!(is_gone(&gone()));
    }

    #[test]
    fn confirmation_cleanup_preserves_each_original_capture_cause() {
        let timeout = || {
            Error::timeout(
                2,
                Command::new("run-shell").summary(),
                Duration::from_secs(5),
            )
        };
        let cleanup = || {
            Error::wait_child(
                2,
                Command::new("run-shell").summary(),
                std::io::ErrorKind::PermissionDenied.into(),
            )
        };
        for command in [false, true] {
            let primary = || {
                if command {
                    libtmux_core::Error::Command {
                        operation: libtmux_core::CommandKind::CapturePane,
                        status: Some(1),
                        diagnostic_len: 0,
                        late: false,
                    }
                    .into()
                } else {
                    libtmux_core::Error::FramedRead.into()
                }
            };
            let assert_primary = |error: &Error| {
                assert!(
                    matches!(error, Error::CoreOperation { source } if match source.as_ref() {
                        libtmux_core::Error::FramedRead => !command,
                        libtmux_core::Error::Command { operation: libtmux_core::CommandKind::CapturePane, status: Some(1), late: false, .. } => command,
                        _ => false,
                    })
                );
            };
            for confirmation in [
                Error::after_cleanup::<()>(Err(timeout()), Err(cleanup())).unwrap_err(),
                cleanup(),
            ] {
                let error = finish_confirmation(primary(), Err(confirmation)).unwrap_err();
                let Error::OperationAndCleanup { primary, cleanup } = error else {
                    unreachable!()
                };
                assert_primary(&primary);
                assert!(matches!(*cleanup, Error::WaitChild { request_id: 2, .. }));
            }
            for confirmation in [
                Error::OperationCleanupPending {
                    source: Box::new(timeout()),
                },
                Error::ShutdownPending,
            ] {
                let error = finish_confirmation(primary(), Err(confirmation)).unwrap_err();
                let Error::OperationCleanupPending { source } = error else {
                    unreachable!()
                };
                assert_primary(&source);
            }
            for confirmation in [
                Ok(false),
                Err(timeout()),
                Err(libtmux_core::Error::InvalidKey.into()),
            ] {
                assert_primary(&finish_confirmation(primary(), confirmation).unwrap_err());
            }
        }
    }

    #[test]
    fn only_ambiguous_capture_errors_get_an_absence_check() {
        use libtmux_core::{CommandKind, Error as CoreError};

        let end = Some(Instant::now() + Duration::from_secs(5));
        for error in [
            CoreError::FramedRead,
            CoreError::Command {
                operation: CommandKind::CapturePane,
                status: Some(1),
                diagnostic_len: 0,
                late: false,
            },
        ] {
            assert_eq!(confirmation_deadline(&error.into(), end, end), end);
        }
        for error in [
            CoreError::Command {
                operation: CommandKind::CapturePane,
                status: Some(1),
                diagnostic_len: 0,
                late: true,
            },
            CoreError::Command {
                operation: CommandKind::NewSession,
                status: Some(1),
                diagnostic_len: 0,
                late: false,
            },
            CoreError::Command {
                operation: CommandKind::ListPanes,
                status: Some(1),
                diagnostic_len: 0,
                late: false,
            },
            CoreError::LateObservation {
                operation: CommandKind::CapturePane,
            },
            CoreError::Deadline,
            CoreError::Cancelled,
        ] {
            assert_eq!(confirmation_deadline(&error.into(), end, end), None);
        }
        let timeout = Error::timeout(
            1,
            Command::new("capture-pane").summary(),
            Duration::from_secs(5),
        );
        assert_eq!(confirmation_deadline(&timeout, end, end), None);
    }

    #[test]
    fn an_absence_check_needs_an_unexpired_finite_original_bound() {
        let now = Instant::now();
        let early = Some(now + Duration::from_secs(5));
        let later = Some(now + Duration::from_secs(10));
        let elapsed = Some(now - Duration::from_secs(1));
        let error = libtmux_core::Error::FramedRead.into();
        for (observation, wait, expected) in [
            (early, later, early),
            (later, early, early),
            (None, early, early),
            (early, None, early),
            (None, None, None),
            (elapsed, early, None),
            (early, elapsed, None),
            (None, elapsed, None),
        ] {
            assert_eq!(confirmation_deadline(&error, observation, wait), expected);
        }
    }
}
