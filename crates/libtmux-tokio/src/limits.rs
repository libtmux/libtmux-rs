//! Budgets that bound what one server may consume.
//!
//! tmux is not an adversary, but it is an unbounded producer: a pane with a
//! large history, a buffer someone pasted a file into, or a `run-shell` that
//! keeps printing all answer with as many bytes as they have. A library that
//! reads those into memory without a ceiling makes the operating system decide
//! when to stop, which it does by killing the caller's process.
//!
//! These are deliberately generous rather than tight. The point is that a
//! ceiling exists and is named in an error, not that it is small.

#[cfg(feature = "control-mode")]
pub use libtmux_core::ControlClientLimits;
pub use libtmux_core::{DispatchLimits, OutputLimits};

#[cfg(feature = "control-mode")]
pub use libtmux_core::ControlLimits;
