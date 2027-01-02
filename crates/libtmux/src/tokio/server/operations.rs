use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use super::Server;
use crate::tokio::formats::{TmuxText, TransportDialect, split_quoted_rows};
use crate::tokio::internal::listing;
#[cfg(feature = "control-mode")]
use crate::tokio::internal::scoped;
use crate::tokio::{
    Command, Error, ListingDecodeError, NewSession, Pane, ReleaseVersion, Session, escape_format,
};
use libtmux_core::driver::capabilities::RUN_SHELL_OUTPUT_IN_COPY_MODE;

pub(super) use libtmux_core::server_types::parse_access_rule;
pub use libtmux_core::server_types::{AccessMode, AccessRule, Chooser, Principal, PromptKind};

impl Server {
    /// Kill the session recorded in a receipt, including one returned by a failed hook.
    ///
    /// # Errors
    ///
    /// Refuses another endpoint or daemon generation and reports a missing
    /// session as [`crate::tokio::ErrorKind::ObjectGone`]. A replacement
    /// daemon returns `Error::OperationFailure` with `Effect::NotSubmitted`
    /// wrapping `Error::ServerGenerationChanged`, so check
    /// [`Error::is_object_gone`] or [`Error::kind`] rather than matching
    /// `ServerGenerationChanged` at the top level. Check
    /// [`Error::operation_effect`] before replaying a failed cleanup.
    pub async fn kill_created_session(
        &self,
        receipt: &libtmux_core::CreatedSession,
    ) -> Result<(), Error> {
        self.core
            .require_same_server(receipt.pane().server_identity(), "kill-session")
            .map_err(Error::with_mutation_effect)?;
        let server = self
            .bound_to(receipt.generation())
            .map_err(Error::with_mutation_effect)?;
        let result = server
            .core
            .execute_guarded(
                Command::new("kill-session")
                    .arg("-t")
                    .arg(receipt.session().as_ref()),
            )
            .await
            .map_err(Error::with_mutation_effect)?;
        if result.success() {
            return Ok(());
        }

        let session = receipt.session();
        let error =
            Error::from_refused_result("kill-session", &result, Some(OsStr::new(session.as_ref())));
        if matches!(
            &error,
            Error::ObjectGone { kind: crate::tokio::ObjectKind::Session, id, .. }
                if id == session.as_ref()
        ) || matches!(error, Error::ServerGone { .. })
        {
            return Err(error.with_mutation_effect());
        }
        Err(libtmux_core::Error::Command {
            operation: libtmux_core::CommandKind::KillSession,
            status: result.exit_code(),
            diagnostic_len: result.stderr().len(),
            late: false,
        }
        .into())
    }

