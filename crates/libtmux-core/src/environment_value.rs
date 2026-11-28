use crate::TmuxText;

/// What a session's environment holds for one name.
///
/// tmux keeps two different things under a name: a value, and a mark saying a
/// process started here must *not* inherit the name at all. They are not the
/// same as absence, and they are not the same as each other.
///
/// # Examples
///
/// ```
/// use libtmux_core::{EnvironmentEntry, TmuxText};
///
/// let value = EnvironmentEntry::Set(TmuxText::from("hx"));
/// assert_ne!(value, EnvironmentEntry::Removed);
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EnvironmentEntry {
    /// tmux holds this value, exactly as stored.
    Set(
        /// The stored environment value, preserving its original bytes.
        TmuxText,
    ),
    /// tmux will remove this name from the environment it hands out.
    Removed,
}
