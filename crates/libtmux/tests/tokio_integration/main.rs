//! Consolidated integration test suite for `libtmux-tokio`.

#[cfg(feature = "test-support")]
#[path = "../support/fixture.rs"]
mod fixture;

#[cfg(feature = "test-support")]
#[path = "../support/versions.rs"]
mod versions;

mod cancel_safety;
#[cfg(feature = "test-support")]
mod capture_isolation;
mod command;
#[cfg(feature = "test-support")]
mod command_chain;
#[cfg(feature = "test-support")]
mod commands;
#[cfg(all(feature = "control-mode", feature = "test-support"))]
mod control;
#[cfg(all(feature = "control-mode", feature = "test-support"))]
mod control_cleanup;
#[cfg(all(feature = "control-mode", feature = "test-support"))]
mod control_mode_routing;
mod examples_manifest;
#[cfg(feature = "derive")]
mod filter_dialect;
#[cfg(feature = "query")]
#[cfg(feature = "test-support")]
mod filter_hierarchy;
#[cfg(feature = "query")]
#[cfg(feature = "test-support")]
mod filter_tree;
#[cfg(feature = "test-support")]
mod format_injection;
#[cfg(feature = "test-support")]
mod hierarchy;
#[cfg(feature = "test-support")]
mod limits;
#[cfg(all(feature = "test-support", feature = "query"))]
mod listing_failures;
#[cfg(feature = "query")]
#[cfg(feature = "derive")]
mod macros_readme;
#[cfg(feature = "test-support")]
mod mutations;
#[cfg(all(feature = "control-mode", feature = "test-support"))]
mod optional_control;
#[cfg(feature = "test-support")]
mod options;
#[cfg(feature = "test-support")]
mod pane_wait_dead;
#[cfg(all(feature = "plan", feature = "test-support"))]
mod plan;
#[cfg(all(feature = "plan", feature = "schema"))]
mod plan_schema;
#[cfg(feature = "test-support")]
mod positional_args;
#[cfg(feature = "query")]
mod query;
#[cfg(feature = "test-support")]
mod scoped;
#[cfg(feature = "test-support")]
mod scoped_creation;
mod target;
mod tmux_text;
mod version;
#[cfg(feature = "test-support")]
mod window_links;
