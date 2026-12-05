//! Executable diagnostics and daemon-bound feature decisions.

use crate::{ReleaseVersion, TmuxVersion};

/// What libtmux does below a feature's required release.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CapabilityDefinition, CapabilityHandling};
/// let feature = CapabilityDefinition::find("control-pane-off")
///     .ok_or("control-pane-off is not in the registry")?;
/// assert_eq!(feature.handling(), CapabilityHandling::Fallback);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = "What libtmux does below a feature's required release.")
)]
pub enum CapabilityHandling {
    /// Refuse the operation before dispatch.
    Refuse,
    /// Use the alternative described by the feature's summary.
    Fallback,
}

impl CapabilityHandling {
    /// Return the manifest spelling of this decision.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Refuse => "refuse",
            Self::Fallback => "fallback",
        }
    }
}

/// How a daemon version can perform a named feature.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CapabilityDefinition, CapabilitySupport, TmuxVersion};
/// let version = TmuxVersion::parse_output(b"tmux 3.3a\n")?;
/// let feature = CapabilityDefinition::find("buffer-delete-named")
///     .ok_or("buffer-delete-named is not in the registry")?;
/// assert_eq!(feature.support(&version), CapabilitySupport::Unavailable);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = "How a daemon version can perform a named feature.")
)]
pub enum CapabilitySupport {
    /// The daemon carries the required behaviour.
    Available,
    /// libtmux uses the alternative described by the feature's summary.
    Fallback,
    /// libtmux refuses the feature on this version.
    Unavailable,
}

impl CapabilitySupport {
    /// Return the machine-readable spelling of this decision.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Fallback => "fallback",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Immutable metadata for one version-gated libtmux feature.
///
/// The registry also supplies native command admission and the published
/// capability manifest. It describes libtmux's behaviour, including fallbacks.
///
/// # Examples
///
/// ```
/// use libtmux_core::CapabilityDefinition;
///
/// let feature = CapabilityDefinition::find("buffer-delete-named")
///     .ok_or("buffer-delete-named is not in the registry")?;
/// assert_eq!(feature.id(), "buffer-delete-named");
/// assert_eq!(feature.since().to_string(), "3.4");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapabilityDefinition {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) summary: &'static str,
    pub(crate) since: ReleaseVersion,
    pub(crate) handling: CapabilityHandling,
    #[cfg_attr(not(test), allow(dead_code, reason = "used by the manifest emitter"))]
    pub(crate) error: &'static str,
    #[cfg_attr(not(test), allow(dead_code, reason = "used by the manifest emitter"))]
    pub(crate) apis: &'static [&'static str],
    #[cfg_attr(not(test), allow(dead_code, reason = "used by the manifest emitter"))]
    pub(crate) commands: &'static [(&'static str, &'static [&'static str])],
}

impl CapabilityDefinition {
    /// Return every definition in registry order, without contacting tmux.
    #[must_use]
    pub const fn all() -> &'static [&'static Self] {
        crate::driver::capabilities::CAPABILITIES
    }

    /// Find a feature by its registry ID.
    #[must_use]
    pub fn find(id: &str) -> Option<&'static Self> {
        Self::all().iter().copied().find(|entry| entry.id == id)
    }

    /// Return the stable kebab-case feature identity.
    #[must_use]
    pub const fn id(&self) -> &'static str {
        self.id
    }

    /// Return the human-readable feature name.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Describe the feature and any fallback or refusal limits.
    #[must_use]
    pub const fn summary(&self) -> &'static str {
        self.summary
    }

    /// Return the first release whose behavior libtmux accepts for this feature.
    #[must_use]
    pub const fn since(&self) -> ReleaseVersion {
        self.since
    }

    /// Return what libtmux does below the required release.
    #[must_use]
    pub const fn handling(&self) -> CapabilityHandling {
        self.handling
    }

    /// Apply native admission's release rule to a version.
    ///
    /// The native clients also expose this decision for a running daemon.
    #[must_use]
    pub fn support(&self, version: &TmuxVersion) -> CapabilitySupport {
        if version.has_behavior(&self.since) {
            CapabilitySupport::Available
        } else {
            match self.handling {
                CapabilityHandling::Refuse => CapabilitySupport::Unavailable,
                CapabilityHandling::Fallback => CapabilitySupport::Fallback,
            }
        }
    }
}

/// Immutable metadata for a defect in a bounded release interval.
///
/// # Examples
///
/// ```
/// use libtmux_core::{TmuxVersion, WorkaroundDefinition};
/// let workaround = WorkaroundDefinition::find("break-pane-misnames-windows")
///     .ok_or("break-pane-misnames-windows is not in the registry")?;
/// assert!(workaround.is_active(&TmuxVersion::parse_output(b"tmux 3.7\n")?));
/// assert!(!workaround.is_active(&TmuxVersion::parse_output(b"tmux 3.7a\n")?));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkaroundDefinition {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) summary: &'static str,
    pub(crate) broken_in: ReleaseVersion,
    pub(crate) fixed_in: ReleaseVersion,
    #[cfg_attr(not(test), allow(dead_code, reason = "used by the manifest emitter"))]
    pub(crate) apis: &'static [&'static str],
    #[cfg_attr(not(test), allow(dead_code, reason = "used by the manifest emitter"))]
    pub(crate) commands: &'static [(&'static str, &'static [&'static str])],
}

