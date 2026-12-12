//! Domain layer: the business concepts (usage windows, limits, urgency levels, pace).
//! Depends on nothing else in the crate.

mod timing;
mod usage;

pub use timing::*;
pub use usage::*;
