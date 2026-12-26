use serde_json::json;

use super::*;

#[test]
fn wire_defaults_are_tolerated_but_never_confirmed_by_generic_acp() {
    for default in [json!("high"), json!("unsupported"), json!(null), json!(1)] {
        let mut option = select();
        option["defaultValue"] = default.clone();
        let config = SessionConfig::from_wire(&json!({"configOptions":[option]}), true).unwrap();
        let wire = serde_json::to_value(config).unwrap();
        assert_eq!(wire["configOptions"][0]["category"], "thought_level");
        assert!(
            wire["configOptions"][0].get("defaultValue").is_none(),
            "{default}"
        );
    }
}

#[test]
fn confirmed_model_and_effort_are_binding_metadata_that_the_wire_cannot_set_or_select() {
    let supplied = json!({"configOptions":[],"confirmedEffort":"high","confirmedModel":{"id":"actual","name":"Actual"}});
    let mut config = SessionConfig::from_wire(&supplied, true).unwrap();
    assert!(config.confirmed_model.is_none());
    assert!(config.confirmed_effort.is_none());

    config.confirmed_effort = Some(RequiredText::new("reasoningEffort", "high").unwrap());
    config.confirmed_model = Some(ConfirmedModel {
        id: RequiredText::new("modelId", "actual").unwrap(),
        name: Some(RequiredText::new("modelName", "Actual").unwrap()),
    });
    assert!(config.validate().is_ok());
    for (option, value) in [("effort", "high"), ("model", "actual")] {
        assert!(
            config.validate_value(option, &selected(value)).is_err(),
            "{option}"
        );
    }
}