    /// Lock every client on the server.
    ///
    /// Runs each client's `lock-command`, which is `lock -np` unless the
    /// server was told otherwise. Succeeds when nobody is attached, having
    /// locked nobody. [`crate::tokio::Session::lock`] narrows this to one session and
    /// [`crate::tokio::Client::lock`] to one client.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    pub async fn lock_all(&self) -> Result<(), Error> {
        listing::mutate(&self.core, "lock-server", Command::new("lock-server")).await
    }

    /// Stop the tmux daemon at this endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error if tmux cannot be run or refuses the command. A
    /// daemon already absent at the initial endpoint check counts as stopped.
    pub async fn kill(&self) -> Result<(), Error> {
        let result = self.core.kill_server().await?;
        if result.success() {
            Ok(())
        } else {
            Err(Error::from_refused_result("kill-server", &result, None))
        }
    }

    /// Store data in a tmux paste buffer.
    ///
    /// Pass `Some(b"notes")` for a named buffer or `None` to let tmux choose
    /// a name. The data is marked sensitive.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux rejects the buffer name or data.
    pub async fn set_buffer(
        &self,
        name: Option<&[u8]>,
        data: impl Into<OsString>,
    ) -> Result<(), Error> {
        let command = Command::buffer("set-buffer", name).arg("--");

        listing::mutate(&self.core, "set-buffer", command.sensitive_arg(data.into())).await
    }

    /// Fill a paste buffer from a file, letting tmux read it.
    ///
    /// Pass `Some(name.as_bytes())` for a name from [`Self::buffer_names`]
    /// or `None` to let tmux choose a name.
    ///
    /// Use this when the data is too large to pass to [`Self::set_buffer`] as
    /// a command argument. tmux reads the file at the literal `path`, even
    /// when its name contains `#` characters.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot read the path.
    pub async fn load_buffer(
        &self,
        name: Option<&[u8]>,
        path: impl AsRef<Path>,
    ) -> Result<(), Error> {
        let command = Command::buffer("load-buffer", name);

        listing::mutate(
            &self.core,
            "load-buffer",
            command.arg("--").arg(escape_format(path.as_ref())),
        )
        .await
    }

    /// Write a paste buffer to a file, letting tmux do the writing.
    ///
    /// Pass `Some(name.as_bytes())` for a name from [`Self::buffer_names`]
    /// or `None` for the most recent buffer.
    ///
    /// Like [`Self::load_buffer`], this takes a literal path and can transfer
    /// more bytes than a command argument can hold.
    ///
    /// A buffer can hold a pane's text, a command line or a secret, and tmux
    /// creates a missing file with the mode its own umask leaves, `0644` under
    /// the usual `022`. So a missing file is created first, by this process,
    /// with mode `0600`, and tmux then writes into a file only this user can
    /// read. A file that already exists keeps its mode, and tmux truncates it
    /// as before. When tmux refuses the write, a file this call created is
    /// removed. After a timeout or a lost connection it is left, because tmux
    /// may still write it.
    ///
    /// This process makes the file, so a path it cannot create, such as one in
    /// a directory only the server's user can write, is left for tmux to
    /// create with tmux's mode, or to refuse. The same holds for a server on
    /// another host. `-` is tmux's name for standard output, and makes no
    /// file.
    ///
    /// # Errors
    ///
    /// Returns an error when the buffer is missing or tmux cannot write the
    /// path.
    pub async fn save_buffer(
        &self,
        name: Option<&[u8]>,
        path: impl AsRef<Path>,
    ) -> Result<(), Error> {
        let path = path.as_ref();
        let created = create_private_file(path);
        let command = Command::buffer("save-buffer", name);

        let outcome = listing::mutate(
            &self.core,
            "save-buffer",
            command.arg("--").arg(escape_format(path)),
        )
        .await;
        if created {
            if let Err(error) = &outcome {
                if tmux_refused_before_writing(error) {
                    // Best effort: the file is empty and ours, and the error
                    // that matters is tmux's.
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        outcome
    }

    /// Read a paste buffer's exact bytes.
    ///
    /// Returns `None` when tmux reports that the named buffer is absent.
    /// Pass a name from [`Self::buffer_names`] directly. Neither the name
    /// nor the returned bytes need to be valid UTF-8.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached or the read fails.
    pub async fn buffer(&self, name: impl AsRef<[u8]>) -> Result<Option<Vec<u8>>, Error> {
        let name = name.as_ref();
        self.cmd(Command::buffer("show-buffer", Some(name)))
            .await?
            .into_named_buffer(name)
    }

    /// List the paste buffer names.
    ///
    /// Each [`TmuxText`] preserves one name, including any `=` or newline.
    /// tmux before 3.7 can also store names outside UTF-8. Pass `&name` to
    /// [`Self::buffer`] or [`Self::delete_buffer`] and `Some(name.as_bytes())`
    /// to methods that take an optional name.
    /// A configured `after-list-buffers` hook shares the listing's stdout.
    /// Its output can be decoded as an additional name if it has the same row format.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the listing, and
    /// [`Error::DecodeListing`] when its output does not decode.
    pub async fn buffer_names(&self) -> Result<Vec<TmuxText>, Error> {
        let dialect = TransportDialect::for_version(&self.core.format_version().await?);
        let result = self
            .cmd(
                Command::new("list-buffers")
                    .arg("-F")
                    .arg("#{q:buffer_name}="),
            )
            .await?;
        if !result.success() {
            return Err(Error::from_command_failed(
                "list-buffers",
                result.exit_code(),
                result.stderr_lossy().into_owned(),
            ));
        }

        let rows =
            split_quoted_rows(result.stdout(), ["buffer_name"], dialect).map_err(|detail| {
                Error::from_decode_listing("list-buffers", ListingDecodeError::new(detail))
            })?;
        Ok(rows
            .into_iter()
            .map(|[name]| TmuxText::from(name))
            .collect())
    }

    /// Delete one paste buffer.
    ///
    /// The name is bytes, as [`Self::buffer_names`] lists it.
    ///
    /// # Errors
    ///
    /// Returns an error when no buffer has that name.
    pub async fn delete_buffer(&self, name: impl AsRef<[u8]>) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "delete-buffer",
            Command::buffer("delete-buffer", Some(name.as_ref())),
        )
        .await
    }

    /// Bind a key in one key table.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux rejects the key or the command.
    pub async fn bind_key(
        &self,
        table: &str,
        key: &str,
        command: impl Into<OsString>,
    ) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "bind-key",
            Command::new("bind-key")
                .arg("-T")
                .arg(OsString::from(table))
                .arg("--")
                .arg(OsString::from(key))
                .arg(command.into()),
        )
        .await
    }

    /// Remove a key binding from one key table.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux rejects the key.
    pub async fn unbind_key(&self, table: &str, key: &str) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "unbind-key",
            Command::new("unbind-key")
                .arg("-T")
                .arg(OsString::from(table))
                .arg("--")
                .arg(OsString::from(key)),
        )
        .await
    }

    /// List key bindings as tmux prints them.
    ///
    /// Each line is a complete `bind-key` command in tmux's own quoting, which
    /// this crate deliberately does not re-parse: the same value is rendered
    /// bare, double quoted, or single quoted depending on content, and a table
    /// name is printed bare, spaces and all. [`Self::typed_key_bindings`]
    /// reads the same bindings as fields on tmux 3.7 and later.
    ///
    /// On tmux 3.7 through 3.7c, a `table` holding exactly one binding lists
    /// empty: those releases send a one-line listing to the message log.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the listing.
    pub async fn key_bindings(&self, table: Option<&str>) -> Result<Vec<String>, Error> {
        let mut command = Command::new("list-keys");
        if let Some(table) = table {
            command = command.arg("-T").arg(OsString::from(table));
        }

        let result = self.cmd(command).await?;
        if !result.success() {
            return Err(Error::from_command_failed(
                "list-keys",
                result.exit_code(),
                result.stderr_lossy().into_owned(),
            ));
        }

        Ok(result
            .stdout_lossy()
            .lines()
            .map(ToOwned::to_owned)
            .collect())
    }

    /// Expand a tmux format string and return the result.
    ///
    /// This is `display-message -p`, whose target is a pane: the format is
    /// evaluated against it, so `#{pane_current_command}` and the session and
    /// window fields around it all resolve from there.
    ///
    /// The result is [`TmuxText`] because a format can interpolate names that
    /// are not valid UTF-8.
    ///
    /// A literal `#(command)` starts `command` in a shell. Recursive expansion,
    /// such as `#{E:status-left}`, can also expose a command stored in the
    /// expanded value. The job is asynchronous, so this call may return before
    /// it produces output. Escaping the outer template with `##` does not
    /// escape text introduced by a recursive expansion. Use only validated,
    /// simple `#{field}` lookups with untrusted input.
    ///
    /// A `%` in the template is a time conversion, not literal text. tmux
    /// expands this command through `strftime` before it expands `#{}` -- it
    /// calls `format_expand_time` here and plain `format_expand` for every
    /// listing -- so `%Y` becomes the year. Write `%%` for a literal `%`.
    ///
    /// A `%` followed by something `strftime` does not define is worse than
    /// surprising: it is not portable. glibc keeps both characters, so the
    /// template survives; Apple's libc emits the conversion character alone
    /// and deletes the `%`. So a template separating fields with `%` reads
    /// back correctly on Linux and comes back unframed on macOS. Separate
    /// fields with a byte that is not `%`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ServerMismatch`] when the pane belongs to another
    /// server, or an error when tmux rejects the format or the pane is gone.
    pub async fn format(&self, pane: Option<&Pane>, format: &str) -> Result<TmuxText, Error> {
        let server = self.for_peer(pane.map(|pane| pane.core.as_ref()), "display-message")?;
        let mut command = Command::new("display-message").arg("-p");
        if let Some(pane) = pane {
            command = command.arg("-t").arg(pane.id().to_string());
        }

        let result = server
            .cmd(command.arg("--").arg(OsString::from(format)))
            .await?;
        if !result.success() {
            return Err(Error::from_refused_result("display-message", &result, None));
        }

        // `-p` terminates its output with a newline that is framing rather
        // than part of the expansion.
        let stdout = result.stdout();
        let value = stdout.strip_suffix(b"\n").unwrap_or(stdout);

        Ok(TmuxText::from(value.to_vec()))
    }

    /// Read this server's release and refuse a capability it is too old for.
    pub(in crate::tokio) async fn require(
        &self,
        capability: &'static str,
        needs: ReleaseVersion,
    ) -> Result<(), Error> {
        self.core
            .format_version()
            .await?
            .require(capability, needs)
            .map_err(Into::into)
    }

    /// The entries tmux remembers for one kind of prompt.
    ///
    /// tmux keeps a separate history per prompt kind, so the kind is required
    /// rather than defaulted: asking without one returns every kind at once,
    /// which is a different question.
    ///
    /// # Errors
    ///
    /// Returns an error when the daemon is unsupported, cannot be reached, or
    /// refuses the listing.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::PromptKind;
    ///
    /// # let server = &libtmux::tokio::Server::builder()
    /// #     .socket_name(format!("libtmux-doc-prompt-history-{}", std::process::id()))
    /// #     .config_file("/dev/null")
    /// #     .build()?;
    /// # let name = format!("libtmux-prompt-history-{}", std::process::id());
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |_session| {
    ///
    /// // A fresh server has answered no prompts.
    /// assert!(server.prompt_history(PromptKind::Command).await?.is_empty());
    ///
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn prompt_history(&self, kind: PromptKind) -> Result<Vec<TmuxText>, Error> {
        let result = self
            .cmd(
                Command::new("show-prompt-history")
                    .arg("-T")
                    .arg(kind.name()),
            )
            .await?;
        if !result.success() {
            return Err(Error::from_refused_result(
                "show-prompt-history",
                &result,
                None,
            ));
        }

        // tmux heads each kind with `History for <kind>:` and lists the
        // entries under it, so the header is framing rather than an entry.
        Ok(result
            .stdout_lossy()
            .lines()
            .skip_while(|line| line.starts_with("History for "))
            .filter(|line| !line.is_empty())
            .map(|line| TmuxText::from(line.as_bytes().to_vec()))
            .collect())
    }

    /// Forget the entries tmux remembers for prompts.
    ///
    /// Clears every kind, which is what tmux's own command does.
    ///
    /// # Errors
    ///
    /// Returns an error when the daemon is unsupported, cannot be reached, or
    /// refuses the command.
    pub async fn clear_prompt_history(&self) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "clear-prompt-history",
            Command::new("clear-prompt-history"),
        )
        .await
    }

    /// The users and groups that tmux lists for this server.
    ///
    /// The owner always has write access. tmux omits the root user (UID 0)
    /// from the listing and refuses to change access for root or the owner.
    ///
    /// # Errors
    ///
    /// Returns an error when the daemon is unsupported, cannot be reached, or
    /// refuses the listing.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let server = &libtmux::tokio::Server::builder()
    /// #     .socket_name(format!("libtmux-doc-access-rules-{}", std::process::id()))
    /// #     .config_file("/dev/null")
    /// #     .build()?;
    /// # let name = format!("libtmux-access-rules-{}", std::process::id());
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |_session| {
    ///
    /// // A new daemon grants write access to its owner. When root owns it,
    /// // tmux returns an empty list.
    /// let rules = server.access_rules().await?;
    /// for entry in rules {
    ///     assert_eq!(entry.mode(), libtmux::tokio::AccessMode::Write);
    ///     println!("{} may write", entry.name());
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
    pub async fn access_rules(&self) -> Result<Vec<AccessRule>, Error> {
        let result = self.cmd(Command::new("server-access").arg("-l")).await?;
        if !result.success() {
            return Err(Error::from_refused_result("server-access", &result, None));
        }

        result
            .stdout_lossy()
            .lines()
            .map(parse_access_rule)
            .collect()
    }

    /// Let a user attach to this server.
    ///
    /// # Errors
    ///
    /// Returns an error when the daemon is unsupported or refuses the change,
    /// which it does for the user who owns the server.
    pub async fn grant_access(&self, user: &str, mode: AccessMode) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "server-access",
            Command::new("server-access")
                .arg("-a")
                .arg(match mode {
                    AccessMode::ReadOnly => "-r",
                    AccessMode::Write => "-w",
                })
                .arg("--")
                .arg(OsString::from(user)),
        )
        .await
    }

    /// Stop a user attaching to this server.
    ///
    /// # Errors
    ///
    /// Returns an error when the daemon is unsupported or refuses the change,
    /// which it does for the user who owns the server.
    pub async fn revoke_access(&self, user: &str) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "server-access",
            Command::new("server-access")
                .arg("-d")
                .arg("--")
                .arg(OsString::from(user)),
        )
        .await
    }

    /// Load a tmux configuration file into this server.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot read the file or a command in it
    /// fails.
    pub async fn source_file(&self, path: impl Into<PathBuf>) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "source-file",
            Command::new("source-file")
                .arg("--")
                .arg(path.into().into_os_string()),
        )
        .await
    }

    /// Run an operation with this server handle, then shut it down.
    ///
    /// Consumes `self` so the variable cannot be used after shutdown starts.
    /// Clones of the handle share the same executor, so shutting down also
    /// closes any clone that escaped the callback. Shutting down drains active
    /// clients and never stops the tmux daemon.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::Server;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let names = Server::from_env()?.scoped(async |server| {
    ///     let sessions = server.sessions().await?;
    ///     Ok(sessions
    ///         .into_iter()
    ///         .map(|session| session.name().to_string_lossy().into_owned())
    ///         .collect::<Vec<_>>())
    /// }).await?;
    /// println!("{names:?}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`Error`] when the operation or shutdown fails. When both fail,
    /// [`Error::OperationAndCleanup`] preserves both causes. Use
    /// [`Self::try_scoped`] for a custom error type `E` or to retain `T` when
    /// shutdown fails after a successful operation.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future stops waiting for `operation` and skips calling
    /// [`Self::shutdown`]. Dropping a handle directly is nonblocking and never
    /// stops the tmux daemon.
    pub async fn scoped<T>(
        self,
        operation: impl AsyncFnOnce(&Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.try_scoped(operation)
            .await
            .map_err(crate::tokio::ScopeError::into_error)
    }

    /// Run a custom-error operation with this server handle, then shut it down.
    ///
    /// Consumes `self` so the variable cannot be used after shutdown starts.
    /// Clones of the handle share the same executor, so shutting down also
    /// closes any clone that escaped the callback.
    /// [`crate::tokio::ScopeError`] preserves operation and shutdown failures
    /// separately and retains `T` when shutdown fails after success.
    ///
    /// # Errors
    ///
    /// Returns [`crate::tokio::ScopeError`] when the operation or shutdown
    /// fails. The operation's error needs no conversion into [`Error`].
    ///
    /// # Cancel safety
    ///
    /// Dropping the future stops waiting for `operation` and skips calling
    /// [`Self::shutdown`]. Dropping a handle directly is nonblocking and never
    /// stops the tmux daemon.
    pub async fn try_scoped<T, E>(
        self,
        operation: impl AsyncFnOnce(&Self) -> Result<T, E>,
    ) -> Result<T, crate::tokio::ScopeError<T, E>> {
        let outcome = operation(&self).await;
        crate::tokio::ScopeError::after_cleanup(outcome, self.shutdown().await)
    }

    /// Connect to the server named by `TMUX`, run an operation, then shut down
    /// the client handle.
    ///
    /// Never stops the tmux daemon or its sessions.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::Server;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let sessions = Server::with_env(async |server| server.sessions().await).await?;
    /// for session in sessions {
    ///     println!("{}", session.name().display_lossy());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`Error`] when `TMUX` cannot be resolved, the operation fails,
    /// or shutdown fails. When operation and shutdown both fail,
    /// [`Error::OperationAndCleanup`] preserves both causes.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future stops waiting for `operation` and skips calling
    /// [`Self::shutdown`]. Dropping a handle directly is nonblocking and never
    /// stops the tmux daemon.
    pub async fn with_env<T>(
        operation: impl AsyncFnOnce(&Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        Self::try_with_env(operation)
            .await
            .map_err(crate::tokio::ScopeError::into_error)
    }

    /// Connect to the server named by `TMUX`, run a custom-error operation,
    /// then shut down the client handle.
    ///
    /// Never stops the tmux daemon or its sessions.
    ///
    /// # Errors
    ///
    /// Returns [`crate::tokio::ScopeError`] when `TMUX` cannot be resolved, the
    /// operation fails, or shutdown fails.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future stops waiting for `operation` and skips calling
    /// [`Self::shutdown`]. Dropping a handle directly is nonblocking and never
    /// stops the tmux daemon.
    pub async fn try_with_env<T, E>(
        operation: impl AsyncFnOnce(&Self) -> Result<T, E>,
    ) -> Result<T, crate::tokio::ScopeError<T, E>> {
        let server = Self::from_env().map_err(crate::tokio::ScopeError::Creation)?;
        server.try_scoped(operation).await
    }

    /// Create a session, run an operation with it, then kill it.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] when creation, the operation, or cleanup fails.
    /// When operation and cleanup both fail, [`Error::OperationAndCleanup`]
    /// retains both errors. Cleanup errors carry [`Error::AfterEffect`]
    /// because creation succeeded. Use [`Self::try_with_session`] when
    /// returning a custom error type `E` or recovering `T` after a cleanup
    /// failure.
    ///
    /// # Cancel safety
    ///
    /// While the runtime is alive, a supervisor attempts cleanup for an
    /// acknowledged session even when the caller drops the future or panics.
    /// An interrupted creation without a receipt may leave an unidentified
    /// session. [`Self::shutdown`] waits for this scope's cleanup and reports
    /// an unobserved failure. The `tracing` feature also records such failures.
    pub async fn with_session<T>(
        &self,
        options: impl Into<NewSession>,
        operation: impl AsyncFnOnce(&Session) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.try_with_session(options, operation)
            .await
            .map_err(crate::tokio::ScopeError::into_error)
    }

    /// Create a session, run a custom-error operation with it, then kill it.
    ///
    /// [`crate::tokio::ScopeError`] retains creation, operation and cleanup failures
    /// separately. If operation and cleanup both fail, both original errors
    /// are returned. Cleanup errors carry [`Error::AfterEffect`] because
    /// creation succeeded.
    ///
    /// # Errors
    ///
    /// Returns [`crate::tokio::ScopeError`] when creation, the operation, or cleanup
    /// fails. The operation's error needs no conversion into [`Error`].
    ///
    /// # Cancel safety
    ///
    /// While the runtime is alive, a supervisor attempts cleanup for an
    /// acknowledged session even when the caller drops the future or panics.
    /// An interrupted creation without a receipt may leave an unidentified
    /// session. [`Self::shutdown`] waits for this scope's cleanup and reports
    /// an unobserved failure. The `tracing` feature also records such failures.
    pub async fn try_with_session<T, E>(
        &self,
        options: impl Into<NewSession>,
        operation: impl AsyncFnOnce(&Session) -> Result<T, E>,
    ) -> Result<T, crate::tokio::ScopeError<T, E>> {
        self.run_scoped_session(options.into(), operation).await
    }

    /// Create a detached session and return its live handle.
    ///
    /// The caller owns the session and must kill it when done. For scoped
    /// cleanup, use [`Self::with_session`]. To keep the receipt before
    /// inspecting, call [`Self::new_session`] and then [`Self::inspect_session`].
    ///
    /// # Errors
    ///
    /// Returns the creation error if creation fails. If tmux created the
    /// session but inspection failed, [`Error::creation_receipt`] identifies
    /// the session. Use the receipt to inspect or kill it before retrying.
    ///
    /// # Cancel safety
    ///
    /// Dropping this future during inspection can leave the session running
    /// without returning its receipt. To save the receipt before the next
    /// await, call [`Self::new_session`] and [`Self::inspect_session`] separately.
    pub async fn new_session_handle(
        &self,
        request: impl Into<NewSession>,
    ) -> Result<Session, Error> {
        let receipt = self.new_session(request).await?;
        self.inspect_session(&receipt)
            .await
            .map_err(|source| source.after_creation(receipt))
    }

    pub(in crate::tokio) async fn create_scoped_session(
        &self,
        options: NewSession,
        rollback: impl AsyncFnOnce(&crate::tokio::CreatedSession) -> Result<(), Error>,
    ) -> Result<Session, Error> {
        let inspected = self.new_session_handle(options).await;
        let Err(primary) = inspected else {
            return inspected;
        };
        let Some(receipt) = primary.creation_receipt() else {
            return Err(primary);
        };
        match rollback(receipt).await {
            Ok(()) => Err(primary),
            Err(cleanup) => Err(Error::OperationAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            }),
        }
    }

    /// Run commands over a control connection attached to the given session.
    ///
    /// Use a session's key or the key returned by session creation. The callback
    /// borrows a routed server. Commands that require a separate tmux client
    /// keep their usual route. Leaving the scope closes the attached connection
    /// even if a clone of the routed server escaped the callback. Such a clone
    /// can still run ordinary commands while the original executor is open.
    ///
    /// # Errors
    ///
    /// Refuses a different endpoint, a replacement daemon, or a release that
    /// cannot attach in control mode. Scope cleanup detaches only this
    /// connection. Calling `shutdown` on the routed server also closes the
    /// shared executor. Use [`Self::try_with_routed_control`] to keep a custom
    /// callback error type `E`.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future schedules shutdown on the running Tokio runtime. Keep
    /// that runtime alive for cleanup. A command tmux accepted may still take effect.
    #[cfg(feature = "control-mode")]
    pub async fn with_routed_control<T>(
        &self,
        anchor: &crate::tokio::SessionKey,
        operation: impl AsyncFnOnce(&Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.try_with_routed_control(anchor, operation)
            .await
            .map_err(crate::tokio::ScopeError::into_error)
    }

    /// Run commands with a custom error type over an attached control connection.
    ///
    /// Use a session's key or the key returned by session creation. The callback
    /// borrows a routed server. Commands that require a separate tmux client
    /// keep their usual route. Leaving the scope closes the attached connection
    /// even if a clone of the routed server escaped the callback. Such a clone
    /// can still run ordinary commands while the original executor is open.
    ///
    /// # Errors
    ///
    /// Refuses a different endpoint, a replacement daemon, or a release that
    /// cannot attach in control mode. [`crate::tokio::ScopeError`] preserves callback
    /// and shutdown failures. Scope cleanup detaches only this connection.
    /// Calling `shutdown` on the routed server also closes the shared executor.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future schedules shutdown on the running Tokio runtime. Keep
    /// that runtime alive for cleanup. A command tmux accepted may still take effect.
    #[cfg(feature = "control-mode")]
    pub async fn try_with_routed_control<T, E>(
        &self,
        anchor: &crate::tokio::SessionKey,
        operation: impl AsyncFnOnce(&Self) -> Result<T, E>,
    ) -> Result<T, crate::tokio::ScopeError<T, E>> {
        use crate::tokio::control::{ControlEvents, ControlMode};

        self.core
            .require_same_server(anchor.server_identity(), "with-routed-control")
            .map_err(crate::tokio::ScopeError::Creation)?;
        let server = self
            .bound_to(anchor.generation())
            .map_err(crate::tokio::ScopeError::Creation)?;
        let session = anchor.id();
        scoped::run_owned(
            "with-routed-control",
            async move {
                let (sender, events) = ControlMode::attach(&server, &session).await?.split();
                match server.over_control_mode(&sender).await {
                    Ok(routed) => Ok((routed, events)),
                    Err(error) => Err(events.shutdown_after_error(error).await),
                }
            },
            ControlEvents::shutdown,
            operation,
        )
        .await
    }

    /// Run a shell command through tmux and collect its output.
    ///
    /// The command runs in tmux's own environment, not the caller's. Output
    /// lines are [`TmuxText`] because a shell can emit any bytes.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the command.
    ///
    /// Also refuses outright on tmux 3.3, 3.3a, and 3.4, with
    /// [`Error::CapabilityDefective`]. Those releases send `run-shell` output
    /// into a pane's copy-mode buffer instead of to the client, and still exit
    /// zero, so the command appears to have produced nothing. Reporting an
    /// empty listing there would be a wrong answer the caller could not
    /// detect. 3.2a and 3.5 onwards are unaffected.
    ///
    /// # Losing the server
    ///
    /// tmux 3.5 to 3.7c exit, with every session, when the command prints or
    /// fails after this call has ended. The call ends early when it runs past
    /// [`Server::default_timeout`]. Run a command that can take that long with
    /// [`Server::spawn_shell`] there.
    ///
    /// # Cancel safety
    ///
    /// The effect may have happened, and may still be happening. The shell
    /// command runs under the tmux server, not this dispatch, so a dropped
    /// call stops waiting for it without stopping it, and its output is lost.
    /// On tmux 3.5 to 3.7c the server can be lost too, as said above.
    pub async fn run_shell(&self, command: impl Into<OsString>) -> Result<Vec<TmuxText>, Error> {
        let result = self
            .cmd(
                Command::new("run-shell")
                    .refusing_interval(
                        "run-shell output",
                        RUN_SHELL_OUTPUT_IN_COPY_MODE.broken_in(),
                        RUN_SHELL_OUTPUT_IN_COPY_MODE.fixed_in(),
                    )
                    .arg("--")
                    .sensitive_arg(command.into()),
            )
            .await?;
        if !result.success() {
            return Err(Error::from_refused_result("run-shell", &result, None));
        }

        let stdout = result.stdout();
        let stdout = stdout.strip_suffix(b"\n").unwrap_or(stdout);
        if stdout.is_empty() {
            return Ok(Vec::new());
        }

        Ok(stdout
            .split(|byte| *byte == b'\n')
            .map(|line| TmuxText::from(line.to_vec()))
            .collect())
    }

    /// Run a shell command in the background and return immediately.
    ///
    /// Success means tmux accepted the command, not that it finished or
    /// succeeded. Nothing is captured.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses to enqueue the command.
    pub async fn spawn_shell(&self, command: impl Into<OsString>) -> Result<(), Error> {
        listing::mutate(
            &self.core,
            "run-shell",
            Command::new("run-shell")
                .arg("-b")
                .arg("--")
                .sensitive_arg(command.into()),
        )
        .await
    }

    /// Start a tmux server without creating a session.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be run.
    pub async fn start(&self) -> Result<(), Error> {
        listing::mutate(&self.core, "start-server", Command::new("start-server")).await
    }
}

/// Create `path` with mode `0600` unless something is already there, and say
/// whether this call made it.
///
/// `O_EXCL` means a file, link or directory that exists is never followed or
/// opened, so a path an attacker prepared is left to tmux as before. Any other
/// failure, such as a missing directory, is tmux's to report.
fn create_private_file(path: &Path) -> bool {
    use std::os::unix::fs::OpenOptionsExt as _;

    // tmux's name for standard output, not a file.
    if path.as_os_str() == "-" {
        return false;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .is_ok()
}

/// Whether an error says tmux did not write, so a file made for it is safe to
/// remove. A timeout or a lost connection says nothing about what tmux did.
fn tmux_refused_before_writing(error: &Error) -> bool {
    use crate::tokio::ErrorKind;

    matches!(
        error.kind(),
        ErrorKind::Refused
            | ErrorKind::ObjectGone
            | ErrorKind::ServerGone
            | ErrorKind::Unreachable
            | ErrorKind::UnsupportedVersion
            | ErrorKind::InvalidInput
    )
}
