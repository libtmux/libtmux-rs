//! Consolidated integration test suite for `tmux-mcp`.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

#[path = "../support/fixture.rs"]
mod fixture;

#[path = "../support/mod.rs"]
mod support;

mod agent;
mod echo_contract;
mod optional_features;
mod paste_enter;
mod schema;
mod surface;
mod tools;
mod wait_contracts;
mod window_links;
