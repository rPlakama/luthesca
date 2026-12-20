//! Shared server utilities.

pub mod singleflight;

pub use singleflight::{ClaimGuard, SharedError, Singleflight};
