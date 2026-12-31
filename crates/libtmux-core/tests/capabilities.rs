//! Public capability decisions from a recorded tmux version.
#![expect(
    clippy::unwrap_used,
    reason = "test helper parses fixed version fixtures"
)]

use libtmux_core::{
    CapabilityDefinition, CapabilitySupport, DaemonCapabilities, TmuxVersion, WorkaroundDefinition,
};

fn version(raw: &str) -> TmuxVersion {
    TmuxVersion::parse_output(format!("tmux {raw}\n").as_bytes()).unwrap()
}

#[test]
fn feature_decisions_follow_patch_and_prerelease_boundaries() {
    for (id, raw, expected) in [
        (
            "buffer-delete-named",
            "3.3a",
            CapabilitySupport::Unavailable,
        ),
        ("buffer-delete-named", "3.4", CapabilitySupport::Available),
        ("control-pane-off", "3.6b", CapabilitySupport::Fallback),
        ("control-pane-off", "3.7", CapabilitySupport::Available),
        ("layout-json", "3.8-rc", CapabilitySupport::Unavailable),
        ("layout-json", "3.8", CapabilitySupport::Available),
        ("layout-json", "next-3.9", CapabilitySupport::Available),
        ("layout-json", "master", CapabilitySupport::Available),
        ("program-argv", "3.3a", CapabilitySupport::Available),
        ("program-owned", "3.5a", CapabilitySupport::Unavailable),
        ("program-owned", "3.6", CapabilitySupport::Available),
    ] {
        let definition = CapabilityDefinition::find(id).unwrap();
        assert_eq!(definition.support(&version(raw)), expected, "{id} on {raw}");
    }
    assert!(CapabilityDefinition::find("unknown-program-owner").is_none());
    assert!(TmuxVersion::parse_output(b"tmux unknown\n").is_err());
}

#[test]
fn workaround_intervals_distinguish_exact_broken_releases() {
    for (id, raw, expected) in [
        ("break-pane-misnames-windows", "3.6b", false),
        ("break-pane-misnames-windows", "3.7", true),
        ("break-pane-misnames-windows", "3.7a", false),
        ("name-separators-rejected", "3.7", true),
        ("name-separators-rejected", "3.7a", false),
        ("split-window-percent-size", "3.4", true),
        ("split-window-percent-size", "3.5", false),
    ] {
        let definition = WorkaroundDefinition::find(id).unwrap();
        assert_eq!(
            definition.is_active(&version(raw)),
            expected,
            "{id} on {raw}"
        );
    }
    assert!(WorkaroundDefinition::find("unknown-workaround").is_none());
}

#[test]
fn recorded_reports_share_the_registry_and_preserve_the_reported_version() {
    let version = version("3.4");
    let report = DaemonCapabilities::from_tmux_version(version.clone());
    assert_eq!(report.tmux_version(), &version);
    assert_eq!(report.features().len(), CapabilityDefinition::all().len());
    assert_eq!(
        report.workarounds().len(),
        WorkaroundDefinition::all().len()
    );
    assert_eq!(
        report.feature("buffer-delete-named").unwrap().support(),
        CapabilitySupport::Available
    );
    assert!(
        report
            .workaround("split-window-percent-size")
            .unwrap()
            .active()
    );
    assert!(report.feature("unknown").is_none());
}
