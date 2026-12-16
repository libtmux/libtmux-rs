//! Consolidated integration test suite for `tmux-workspace`.

#![cfg_attr(
    feature = "cli",
    expect(
        clippy::expect_used,
        reason = "CLI integration test helpers assert fixture invariants rather than propagate errors"
    )
)]

#[cfg(feature = "cli")]
#[path = "../support/fixture.rs"]
mod fixture;

#[cfg(feature = "cli")]
#[path = "../support/mod.rs"]
mod support;

mod build;
#[cfg(all(
    feature = "cli",
    not(any(
        target_os = "cygwin",
        target_os = "emscripten",
        target_os = "fuchsia",
        target_os = "horizon",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "redox",
        target_os = "wasi"
    ))
))]
mod cli_extensions;
#[cfg(feature = "cli")]
mod cli_generate;
#[cfg(feature = "cli")]
mod cli_listing;
#[cfg(feature = "cli")]
mod cli_signals;
mod readme;
