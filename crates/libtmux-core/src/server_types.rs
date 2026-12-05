//! Access rules, prompt history kinds and chooser commands understood by tmux.

use crate::driver::Error;

/// How much a user on the server's access list may do.
///
/// An enum rather than two flags because tmux's `-r` and `-w` are exclusive:
/// passing both is a contradiction the type makes unrepresentable.
///
///
/// # Examples
///
/// ```
/// use libtmux_core::server_types::{AccessMode, parse_access_rule};
///
/// let observer = parse_access_rule("observer (R)")?;
/// assert_eq!(observer.mode(), AccessMode::ReadOnly);
/// # Ok::<(), libtmux_core::driver::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessMode {
    /// May attach and watch, but not act.
    ReadOnly,
    /// May attach and act.
    Write,
}

/// Whether an [`AccessRule`] names an operating-system user or group.
///
/// tmux originally listed only users. A later release let the server owner
/// add a whole group to the access list, and marks each listed entry `U` or
/// `G` so a caller can tell them apart. A release before that mark existed
/// prints a bare `name (R)`/`name (W)` line with no marker at all -- every row
/// such a release can print names a user, so decoding one reports
/// [`Principal::User`].
///
///
/// # Examples
///
/// ```
/// use libtmux_core::server_types::{Principal, parse_access_rule};
///
/// assert_eq!(
///     parse_access_rule("readers (G,R)")?.principal(),
///     Principal::Group
/// );
/// assert_eq!(
///     parse_access_rule("observer (R)")?.principal(),
///     Principal::User
/// );
/// # Ok::<(), libtmux_core::driver::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Principal {
    /// The entry names an operating-system user.
    User,
    /// The entry names an operating-system group.
    Group,
}

/// One entry of the server's access list.
///
///
/// # Examples
///
/// ```
/// use libtmux_core::server_types::{AccessMode, Principal, parse_access_rule};
///
/// let rule = parse_access_rule("readers (G,R)")?;
/// assert_eq!(rule.name(), "readers");
/// assert_eq!(rule.principal(), Principal::Group);
/// assert_eq!(rule.mode(), AccessMode::ReadOnly);
/// # Ok::<(), libtmux_core::driver::Error>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccessRule {
    name: String,
    principal: Principal,
    mode: AccessMode,
}

impl AccessRule {
    /// The user or group this entry names.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether [`Self::name`] is an operating-system user or group.
    #[must_use]
    pub const fn principal(&self) -> Principal {
        self.principal
    }

    /// What that principal may do.
    #[must_use]
    pub const fn mode(&self) -> AccessMode {
        self.mode
    }
}

/// Decode one `server-access -l` line into an [`AccessRule`].
///
/// tmux prints either the legacy `name (R)`/`name (W)` (no principal marker,
/// every row a user) or the compound `name (U,R)`/`name (G,W)` grammar a
/// release with group ACLs uses for every row, owner included. Deciding which
/// grammar applies from the line itself, rather than from the detected tmux
/// version, is what lets this read a listing from either release without a
/// version predicate.
///
/// # Errors
///
/// Returns [`Error::UnreadableAccessRule`] when the trailing marker matches
/// neither grammar, naming the marker rather than silently dropping the row.
pub fn parse_access_rule(line: &str) -> Result<AccessRule, Error> {
    let (name, marker) = line
        .rsplit_once(' ')
        .ok_or_else(|| Error::unreadable_access_rule(line))?;
    let inner = marker
        .strip_prefix('(')
        .and_then(|marker| marker.strip_suffix(')'))
        .ok_or_else(|| Error::unreadable_access_rule(marker))?;
    let (principal, mode) = match inner.split_once(',') {
        Some(("U", mode)) => (Principal::User, mode),
        Some(("G", mode)) => (Principal::Group, mode),
        Some(_) => return Err(Error::unreadable_access_rule(marker)),
        // No comma: the legacy grammar, which lists only users.
        None => (Principal::User, inner),
    };
    let mode = match mode {
        "R" => AccessMode::ReadOnly,
        "W" => AccessMode::Write,
        _ => return Err(Error::unreadable_access_rule(marker)),
    };
    Ok(AccessRule {
        name: name.to_owned(),
        principal,
        mode,
    })
}

/// Which prompt tmux is remembering answers for.
///
///
/// # Examples
///
/// ```
/// use libtmux_core::server_types::PromptKind;
///
/// assert_eq!(PromptKind::Command.name(), "command");
/// assert_eq!(PromptKind::Search.name(), "search");
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromptKind {
    /// The `:` command prompt.
    Command,
    /// The search prompt in copy mode.
    Search,
    /// A prompt asking for a target.
    Target,
    /// A prompt asking for a window target.
    WindowTarget,
}

impl PromptKind {
    /// The name tmux knows this prompt by.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Search => "search",
            Self::Target => "target",
            Self::WindowTarget => "window-target",
        }
    }
}

/// One of tmux's interactive choosers.
///
/// Each opens a mode on a client and returns as soon as tmux accepts it; the
/// user's eventual choice is not reported back here.
///
///
/// # Examples
///
/// ```
/// use libtmux_core::server_types::Chooser;
///
/// let command = Chooser::Tree.command();
/// assert_eq!(command, "choose-tree");
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Chooser {
    /// Browse sessions, windows, and panes together.
    Tree,
    /// Browse attached clients.
    Client,
    /// Browse paste buffers.
    Buffer,
    /// Customize options and key bindings.
    Customize,
}

impl Chooser {
    /// Return the tmux command that opens this chooser.
    #[must_use]
    pub const fn command(self) -> &'static str {
        match self {
            Self::Tree => "choose-tree",
            Self::Client => "choose-client",
            Self::Buffer => "choose-buffer",
            Self::Customize => "customize-mode",
        }
    }
}

/// Whether tmux signalled the requested channel within the caller’s deadline.
///
/// # Examples
///
/// ```
/// use libtmux_core::ChannelWait;
///
/// fn received(outcome: ChannelWait) -> bool {
///     matches!(outcome, ChannelWait::Signalled)
/// }
/// assert!(received(ChannelWait::Signalled));
/// assert!(!received(ChannelWait::TimedOut));
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum ChannelWait {
    /// Something signalled the channel, or a signal was already waiting.
    Signalled,
    /// The time ran out with the channel unsignalled.
    TimedOut,
}
