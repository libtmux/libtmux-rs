use crate::{Command, Layout, PaneSize, SplitDirection, TmuxText};
use std::ffi::{OsStr, OsString};

/// Which way to move focus among a window's panes.
///
/// tmux decides what is "up" from a pane's position on screen rather than
/// from its index, so these follow the layout rather than the pane order.
///
/// # Examples
///
/// ```
/// use libtmux_core::PaneDirection;
///
/// assert_ne!(PaneDirection::Above, PaneDirection::Below);
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum PaneDirection {
    /// The pane above.
    Above,
    /// The pane below.
    Below,
    /// The pane to the left.
    Left,
    /// The pane to the right.
    Right,
}

impl PaneDirection {
    /// The tmux flag that selects this direction.
    #[doc(hidden)]
    #[must_use]
    pub const fn flag(self) -> &'static str {
        match self {
            Self::Above => "-U",
            Self::Below => "-D",
            Self::Left => "-L",
            Self::Right => "-R",
        }
    }
}

/// The direction to rotate panes within a window.
///
/// # Examples
///
/// ```
/// use libtmux_core::Rotation;
///
/// assert_ne!(Rotation::Up, Rotation::Down);
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Rotation {
    /// Move each pane to the position before it, so the first becomes last.
    Up,
    /// Move each pane to the position after it, which is tmux's default.
    Down,
}

impl Rotation {
    /// The tmux flag that asks for this direction.
    #[doc(hidden)]
    #[must_use]
    pub const fn flag(self) -> &'static str {
        match self {
            Self::Up => "-U",
            Self::Down => "-D",
        }
    }
}

/// What to arrange a window's panes as.
///
/// A [`Layout`] names an arrangement tmux computes. A saved string is one
/// tmux already computed: [`crate::WindowSnapshot::window_layout`] reports one, and handing it back
/// restores the pane sizes, which a named layout cannot express.
///
/// From [`crate::since::JSON_LAYOUTS`] (3.8) a saved string carries each
/// pane's id, so the restored arrangement is byte-exact, process for process.
/// Below that release the classic checksum-prefixed string carries only
/// sizes and positions: the shape returns, but which pane lands in which cell
/// depends on whether the live pane list happens to already be in the saved
/// cell order, which a mirrored or otherwise asymmetric layout can defeat. A
/// saved string from 3.8+ is refused below it with
/// [`crate::driver::ErrorKind::UnsupportedVersion`], and a value that is none of a
/// preset name, a classic string, or JSON with
/// [`crate::driver::ErrorKind::InvalidInput`], both before dispatch.
///
/// # Examples
///
/// ```
/// use libtmux_core::{Layout, LayoutSpec};
///
/// let layout = LayoutSpec::from(Layout::Tiled);
/// assert!(matches!(layout, LayoutSpec::Named(Layout::Tiled)));
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LayoutSpec {
    /// An arrangement tmux knows by name.
    Named(
        /// The preset used to compute a new pane arrangement.
        Layout,
    ),
    /// A layout string tmux produced, restoring pane sizes exactly.
    Saved(
        /// Layout text to restore, subject to format and tmux version checks.
        OsString,
    ),
}

impl From<Layout> for LayoutSpec {
    fn from(layout: Layout) -> Self {
        Self::Named(layout)
    }
}

impl From<OsString> for LayoutSpec {
    fn from(saved: OsString) -> Self {
        Self::Saved(saved)
    }
}

impl From<String> for LayoutSpec {
    fn from(saved: String) -> Self {
        Self::Saved(saved.into())
    }
}

impl From<&str> for LayoutSpec {
    fn from(saved: &str) -> Self {
        Self::Saved(saved.into())
    }
}

impl From<&OsStr> for LayoutSpec {
    fn from(saved: &OsStr) -> Self {
        Self::Saved(saved.to_owned())
    }
}

impl From<&TmuxText> for LayoutSpec {
    /// Take a layout straight from [`crate::WindowSnapshot::window_layout`].
    ///
    /// tmux writes a layout as printable ASCII, and this keeps the bytes
    /// rather than the lossy text either way, so a layout that round-trips
    /// through a handle is the one tmux produced.
    fn from(saved: &TmuxText) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt as _;

