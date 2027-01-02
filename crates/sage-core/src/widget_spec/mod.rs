//! Strict pure-Rust declarative AST and fail-closed validator for Tier 1 native GPUI widget
//! artifacts (`kind: "widget"`).

mod fingerprint;
mod partial;
mod plot_data;
mod security;
mod types;
mod validate;
mod validate_ext;

pub use self::fingerprint::{chart_series_fingerprint, table_content_fingerprint};
pub use self::partial::{PartialWidgetPreview, parse_partial_widget};
pub use self::plot_data::*;
pub use self::types::*;
pub use self::validate::{parse_and_validate_widget, validate_widget_spec};
