//! Errors returned by the Tokio client.
#[cfg(feature = "control-mode")]
pub use libtmux_core::driver::ControlModeErrorKind;
pub use libtmux_core::driver::{
    Error, ErrorKind, IdParseError, ListingDecodeError, ObjectKind, OptionErrorKind, ScopeError,
    ServerConfigurationErrorKind, ServerGoneKind,
};
pub(in crate::tokio) use libtmux_core::driver::{
    NO_CURRENT_CLIENT, NO_CURRENT_TARGET, NO_SUCH_NEIGHBOUR,
};
#[cfg(test)]
mod compat_tests;
#[cfg(test)]
mod tests;

mod examples;

#[cfg(test)]
use libtmux_core::driver::SENSITIVE_OUTPUT_WITHHELD;