            Self::Saved(OsString::from_vec(saved.as_bytes().to_vec()))
        }
        #[cfg(not(unix))]
        {
            Self::Saved(OsString::from(saved.to_string_lossy().into_owned()))
        }
    }
}

/// What to do about a process still running where one is being respawned.
///
/// tmux refuses `respawn-pane` and `respawn-window` outright while the old
/// command is alive unless `-k` says otherwise, so the choice is not a detail
/// -- it decides whether a live process is killed.
///
/// # Examples
///
/// ```
/// use libtmux_core::Respawn;
///
/// assert_ne!(Respawn::Replacing, Respawn::OnlyIfDead);
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Respawn {
    /// Kill whatever is running first. tmux's `-k`.
    Replacing,
    /// Refuse unless the pane or window is already dead.
    OnlyIfDead,
}

impl Respawn {
    /// Whether respawning may kill a running process.
    #[doc(hidden)]
    #[must_use]
    pub const fn kills(self) -> bool {
        matches!(self, Self::Replacing)
    }
}

/// Which edge a resize moves.
///
/// # Examples
///
/// ```
/// use libtmux_core::ResizeDirection;
///
/// assert_ne!(ResizeDirection::Up, ResizeDirection::Down);
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ResizeDirection {
    /// Move the top edge up, making it taller.
    Up,
    /// Move the bottom edge down.
    Down,
    /// Move the left edge left.
    Left,
    /// Move the right edge right.
    Right,
}

impl ResizeDirection {
    /// Return the tmux flag for this direction.
    #[doc(hidden)]
    #[must_use]
    pub const fn flag(self) -> &'static str {
        match self {
            Self::Up => "-U",
            Self::Down => "-D",
            Self::Left => "-L",
            Self::Right => "-R",
        }
    }
}

/// Where a pane lands when it is moved into another window.
///
/// A pane break operation takes a pane out into a window of its own and this puts
/// one back, so between them a pane can be moved anywhere. tmux spawns nothing
/// here, which is why this carries none of the command, directory, or
/// environment a [`crate::SplitPane`] does: the pane already exists and keeps
/// everything running in it.
///
/// # Examples
///
/// ```
/// use libtmux_core::{JoinOptions, PaneSize, SplitDirection};
///
/// let joined =
///     JoinOptions::new(SplitDirection::Below).size(PaneSize::Cells(12));
/// assert_ne!(joined, JoinOptions::new(SplitDirection::Below));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JoinOptions {
    direction: SplitDirection,
    size: Option<PaneSize>,
    full: bool,
}

impl JoinOptions {
    /// Land the pane in one direction from the pane it joins.
    #[must_use]
    pub const fn new(direction: SplitDirection) -> Self {
        Self {
            direction,
            size: None,
            full: false,
        }
    }

    /// Ask for a size rather than letting tmux halve the space.
    #[must_use]
    pub const fn size(mut self, size: PaneSize) -> Self {
        self.size = Some(size);
        self
    }

    /// Span the window rather than only the pane being joined.
    #[must_use]
    pub const fn full(mut self) -> Self {
        self.full = true;
        self
    }

    /// Add this placement to a `join-pane` command.
    #[doc(hidden)]
    pub fn apply(self, command: Command) -> Command {
        let (axis, before) = self.direction.flags();
        let mut command = command.arg(axis);
        if before {
            command = command.arg("-b");
        }
        if self.full {
            command = command.arg("-f");
        }
        if let Some(size) = self.size {
            command = command.arg("-l").arg(size.to_string());
        }
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joining_preserves_direction_size_and_full_window() {
        let command = JoinOptions::new(SplitDirection::Left)
            .size(PaneSize::Cells(12))
            .full()
            .apply(Command::new("join-pane"));
        let mut argv = Vec::new();
        command.extend_argv(&mut argv);
        assert_eq!(argv, ["join-pane", "-h", "-b", "-f", "-l", "12"]);
    }
}
