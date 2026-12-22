//! App contract suites that share one test program, so the app is linked once for all of them
//! instead of once per file.
//!
//! Tests in here run side by side in one process. Add a suite only if it can: one that sets
//! environment variables, checks the browser, diagram or appearance state shared by the whole
//! process, or depends on real-time delays stays a program of its own in `tests/`.

mod annotation_voice_contracts;
mod artifact_inline_card_contracts;
mod chat_overview_lifecycle_contracts;
mod composer_cite_contracts;
mod discovery_settings_contracts;
mod editor_discard_reload_contracts;
mod editor_parity_dock_sleep_contracts;
mod gpui_stability_contracts;
mod inbox_filter_contracts;
mod linear_settings_contracts;
mod overview_compact_contracts;
mod review_foundation_contracts;
mod scm_editor_browser_contracts;
mod scm_ux_contracts;
mod slash_menu_contracts;
mod transcript_overview_contracts;
mod tray_lifecycle_contracts;
mod turn_error_ux_contracts;
mod ui_kit_contracts;
mod wave10_shell_sidebar_contracts;
mod wave11_contracts;
mod wave12_contracts;
mod wave13_contracts;
mod wave14_contracts;
mod wave15_contracts;
mod wave31_f1_f2_contracts;
mod wave9_backend_contracts;
