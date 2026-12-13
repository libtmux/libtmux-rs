//! Consolidated integration test suite for `tmux-mcp`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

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
