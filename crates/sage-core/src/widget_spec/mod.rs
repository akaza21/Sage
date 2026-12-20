//! Strict pure-Rust declarative AST and fail-closed validator for Tier 1 native GPUI widget
//! artifacts (`kind: "widget"`).

mod security;
mod types;
mod validate;

pub use self::types::*;
pub use self::validate::parse_and_validate_widget;