impl WorkaroundDefinition {
    /// Return every workaround in registry order, without contacting tmux.
    #[must_use]
    pub const fn all() -> &'static [&'static Self] {
        crate::driver::capabilities::WORKAROUNDS
    }

    /// Find a workaround by its registry ID.
    #[must_use]
    pub fn find(id: &str) -> Option<&'static Self> {
        Self::all().iter().copied().find(|entry| entry.id == id)
    }

    /// Return the stable kebab-case workaround identity.
    #[must_use]
    pub const fn id(&self) -> &'static str {
        self.id
    }

    /// Return the human-readable workaround name.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Describe the defect and how libtmux deals with it.
    #[must_use]
    pub const fn summary(&self) -> &'static str {
        self.summary
    }

    /// Return the first affected release, inclusive.
    #[must_use]
    pub const fn broken_in(&self) -> ReleaseVersion {
        self.broken_in
    }

    /// Return the first fixed release, exclusive.
    #[must_use]
    pub const fn fixed_in(&self) -> ReleaseVersion {
        self.fixed_in
    }

    /// Apply the same exact release interval as native admission.
    #[must_use]
    pub fn is_active(&self, version: &TmuxVersion) -> bool {
        crate::driver::feature_policy::in_interval(version, self.broken_in, self.fixed_in)
    }
}

/// A named feature's decision for the daemon observed by a report.
///
/// # Examples
///
/// ```
/// let version = libtmux_core::TmuxVersion::parse_output(b"tmux 3.8\n")?;
/// let report = libtmux_core::DaemonCapabilities::from_tmux_version(version);
/// let entry = report.feature("layout-json").ok_or("unknown feature")?;
/// assert_eq!(entry.support(), libtmux_core::CapabilitySupport::Available);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapabilityStatus {
    definition: &'static CapabilityDefinition,
    support: CapabilitySupport,
}

impl CapabilityStatus {
    /// Return the canonical registry definition.
    #[must_use]
    pub const fn definition(&self) -> &'static CapabilityDefinition {
        self.definition
    }

    /// Return the decision for the observed daemon version.
    #[must_use]
    pub const fn support(&self) -> CapabilitySupport {
        self.support
    }
}

/// A workaround's applicability to the daemon observed by a report.
///
/// # Examples
///
/// ```
/// let version = libtmux_core::TmuxVersion::parse_output(b"tmux 3.8\n")?;
/// let report = libtmux_core::DaemonCapabilities::from_tmux_version(version);
/// let entry = report
///     .workaround("split-window-percent-size")
///     .ok_or("unknown workaround")?;
/// assert!(!entry.active());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkaroundStatus {
    definition: &'static WorkaroundDefinition,
    active: bool,
}

impl WorkaroundStatus {
    /// Return the canonical registry definition.
    #[must_use]
    pub const fn definition(&self) -> &'static WorkaroundDefinition {
        self.definition
    }

    /// Return whether the observed daemon falls in the affected interval.
    #[must_use]
    pub const fn active(&self) -> bool {
        self.active
    }
}

/// Immutable feature decisions for an observed, supported tmux daemon.
///
/// A report is advisory: the daemon may be replaced after discovery. Later
/// operations still enforce their own admission and version fence.
/// Feature decisions concern release rules; APIs retain their connection and
/// resource preconditions.
///
/// # Examples
///
/// ```
/// let version = libtmux_core::TmuxVersion::parse_output(b"tmux 3.8\n")?;
/// let report = libtmux_core::DaemonCapabilities::from_tmux_version(version);
/// assert_eq!(report.tmux_version().raw(), "3.8");
/// assert!(report.features().len() > 0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DaemonCapabilities {
    tmux_version: TmuxVersion,
}

impl DaemonCapabilities {
    /// Evaluate the registry against a recorded daemon version.
    #[must_use]
    pub const fn from_tmux_version(tmux_version: TmuxVersion) -> Self {
        Self { tmux_version }
    }

    /// Return the observed daemon version, without an executable fallback.
    #[must_use]
    pub const fn tmux_version(&self) -> &TmuxVersion {
        &self.tmux_version
    }

    /// Return each feature decision in canonical registry order.
    pub fn features(&self) -> impl ExactSizeIterator<Item = CapabilityStatus> + '_ {
        CapabilityDefinition::all()
            .iter()
            .map(|definition| CapabilityStatus {
                definition,
                support: definition.support(&self.tmux_version),
            })
    }

    /// Find a feature decision; unknown identities return `None`.
    #[must_use]
    pub fn feature(&self, id: &str) -> Option<CapabilityStatus> {
        self.features().find(|entry| entry.definition.id == id)
    }

    /// Return each workaround's applicability in canonical registry order.
    pub fn workarounds(&self) -> impl ExactSizeIterator<Item = WorkaroundStatus> + '_ {
        WorkaroundDefinition::all()
            .iter()
            .map(|definition| WorkaroundStatus {
                definition,
                active: definition.is_active(&self.tmux_version),
            })
    }

    /// Find a workaround decision; unknown identities return `None`.
    #[must_use]
    pub fn workaround(&self, id: &str) -> Option<WorkaroundStatus> {
        self.workarounds().find(|entry| entry.definition.id == id)
    }
}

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
