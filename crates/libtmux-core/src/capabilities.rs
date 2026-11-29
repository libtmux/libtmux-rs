//! Immutable capabilities shared by handles for one configured tmux executable.

use crate::TmuxVersion;

/// Capabilities of the configured tmux executable.
///
/// # Examples
///
/// ```
/// use libtmux_core::{EngineCapabilities, TmuxVersion};
///
/// let version = TmuxVersion::parse_output(b"tmux 3.8\n")?;
/// let capabilities = EngineCapabilities::from_tmux_version(version);
/// assert_eq!(capabilities.tmux_version().raw(), "3.8");
/// # Ok::<(), libtmux_core::VersionError>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EngineCapabilities {
    tmux_version: TmuxVersion,
}

impl EngineCapabilities {
    /// Record the version reported by the executable.
    #[must_use]
    pub const fn from_tmux_version(tmux_version: TmuxVersion) -> Self {
        Self { tmux_version }
    }

    /// Return the configured tmux executable's detected version.
    ///
    #[must_use]
    pub const fn tmux_version(&self) -> &TmuxVersion {
        &self.tmux_version
    }
}

#[cfg(test)]
mod tests {

    use static_assertions::assert_impl_all;

    use super::EngineCapabilities;
    use crate::TmuxVersion;

    assert_impl_all!(EngineCapabilities: Clone, std::fmt::Debug, Eq, Send, Sync);

    fn version(output: &[u8]) -> TmuxVersion {
        TmuxVersion::parse_output(output).expect("fixture is a valid tmux version output")
    }

    #[test]
    fn stores_detected_version_without_transformation() {
        let version = version(b"tmux 3.7b\n");
        let capabilities = EngineCapabilities::from_tmux_version(version.clone());

        assert_eq!(capabilities.tmux_version(), &version);
        assert_eq!(capabilities.tmux_version().raw(), "3.7b");
    }

    #[test]
    fn preserves_development_version_without_inventing_a_release() {
        let capabilities = EngineCapabilities::from_tmux_version(version(b"tmux master\n"));

        assert_eq!(capabilities.tmux_version().raw(), "master");
        assert_eq!(capabilities.tmux_version().release(), None);
        assert!(capabilities.tmux_version().is_development());
    }

    #[test]
    fn equality_tracks_current_capability_state() {
        let final_release = EngineCapabilities::from_tmux_version(version(b"tmux 3.7\n"));
        let patch_release = EngineCapabilities::from_tmux_version(version(b"tmux 3.7b\n"));

        assert_eq!(final_release, final_release.clone());
        assert_ne!(final_release, patch_release);
    }
}
