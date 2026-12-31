#[path = "../browser_pane/mod.rs"]
mod browser_pane;
#[path = "../chat_turns/mod.rs"]
mod chat_turns;
mod editor_steps;
#[path = "../project_with_chat/mod.rs"]
mod project_with_chat;
mod repeated_reads;
#[cfg(not(target_os = "macos"))]
#[path = "../voice_models/mod.rs"]
mod voice_models;

mod agent_program_contracts;
mod annotation_voice_contracts;
mod artifact_inline_card_contracts;
mod browser_annotation_zoom_contracts;
mod chat_choices_contracts;
mod chat_transcript_contracts;
mod chat_typing_contracts;
mod composer_cite_contracts;
mod editor_discard_reload_contracts;
mod editor_ergonomics_contracts;
mod editor_folder_tabs_contracts;
mod editor_multitab_sleep_contracts;
mod editor_terminal_contracts;
mod file_chat_contracts;
mod git_and_save_contracts;
mod keyboard_shortcuts_contracts;
mod long_chat_contracts;
mod m2b_remote_hosts_contracts;
mod m3_host_integration_contracts;
mod m3_review_fixes_contracts;
mod m3_round4_contracts;
mod macos_parity_contracts;
mod open_requests_contracts;
mod overview_compact_contracts;
mod pinned_browser_ux_contracts;
mod remote_browser_isolation_contracts;
mod review_contracts;
mod right_pane_diagrams_contracts;
mod runtime_responsiveness_contracts;
mod slash_menu_contracts;
mod surface_level_contracts;
mod terminal_browser_contracts;
mod transcript_overview_contracts;
mod tray_lifecycle_contracts;
mod tree_diff_unify_contracts;
mod turn_error_ux_contracts;
mod untrusted_text_contracts;
mod voice_paste_contracts;
mod wave9_backend_contracts;
mod widget_renderer_contracts;
