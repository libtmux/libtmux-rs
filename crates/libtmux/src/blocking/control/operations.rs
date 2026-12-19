use std::time::Duration;

use libtmux_core::PaneId;

use super::{BlockResult, ControlSender, PaneOutputEnd, RequestKind, Subscription};
use crate::blocking::{Command, ObjectError as Error, Server};

impl ControlSender {
    pub(in crate::blocking) fn native_server(&self) -> &Server {
        &self.shared.native_server
    }

    pub(in crate::blocking) fn generation(&self) -> crate::blocking::ServerGeneration {
        self.shared.identity.generation()
    }

    pub(in crate::blocking) fn version(&self) -> &crate::blocking::TmuxVersion {
        self.shared.identity.version()
    }

    pub(in crate::blocking) fn line_limit(&self) -> usize {
        self.shared.limits.max_line_bytes.saturating_sub(1)
    }

    #[cfg(feature = "plan")]
    pub(in crate::blocking) fn create_session(
        &self,
        request: libtmux_core::NewSession,
    ) -> Result<libtmux_core::CreatedSession, Error> {
        let native = self.native_server();
        let options = native
            .core
            .request(std::time::Instant::now().checked_add(self.timeout))?;
        let nonce = crate::blocking::fresh_nonce(&options)?;
        let mut arguments = vec!["-N".into()];
        self.generation().queue_guard().extend_argv(&mut arguments);
        arguments.push(";".into());
        arguments.extend(request.ordinary_arguments(nonce));
        let (output, late) = native.core.children.dispatch_ordinary(
            native
                .core
                .command(self.version().fence_ordinary_argv(arguments)),
            options,
            Some((
                native.socket_path().to_owned(),
                nonce,
                libtmux_core::CreationKind::Session,
            )),
            false,
        )?;
        libtmux_core::Reply::new(
            output.status.code(),
            output.stdout,
            output.stderr.len(),
            late,
        )
        .ordinary_creation_with_diagnostic(request, native.socket_path(), nonce, &output.stderr)
        .map_err(Into::into)
    }

