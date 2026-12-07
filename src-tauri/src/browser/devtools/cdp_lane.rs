mod annotate;
mod chromium;
mod select;
mod site;

use sage_browser::{
    cdp_lane::Lane, cdp_lane::agent_marker, cdp_lane::core_cases, cdp_lane::developer,
    cdp_lane::device, cdp_lane::isolation,
};

pub(super) fn open(path: &str) -> Lane {
    Lane::open_with(path, chromium::launch, site::page)
}

#[test]
fn snapshot_of_a_ten_thousand_node_page_fails_closed_within_its_caps() {
    core_cases::run_snapshot_ten_thousand_nodes_fails_closed(open("/big.html"));
}

#[test]
fn click_fill_and_key_reach_the_page_and_fill_never_echoes_its_value() {
    core_cases::run_click_fill_and_key_never_echo_fill(open("/form.html"));
}

#[test]
fn password_and_hidden_token_canaries_never_leave_the_page() {
    core_cases::run_password_and_hidden_token_canaries_never_leave(open("/form.html"));
}

#[test]
fn wait_for_text_matches_visible_text_and_times_out_otherwise() {
    core_cases::run_wait_for_text(open("/landing.html"));
}

#[test]
fn screenshot_admits_the_viewport_and_refuses_captures_beyond_browser_limits() {
    core_cases::run_screenshot_limits(open("/landing.html"));
}

#[test]
fn handles_from_before_a_navigation_fail_as_stale() {
    core_cases::run_handles_from_before_navigation_stale(open("/navigates.html"));
}

#[test]
fn prompt_injection_text_comes_back_as_bounded_page_data_only() {
    core_cases::run_prompt_injection_bounded_data_only(open("/injection.html"));
}

#[test]
fn s8_text_wait_ignores_a_page_that_replaces_includes() {
    core_cases::run_s8_text_wait_ignores_replaced_includes(open("/includes.html"));
}

#[test]
fn the_marker_outlines_the_target_with_a_cursor_and_clearing_restores_the_page() {
    agent_marker::run_marker_outline_and_clear(open("/hostile.html"));
}

#[test]
fn an_agent_act_leaves_no_marker_and_turns_the_overlay_off_again() {
    agent_marker::run_agent_act_clears_overlay(open("/hostile.html"));
}

#[test]
fn device_presets_reach_the_page_survive_navigation_and_reset() {
    device::run_device_presets_reach_page_and_reset(open("/landing.html"));
}

#[test]
fn a_script_runs_in_the_page_and_its_value_comes_back() {
    developer::run_script_value_returns(open("/form.html"));
}

#[test]
fn developer_evaluation_preserves_lexical_declarations_across_calls() {
    developer::run_lexical_declarations_preserved(open("/form.html"));
}

#[test]
fn result_serialization_preserves_page_state_even_for_proxies() {
    developer::run_result_serialization_preserves_state(open("/form.html"));
}

#[test]
fn completed_object_results_are_collectible_on_every_outcome() {
    developer::run_completed_object_results_collectible(open("/form.html"));
}

#[test]
fn a_raw_command_ends_the_handles_a_snapshot_issued() {
    developer::run_raw_command_ends_snapshot_handles(open("/form.html"));
}

#[test]
fn secrets_in_a_raw_result_are_redacted_before_the_agent_sees_them() {
    developer::run_secrets_redacted_in_raw_result(open("/form.html"));
}

#[test]
fn a_result_over_the_cap_fails_and_a_bad_method_is_refused() {
    developer::run_result_over_cap_and_bad_method(open("/form.html"));
}

#[test]
fn a_late_evaluation_answer_still_releases_its_objects() {
    developer::run_late_evaluation_releases_objects(open("/form.html"));
}

#[test]
fn closing_with_an_evaluation_in_flight_ends_promptly() {
    developer::run_closing_with_in_flight_evaluation_ends_promptly(open("/form.html"));
}

#[test]
fn s8_text_wait_reads_the_real_page_under_overridden_globals() {
    isolation::run_s8_text_wait_under_overridden_globals(open("/hostile.html"));
}

#[test]
fn s8_page_context_reports_the_real_title_and_selection() {
    isolation::run_s8_page_context_real_title_and_selection(open("/hostile.html"));
}

#[test]
fn s8_click_and_fill_use_pristine_dom_methods_and_hide_the_value_from_page_and_instance_hooks() {
    isolation::run_s8_click_and_fill_pristine_dom(open("/hostile.html"));
}

#[test]
fn s8_isolated_world_is_made_once_per_document_and_again_after_each_navigation() {
    isolation::run_s8_isolated_world_once_per_document(open("/hostile.html"));
}

#[test]
fn s8_scroll_uses_the_pristine_scroll_by() {
    isolation::run_s8_scroll_pristine_scroll_by(open("/hostile.html"));
}

#[test]
fn s8_a_page_with_a_huge_url_and_frame_tree_cannot_starve_agent_scripts() {
    isolation::run_s8_huge_url_and_frame_tree(open("/hostile.html"));
}

#[test]
fn s8_a_world_whose_document_went_away_is_made_again() {
    isolation::run_s8_world_remade_after_document_replaced(open("/hostile.html"));
}

#[test]
fn s8_a_wait_while_loading_skips_an_outgoing_page_the_agent_scripted() {
    isolation::run_s8_wait_skips_outgoing_scripted(open("/shared-old.html"));
}

#[test]
fn s8_a_wait_while_loading_skips_an_outgoing_page_the_agent_never_scripted() {
    isolation::run_s8_wait_skips_outgoing_unscripted(open("/shared-old.html"));
}
