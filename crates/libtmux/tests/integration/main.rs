//! Consolidated integration test suite for `libtmux`.

#[cfg(all(feature = "control-mode", feature = "test-support"))]
mod capability_routes;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod capture_fidelity;
mod client_errors;
#[cfg(all(
    feature = "control-mode",
    feature = "test-support",
    any(feature = "blocking", feature = "tokio")
))]
mod control_clients;
#[cfg(all(
    feature = "control-mode",
    feature = "test-support",
    any(feature = "blocking", feature = "tokio")
))]
mod control_wrappers;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod find_or_create;
#[cfg(all(feature = "blocking", feature = "tokio", feature = "test-support"))]
mod first_pane;
#[cfg(any(feature = "blocking", feature = "tokio"))]
#[path = "../support/fixture.rs"]
mod fixture;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod generation;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod named_keys;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod owned_program;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod pane_exit;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod pane_program;
#[cfg(all(
    feature = "plan",
    feature = "test-support",
    any(feature = "blocking", feature = "tokio")
))]
mod plan_mark;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod ranged_capture;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod refresh;
#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
mod session_options;
#[cfg(any(feature = "blocking", feature = "tokio"))]
mod temporary_server;