    /// Set the time allowed for each subsequent command on this sender.
    #[must_use]
    pub fn reply_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Report whether the shared connection has stopped accepting commands.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.shared.stop.load(std::sync::atomic::Ordering::Acquire)
            || self.shared.ended.load(std::sync::atomic::Ordering::Acquire)
            || self.shared.lock().terminal.is_some()
    }

    fn require_reply(reply: BlockResult, operation: &'static str) -> Result<BlockResult, Error> {
        reply.require_success(operation)
    }

    fn ordered(&self, command: &Command, kind: RequestKind) -> Result<(), Error> {
        let sensitive = command.summary().sensitive_argument_count() > 0;
        let reply =
            BlockResult::from(self.send_kind(command, kind)?).with_sensitive_input(sensitive);
        Self::require_reply(reply, "refresh-client").map(|_| ())
    }

    /// Mute one pane on this connection, using pause on affected tmux versions.
    ///
    /// # Errors
    ///
    /// Returns an admission, connection or tmux refusal error.
    pub fn mute_pane(&self, pane: &PaneId) -> Result<(), Error> {
        let state = if self
            .version()
            .has_behavior(&libtmux_core::since::CONTROL_PANE_OFF)
        {
            "off"
        } else {
            "pause"
        };
        self.ordered(
            &Command::new("refresh-client")
                .arg("-A")
                .arg(format!("{pane}:{state}")),
            if state == "pause" {
                RequestKind::Pause(pane.clone())
            } else {
                RequestKind::Ordinary
            },
        )
    }

    /// Resume output muted or paused for this connection.
    ///
    /// Bytes already skipped are not replayed.
    ///
    /// # Errors
    ///
    /// Returns an admission, connection or tmux refusal error.
    pub fn unmute_pane(&self, pane: &PaneId) -> Result<(), Error> {
        self.ordered(
            &Command::new("refresh-client")
                .arg("-A")
                .arg(format!("{pane}:on"))
                .arg("-A")
                .arg(format!("{pane}:continue")),
            RequestKind::Continue(pane.clone()),
        )
    }

    /// Resume a pane after an explicit mute or a back-pressure pause.
    ///
    /// # Errors
    ///
    /// Returns the same failures as [`Self::unmute_pane`].
    pub fn resume_pane(&self, pane: &PaneId) -> Result<(), Error> {
        self.unmute_pane(pane)
    }

    /// Subscribe to a format for one target class on this connection.
    ///
    /// tmux sends the initial value and then reports changes. Reading the
    /// next event blocks while the connection is quiet. Event `name` and
    /// `value` fields are [`crate::TmuxText`] values without `Display`: print
    /// with `.display_lossy()`, compare UTF-8 literals with `== "..."`, or
    /// read raw bytes with `.as_bytes()`.
    ///
    /// # Errors
    ///
    /// Rejects invalid names, closed connections and tmux refusals.
    pub fn subscribe(
        &self,
        name: &str,
        watching: &Subscription,
        format: &str,
    ) -> Result<(), Error> {
        if !libtmux_core::control::valid_subscription_name(name.as_bytes()) {
            return Err(Error::control_mode_invalid_subscription());
        }
        Self::require_reply(
            self.send(
                Command::new("refresh-client")
                    .arg("-B")
                    .arg(format!("{name}:{watching}:{format}")),
            )?,
            "refresh-client",
        )
        .map(|_| ())
    }

    /// Stop a named format subscription on this connection.
    ///
    /// # Errors
    ///
    /// Rejects invalid names, closed connections and tmux refusals.
    pub fn unsubscribe(&self, name: &str) -> Result<(), Error> {
        if !libtmux_core::control::valid_subscription_name(name.as_bytes()) {
            return Err(Error::control_mode_invalid_subscription());
        }
        Self::require_reply(
            self.send(Command::new("refresh-client").arg("-B").arg(name))?,
            "refresh-client",
        )
        .map(|_| ())
    }

    /// Ask tmux to pause panes when this connection falls behind.
    ///
    /// # Errors
    ///
    /// Returns an admission, connection or tmux refusal error.
    pub fn pause_after(&self, behind: Duration) -> Result<(), Error> {
        Self::require_reply(
            self.send(
                Command::new("refresh-client")
                    .arg("-f")
                    .arg(format!("pause-after={}", behind.as_secs())),
            )?,
            "refresh-client",
        )
        .map(|_| ())
    }

    fn pane_ids(&self, all: bool) -> Result<Vec<PaneId>, Error> {
        let reply = Self::require_reply(
            self.send(
                Command::new("list-panes")
                    .arg(if all { "-a" } else { "-s" })
                    .arg("-F")
                    .arg("#{pane_id}"),
            )?,
            "list-panes",
        )?;
        let mut ids = Vec::new();
        for block in reply.blocks() {
            if block.output().is_empty() {
                continue;
            }
            for bytes in block
                .output()
                .strip_suffix(b"\n")
                .unwrap_or(block.output())
                .split(|byte| *byte == b'\n')
            {
                let invalid = |detail| Error::from_unreadable_format_value("#{pane_id}", detail);
                let raw = std::str::from_utf8(bytes)
                    .map_err(|_| invalid(crate::blocking::IdParseError::new('%')))?;
                ids.push(raw.parse().map_err(invalid)?);
            }
        }
        Ok(ids)
    }

    fn watch_only_inner(&self, panes: &[PaneId]) -> Result<(bool, bool), Error> {
        let listed = self.pane_ids(false)?;
        let mut effect = false;
        let mut present = false;
        for pane in listed {
            if panes.contains(&pane) {
                present = true;
                continue;
            }
            self.mute_pane(&pane).map_err(|error| {
                if effect {
                    error.after_effect("watch-only")
                } else {
                    error
                }
            })?;
            effect = true;
        }
        Ok((present, effect))
    }

    /// Receive output only from the named panes in the attached session.
    ///
    /// Repeat after topology changes. A later failure can follow accepted mutes.
    ///
    /// # Errors
    ///
    /// Returns listing, connection or mute failures, preserving partial effects.
    pub fn watch_only(&self, panes: &[PaneId]) -> Result<(), Error> {
        self.watch_only_inner(panes).map(|_| ())
    }

    pub(in crate::blocking) fn watch_pane(
        &self,
        pane: &PaneId,
    ) -> Result<Option<PaneOutputEnd>, Error> {
        let (present, effect) = self.watch_only_inner(std::slice::from_ref(pane))?;
        if present {
            return Ok(None);
        }
        let exists = self.pane_exists(pane).map_err(|error| {
            if effect {
                error.after_effect("watch-only")
            } else {
                error
            }
        })?;
        Ok(Some(if exists {
            PaneOutputEnd::PaneOutsideSession
        } else {
            PaneOutputEnd::PaneGone
        }))
    }

    pub(in crate::blocking) fn pane_exists(&self, pane: &PaneId) -> Result<bool, Error> {
        self.pane_ids(true).map(|ids| ids.contains(pane))
    }
}
