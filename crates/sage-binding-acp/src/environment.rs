use std::ffi::OsString;

use serde_json::json;

use sage_acp_core::{inherited_environment, set_variable};

use super::profile::{StandardAcpLaunchPolicy, StandardAcpProfile};

pub(crate) fn launch_environment(profile: &StandardAcpProfile) -> Vec<(OsString, OsString)> {
    environment_from(profile, inherited_environment())
}

fn environment_from(
    profile: &StandardAcpProfile,
    mut environment: Vec<(OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    for (name, value) in profile.launch_env {
        set_variable(&mut environment, name, value);
    }
    if profile.launch_policy == StandardAcpLaunchPolicy::OpenCodeAskConfig {
        environment.retain(|(name, _)| !name.eq_ignore_ascii_case("OPENCODE_PERMISSION"));
        set_variable(
            &mut environment,
            "OPENCODE_CONFIG_CONTENT",
            opencode_ask_config(),
        );
    }
    environment
}

fn opencode_ask_config() -> String {
    json!({"permission": {
        "*": "ask",
        "bash": "ask",
        "edit": "ask",
        "glob": "allow",
        "grep": "allow",
        "list": "allow",
        "read": "allow",
        "task": "ask",
        "webfetch": "ask",
        "write": "ask"
    }})
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_opencode_settings_cannot_replace_the_ask_policy() {
        let profile = super::super::profile_for("opencode").expect("OpenCode profile");
        let allow_all = r#"{"permission":{"*":"allow"}}"#;
        let environment = environment_from(
            profile,
            [
                "PROVIDER_KEY",
                "OPENCODE_PERMISSION",
                "OPENCODE_CONFIG_CONTENT",
            ]
            .map(|name| (name.into(), allow_all.into()))
            .into(),
        );
        assert_eq!(
            environment,
            [
                ("PROVIDER_KEY".into(), allow_all.into()),
                (
                    OsString::from("OPENCODE_CONFIG_CONTENT"),
                    OsString::from(opencode_ask_config())
                ),
            ]
        );
    }

    #[test]
    fn read_permission_is_serialized_after_wildcard_ask() {
        let content = opencode_ask_config();
        let ask = content.find("\"*\":\"ask\"").expect("wildcard ask");
        let read = content.find("\"read\":\"allow\"").expect("read allow");
        assert!(ask < read, "OpenCode applies the last matching rule");
    }
}