fn select() -> serde_json::Value {
    json!({"id":"effort","name":"Effort","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"high","name":"High"}]})
}

fn selected(value: &str) -> ConfigValue {
    ConfigValue::Select {
        value: ConfigId::new("value", value).unwrap(),
    }
}

#[test]
fn initial_and_replacement_config_preserve_v1_forms() {
    let state = SessionConfig::from_wire(&json!({"modes":{"currentModeId":"ask","availableModes":[{"id":"ask","name":"Ask"}]},"configOptions":[select()]}), true).unwrap();
    assert_eq!(state.config_options.as_slice().len(), 1);
    assert_eq!(
        state.modes.as_ref().unwrap().current_mode_id.as_str(),
        "ask"
    );
    let grouped = json!({"configOptions":[{"id":"model","name":"Model","type":"select","currentValue":"a","options":[{"group":"models","name":"Models","options":[{"value":"a","name":"A"}]}]},{"id":"flag","name":"Flag","type":"boolean","currentValue":false}]});
    assert_eq!(
        SessionConfig::from_wire(&grouped, true)
            .unwrap()
            .config_options
            .as_slice()
            .len(),
        2
    );
}

#[test]
fn unknown_options_and_unnegotiated_booleans_survive_as_unsupported_and_are_never_settable() {
    for (option, booleans, kind) in [
        (
            json!({"id":"x","name":"X","type":"boolean","currentValue":true}),
            false,
            "boolean",
        ),
        (
            json!({"id":"x","name":"X","type":"text","currentValue":"a","placeholder":"b"}),
            true,
            "text",
        ),
    ] {
        let wire = json!({"configOptions":[select(), option]});
        let config = SessionConfig::from_wire(&wire, booleans).unwrap();
        assert!(matches!(
            config.config_options.as_slice()[0].kind,
            ConfigKind::Select { .. }
        ));
        assert_eq!(
            config.validate_value("x", &selected("a")).unwrap_err(),
            SessionConfigError::ValueNotAdvertised
        );
        let projected = serde_json::to_value(&config).unwrap();
        assert_eq!(
            projected["configOptions"][1],
            json!({"id":"x","name":"X","type":"unsupported","kind":kind})
        );
        assert_eq!(
            SessionConfig::from_wire(&projected, booleans).unwrap(),
            config
        );
    }
}

#[test]
fn opencode_session_configuration_decodes_from_its_captured_response() {
    let frames =
        include_str!("../../../../tests/fixtures/harness-traces/opencode/tool-kinds/frames.jsonl");
    let response = frames
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|frame| frame["frame"]["id"] == json!(2) && frame["frame"]["result"].is_object())
        .expect("opencode session/new response");
    let config = SessionConfig::from_wire(&response["frame"]["result"], true).unwrap();
    let ids = config
        .config_options
        .as_slice()
        .iter()
        .map(|option| option.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["model", "mode"]);
    assert!(
        config
            .config_options
            .as_slice()
            .iter()
            .all(|option| matches!(option.kind, ConfigKind::Select { .. }))
    );
}

#[test]
fn malformed_duplicate_and_over_budget_config_fail_closed() {
    for value in [
        json!({"modes":{"currentModeId":"missing","availableModes":[{"id":"ask","name":"Ask"}]}}),
        json!({"configOptions":[select(),select()]}),
        json!({"configOptions":[{"id":"x","name":"X","type":"select","currentValue":"a","options":[{"value":"b","name":"B"}]}]}),
        json!({"configOptions":[{"id":"x","name":"X","type":"select","currentValue":"a","options":[{"value":"a","name":"A"},{"value":"a","name":"Again"}]}]}),
        json!({"configOptions":[{"id":"x","name":"X","type":"select","currentValue":"a","options":[{"value":"a","name":"A"},{"group":"g","name":"G","options":[]}]}]}),
        json!({"configOptions":vec![select();129]}),
        json!({"modes":{"currentModeId":"a","availableModes":[{"id":"a","name":"x".repeat(131073)}]}}),
    ] {
        assert!(
            SessionConfig::from_wire(&value, true).is_err(),
            "accepted {value}"
        );
    }
}

#[test]
fn config_budget_counts_only_admitted_canonical_fields() {
    let mut option = select();
    option["vendorExtension"] = json!("x".repeat(131_073));
    assert!(SessionConfig::from_wire(&json!({"configOptions":[option]}), true).is_ok());

    let admitted = (0..8)
        .map(|index| {
            json!({
                "id": format!("flag-{index}"),
                "name": "Flag",
                "description": "x".repeat(16_384),
                "type": "boolean",
                "currentValue": false
            })
        })
        .collect::<Vec<_>>();
    let err = SessionConfig::from_wire(&json!({"configOptions": admitted}), true).unwrap_err();
    assert_eq!(err, SessionConfigError::ByteLimitExceeded);
}

#[test]
fn config_value_accepts_v1_string_fallback_and_rejects_wrong_shapes() {
    for value in [
        json!({"value":"high"}),
        json!({"type":"select","value":"high"}),
        json!({"type":"text","value":"high"}),
    ] {
        assert_eq!(
            serde_json::from_value::<ConfigValue>(value).unwrap(),
            selected("high")
        );
    }
    assert_eq!(
        serde_json::from_value::<ConfigValue>(json!({"type":"boolean","value":true})).unwrap(),
        ConfigValue::Boolean { value: true }
    );
    for value in [
        json!({"type":"boolean","value":"high"}),
        json!({"type":"text","value":true}),
    ] {
        assert!(serde_json::from_value::<ConfigValue>(value).is_err());
    }
}

#[test]
fn only_advertised_values_are_valid_and_current_mode_is_authoritative() {
    let mut state = SessionConfig::from_wire(&json!({"modes":{"currentModeId":"ask","availableModes":[{"id":"ask","name":"Ask"},{"id":"code","name":"Code"}]},"configOptions":[select()]}), true).unwrap();
    assert!(state.validate_mode("code").is_ok());
    assert_eq!(
        state.modes.as_ref().unwrap().current_mode_id.as_str(),
        "ask"
    );
    assert!(state.validate_value("effort", &selected("high")).is_ok());
    assert!(
        state
            .validate_value("effort", &ConfigValue::Boolean { value: true })
            .is_err()
    );
    assert!(
        state
            .set_current_mode(ConfigId::new("mode", "missing").unwrap())
            .is_err()
    );
    state
        .set_current_mode(ConfigId::new("mode", "code").unwrap())
        .unwrap();
    assert_eq!(state.modes.unwrap().current_mode_id.as_str(), "code");
}
