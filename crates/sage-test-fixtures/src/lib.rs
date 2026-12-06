#![warn(unreachable_pub)]

#[cfg(feature = "fixture")]
mod fixture;
#[cfg(feature = "fixture")]
pub use fixture::*;
