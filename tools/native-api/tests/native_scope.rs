//! Compile and exercise the native scope implementation against shared errors.

pub use libtmux_core::driver::{Error as ObjectError, ErrorKind, ScopeError};

#[path = "../../../crates/libtmux-blocking/src/internal/scoped.rs"]
mod scoped;
