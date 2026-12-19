use crate::{Command, CommandChain, SessionId, WindowKey};

/// An observed placement of a window at one session index.
///
/// Several links may refer to the same window. Renumbering a session can leave
/// a different window at an index that was valid when the link was read.
///
/// # Examples
///
/// ```
/// use libtmux_core::{NewSession, WindowLinkSnapshot};
/// let created = NewSession::new("work").decode(
///     "/example/socket".as_ref(), b"123 456 %7 $8 @9\n"
/// )?;
/// let link = WindowLinkSnapshot::new(created.session(), 1, created.window_key());
/// assert_eq!(link.window().id(), created.window());
/// assert_eq!(link.index(), 1);
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct WindowLinkSnapshot {
    session: SessionId,
    index: i32,
    window: WindowKey,
}

impl WindowLinkSnapshot {
    /// Record a placement observed in a tmux listing.
    #[must_use]
    pub const fn new(session: SessionId, index: i32, window: WindowKey) -> Self {
        Self {
            session,
            index,
            window,
        }
    }

    /// The session that contained this link.
    #[must_use]
    pub const fn session(&self) -> &SessionId {
        &self.session
    }

    /// The observed index in that session.
    #[must_use]
    pub const fn index(&self) -> i32 {
        self.index
    }

    /// The underlying window, shared by every link to it.
    #[must_use]
    pub const fn window(&self) -> &WindowKey {
        &self.window
    }

    /// Address the observed session index.
    #[must_use]
    pub fn target(&self) -> String {
        format!("{}:{}", self.session, self.index)
    }

    /// Check this generation, session, index and window in the command queue.
    ///
    /// Resolve the observed index. A window can occupy two indexes in one
    /// session, and a missing target can resolve to the active window. The
    /// predicate checks the resolved placement before the next command runs.
    /// Run the chain with a non-starting client at this key's endpoint.
    pub fn guard_command(&self) -> Command {
        let generation = self.window.generation();
        Command::new("if-shell")
            .arg("-F")
            .arg("-t")
            .arg(self.target())
            .arg(format!(
                "#{{&&:#{{&&:#{{==:#{{pid}},{}}},#{{==:#{{start_time}},{}}}}},#{{&&:#{{==:#{{session_id}},{}}},#{{&&:#{{==:#{{window_index}},{}}},#{{==:#{{window_id}},{}}}}}}}}}",
                generation.pid(), generation.unix_start_time(), self.session, self.index, self.window.id()
            ))
            .arg("")
            .arg("}")
    }

    /// Remove this link if the same daemon still holds the window at this index.
    ///
    /// Run the returned chain with a non-starting client at the observed endpoint.
    pub fn unlink_command(&self) -> CommandChain {
        CommandChain::new(self.guard_command())
            .then(Command::new("unlink-window").arg("-t").arg(self.target()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewSession;

    #[test]
    fn accessors_and_target_preserve_link_and_window_identity() {
        let created = NewSession::new("work")
            .decode("/example/socket".as_ref(), b"42 1700000000 %7 $8 @9\n")
            .expect("valid receipt");
        let link = WindowLinkSnapshot::new(created.session(), 3, created.window_key());

        assert_eq!(link.session(), &created.session());
        assert_eq!(link.index(), 3);
        assert_eq!(link.window(), &created.window_key());
        assert_eq!(link.target(), "$8:3");
    }

    #[test]
    fn guard_and_unlink_commands_check_generation_session_index_and_window() {
        let created = NewSession::new("work")
            .decode("/example/socket".as_ref(), b"42 1700000000 %7 $8 @9\n")
            .expect("valid receipt");
        let link = WindowLinkSnapshot::new(created.session(), 2, created.window_key());

        let (guard_argv, _) = CommandChain::new(link.guard_command()).into_argv(&[]);
        assert_eq!(guard_argv[0], "if-shell");
        assert_eq!(guard_argv[1], "-F");
        assert_eq!(guard_argv[2], "-t");
        assert_eq!(guard_argv[3], "$8:2");
        let predicate = guard_argv[4].to_string_lossy();
        assert!(predicate.contains("#{==:#{pid},42}"));
        assert!(predicate.contains("#{==:#{start_time},1700000000}"));
        assert!(predicate.contains("#{==:#{session_id},$8}"));
        assert!(predicate.contains("#{==:#{window_index},2}"));
        assert!(predicate.contains("#{==:#{window_id},@9}"));

        let (unlink_argv, _) = link.unlink_command().into_argv(&["-N".into()]);
        assert_eq!(unlink_argv[0], "-N");
        let unlink_pos = unlink_argv
            .iter()
            .position(|arg| arg == "unlink-window")
            .expect("unlink-window command");
        assert_eq!(unlink_argv[unlink_pos + 1], "-t");
        assert_eq!(unlink_argv[unlink_pos + 2], "$8:2");
    }
}
