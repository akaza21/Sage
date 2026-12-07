use super::{catalog_page_crossing_turn, run_catalog_page_crossing_turn};
use serde_json::json;

#[test]
fn cold_first_prompt_applies_mid_turn_catalog_and_exposes_effort_after_completion() {
    catalog_page_crossing_turn(true, true, None, false);
}

#[test]
fn catalog_page_crosses_response_started_and_completed_without_active_pagination() {
    catalog_page_crossing_turn(false, true, None, false);
}

#[test]
fn catalog_page_after_turn_completion_updates_effort_without_teardown() {
    catalog_page_crossing_turn(true, false, None, false);
}

#[test]
fn deferred_catalog_cursor_resumes_at_next_idle_point() {
    catalog_page_crossing_turn(false, true, None, true);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CatalogFailure {
    BeforePrompt,
    DuringTurn,
    AfterTurn,
}

#[test]
fn catalog_error_before_prompt_preserves_empty_or_partial_catalog_and_live_session() {
    for cold_prompt in [true, false] {
        catalog_page_crossing_turn(
            cold_prompt,
            false,
            Some(CatalogFailure::BeforePrompt),
            false,
        );
    }
}

#[test]
fn catalog_error_during_turn_preserves_empty_or_partial_catalog_and_live_session() {
    for cold_prompt in [true, false] {
        catalog_page_crossing_turn(cold_prompt, true, Some(CatalogFailure::DuringTurn), false);
    }
}

#[test]
fn catalog_error_after_turn_preserves_empty_or_partial_catalog_and_live_session() {
    for cold_prompt in [true, false] {
        catalog_page_crossing_turn(cold_prompt, false, Some(CatalogFailure::AfterTurn), false);
    }
}

#[test]
fn catalog_errors_without_confirmed_session_metadata_never_publish_config() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for cold_prompt in [true, false] {
        for failure in [
            CatalogFailure::BeforePrompt,
            CatalogFailure::DuringTurn,
            CatalogFailure::AfterTurn,
        ] {
            runtime.block_on(run_catalog_page_crossing_turn(
                cold_prompt,
                failure == CatalogFailure::DuringTurn,
                Some(failure),
                false,
                None,
                false,
            ));
        }
    }
}

#[test]
fn invalid_catalog_page_idle_preserves_partial_catalog_and_stops_paging() {
    rejected_catalog_pages(Some(CatalogFailure::BeforePrompt), false);
}

#[test]
fn invalid_catalog_page_mid_turn_preserves_partial_catalog_and_stops_paging() {
    rejected_catalog_pages(Some(CatalogFailure::DuringTurn), true);
}

#[test]
fn invalid_catalog_page_after_turn_preserves_partial_catalog_and_stops_paging() {
    rejected_catalog_pages(Some(CatalogFailure::AfterTurn), false);
}

fn rejected_catalog_pages(failure: Option<CatalogFailure>, during_turn: bool) {
    let model = json!({"id":"replacement","displayName":"Replacement"});
    let invalid_pages = [
        json!({"data":[model],"nextCursor":"x".repeat(513)}),
        json!({"data":[{"id":"","displayName":"Invalid"}],"nextCursor":"third"}),
        json!("not a result object"),
    ];
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for result in invalid_pages {
        runtime.block_on(run_catalog_page_crossing_turn(
            false,
            during_turn,
            failure,
            false,
            Some(result),
            true,
        ));
    }
}
