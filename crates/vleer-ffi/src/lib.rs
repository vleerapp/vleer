mod core;
mod error;
mod types;

pub use core::{CoreEvent, CoreListener, VleerCore};
pub use error::VleerError;
pub use types::*;

uniffi::setup_scaffolding!();
