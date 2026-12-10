//! Stands in for `libtmux::blocking`, the module the scope source names.

pub(crate) use libtmux_core::driver::{Error as ObjectError, ErrorKind, ScopeError};

#[path = "../../../../crates/libtmux/src/blocking/internal/scoped.rs"]
mod scoped;
