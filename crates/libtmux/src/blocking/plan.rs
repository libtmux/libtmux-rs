//! Execute shared plans with a blocking client.
mod run;

pub use libtmux_core::plan::*;
pub use run::{PlanResult, StepOutcome};
