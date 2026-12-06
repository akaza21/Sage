use serde_json::Value;

use super::{
    child,
    generated_cases::{FROZEN_CASES, FrozenCase, FrozenOwner, FrozenPhase},
    host, oracle,
};

fn check(ids: &[&str], owner: FrozenOwner, execute: fn(&FrozenCase) -> Value) {
    for id in ids {
        let case = FROZEN_CASES.iter().find(|case| case.id == *id).unwrap();
        assert!(case.owner == owner);
        assert!(case.phase == FrozenPhase::Foundation);
        oracle::assert_literal(case, execute(case));
    }
}

#[test]
fn frozen_schema_cases_execute_against_the_production_migration() {
    check(host::CASE_IDS, FrozenOwner::Host, host::execute);
}

#[test]
fn frozen_child_framing_and_structural_cases_execute_against_production_ingress() {
    check(
        child::WIRE_CASE_IDS,
        FrozenOwner::Child,
        child::execute_wire,
    );
}

#[test]
fn frozen_child_semantic_limits_execute_against_shared_production_ingress() {
    check(
        child::SEMANTIC_CASE_IDS,
        FrozenOwner::Child,
        child::execute_semantic,
    );
}

#[test]
fn frozen_child_unknown_events_fail_closed_without_capability_escalation() {
    check(
        child::UNKNOWN_CASE_IDS,
        FrozenOwner::Child,
        child::execute_unknown,
    );
}

#[test]
fn frozen_child_stderr_limits_execute_against_the_bounded_native_ring() {
    check(
        child::STDERR_CASE_IDS,
        FrozenOwner::Child,
        child::execute_stderr,
    );
}

#[test]
fn frozen_child_item_terminals_are_idempotent_and_late_safe() {
    check(
        child::ITEM_CASE_IDS,
        FrozenOwner::Child,
        child::execute_item,
    );
}

#[test]
fn frozen_child_permissions_decline_durably_and_fail_closed() {
    check(
        child::PERMISSION_CASE_IDS,
        FrozenOwner::Child,
        child::execute_permission,
    );
}

#[test]
fn frozen_stale_project_completion_is_durable_but_projection_suppressed() {
    check(
        child::STALE_PROJECTION_CASE_IDS,
        FrozenOwner::Child,
        child::execute_stale_projection,
    );
}

#[test]
fn frozen_native_child_activity_uses_one_session_tree_and_bounded_projection() {
    check(
        child::ACTIVITY_CASE_IDS,
        FrozenOwner::Child,
        child::execute_activity,
    );
}

#[test]
fn frozen_scoped_capacity_cases_execute_against_the_shared_lease_authority() {
    check(
        host::CAPACITY_CASE_IDS,
        FrozenOwner::Host,
        host::execute_capacity,
    );
}

#[test]
fn frozen_queue_cases_execute_against_production_capacity_authorities() {
    check(host::QUEUE_CASE_IDS, FrozenOwner::Host, host::execute_queue);
}

#[test]
fn frozen_process_launch_metadata_bounds_are_cross_platform_and_pre_spawn() {
    check(
        host::PROCESS_CASE_IDS,
        FrozenOwner::Host,
        host::execute_process,
    );
}

#[test]
fn frozen_item_activity_and_collaboration_bounds_use_production_observers() {
    check(host::STORE_CASE_IDS, FrozenOwner::Host, host::execute_store);
}

#[test]
fn frozen_cursor_prompt_and_normalized_payload_bounds_use_shared_contracts() {
    check(
        host::CONTRACT_CASE_IDS,
        FrozenOwner::Host,
        host::execute_contract,
    );
}

#[test]
fn frozen_capability_and_provenance_integrity_rejects_before_persistence() {
    check(
        host::METADATA_CASE_IDS,
        FrozenOwner::Host,
        host::execute_metadata,
    );
}

#[test]
fn frozen_permission_failures_use_the_mandatory_deny_and_teardown_contract() {
    check(
        host::PERMISSION_CASE_IDS,
        FrozenOwner::Host,
        host::execute_permission,
    );
}

#[test]
fn frozen_migration_cases_execute_against_production_recovery() {
    let ids: &[&str] = if cfg!(windows) {
        host::MIGRATION_CASE_IDS
    } else {
        &["migration-recovery-insufficient-space"]
    };
    check(ids, FrozenOwner::Host, host::execute_migration);
}

#[test]
fn frozen_native_and_relative_path_bounds_fail_before_filesystem_or_webview_ingress() {
    check(
        host::RESOURCE_CASE_IDS,
        FrozenOwner::Host,
        host::execute_resource,
    );
}
