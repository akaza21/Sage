use serde_json::{Value, json};

use super::schema::{Evidence, SchemaBuild};
use super::*;

fn replace_definition(evidence: &mut Evidence, build: &mut SchemaBuild, name: &str, shape: Value) {
    build
        .definitions
        .insert(name.to_owned(), evidence.schemas.len());
    evidence.schemas.push(shape);
}

#[test]
fn missing_turn_notifications_and_browser_calls_degrade_the_wire() {
    for method in [
        "notification:turn/started",
        "server:item/tool/call",
        "reply:item/tool/call",
    ] {
        let evidence = Evidence::recorded();
        let mut build = evidence.builds[2].clone();
        build.wire.remove(method);
        assert!(evidence.failures(&build).contains(&method.to_owned()));
    }
}

#[test]
fn floor_policy_grants_full_capabilities_at_or_above_min_and_degrades_below() {
    for version in [
        "0.167.0",
        "codex-cli 0.167.1",
        "0.168.0-alpha.1",
        "0.170.0",
        "codex-cli 0.170.0",
        "0.170.0+other",
        "0.171.0",
        "0.175.0",
        "codex-cli 0.175.0",
    ] {
        assert!(codex_build_policy(version).characterised(), "{version}");
        let token = version.split_ascii_whitespace().next_back().unwrap();
        assert!(
            protocol_capabilities(&format!("codex-app-server-observed-{token}")).browser,
            "{version}"
        );
    }
    for version in [
        "",
        "codex-cli",
        "latest",
        "0.146.0",
        "0.166.9",
        "0.167.0-rc.1",
        "1.0.0",
        "99.0.0",
        "0.170.0\u{7}",
    ] {
        assert_eq!(
            codex_build_policy(version),
            CodexCapabilities::default(),
            "{version}"
        );
    }
    assert!(
        builds()
            .iter()
            .any(|build| build.version == "0.170.0" && build.capabilities.characterised())
    );
}

#[test]
fn release_0170_is_proven_with_new_optional_properties_sage_never_sends() {
    let evidence = Evidence::recorded();
    let build = evidence
        .builds
        .iter()
        .find(|build| build.version == "0.170.0")
        .unwrap();
    assert_eq!(evidence.failures(build), Vec::<String>::new());
    assert!(codex_build_policy(&build.version).characterised());
}

#[test]
fn release_0172_codex_error_info_variants_and_retired_current_time_stay_compatible() {
    let mut evidence = Evidence::recorded();
    let mut build = evidence
        .builds
        .iter()
        .find(|build| build.version == "0.170.0")
        .unwrap()
        .clone();
    build.version = "0.172.0".to_owned();
    assert!(!build.wire.contains_key("server:currentTime/read"));
    assert!(!build.wire.contains_key("reply:currentTime/read"));

    let mut error_info = evidence.schemas[build.definitions["CodexErrorInfo"]].clone();
    let variants = error_info["anyOf"][0]["enum"].as_array_mut().unwrap();
    for added in [
        "apiKeySpendLimitExceeded",
        "projectSpendLimitExceeded",
        "organizationSpendLimitExceeded",
        "bioPolicy",
    ] {
        variants.push(json!(added));
    }
    replace_definition(
        &mut evidence,
        &mut build,
        "CodexErrorInfo",
        error_info.clone(),
    );
    assert_eq!(evidence.failures(&build), Vec::<String>::new());

    let mut narrowed = error_info.clone();
    narrowed["anyOf"][0]["enum"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    replace_definition(&mut evidence, &mut build, "CodexErrorInfo", narrowed);
    assert!(!evidence.failures(&build).is_empty());

    error_info["anyOf"].as_array_mut().unwrap().pop();
    replace_definition(&mut evidence, &mut build, "CodexErrorInfo", error_info);
    assert!(!evidence.failures(&build).is_empty());
}
