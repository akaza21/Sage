use std::{
    ffi::OsString,
    path::Path,
    process::Command,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::admission::{AdmittedClaudeSdkBinding, allows_full_access, sdk_args};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::usage::{UsageProbeOutcome, UsageSnapshot};
use sage_core::limits::LIMITS;
use sage_domain::harness::ModelOption;

use sage_acp_core::MAX_COMMANDS;
use sage_acp_core::{
    AvailableCommand, LineProbe, ProbeCache, exchange_lines, known_or_probe, place_commands,
    runs_as_root,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const REQUEST_ID: &str = "sage-model-probe";
const SETTINGS_ID: &str = "sage-settings-probe";
const USAGE_ID: &str = "sage-usage-probe";
const USAGE_REFRESH_COOLDOWN: Duration = Duration::from_secs(10);
const MAX_EFFORT_LEVELS: usize = 16;
const MAX_EFFORT_BYTES: usize = 64;
const RETRY_AFTER: Duration = Duration::from_secs(10);
const SETTINGS_TIMEOUT: Duration = Duration::from_secs(6);
const PROBE_ARGS: [&str; 3] = [
    "--strict-mcp-config",
    "--settings",
    r#"{"disableAllHooks":true}"#,
];

struct Listing {
    models: Vec<ModelOption>,
    settings: Option<Value>,
    commands: Vec<AvailableCommand>,
}

static PROBED: ProbeCache<Option<Listing>> = ProbeCache::new(1);
static PROBED_USAGE: ProbeCache<UsageSnapshot> = ProbeCache::new(1);
static PROBING: Mutex<()> = Mutex::new(());

pub fn invalidate_probe_cache(digest: [u8; 32]) {
    PROBED.forget(digest);
    PROBED_USAGE.forget(digest);
}

fn ask(binding: &AdmittedClaudeSdkBinding) -> Option<ProbeReplies> {
    binding.revalidate().ok()?;
    run(
        binding.probe_executable(),
        &binding.effective_launch_environment(),
    )
    .flatten()
}

pub fn models(binding: &AdmittedClaudeSdkBinding) -> Option<Vec<ModelOption>> {
    let digest = binding.binding_digest();
    let known = || {
        PROBED.read(digest, |listing, age| match listing {
            Some(listing) => Some(Some(listing.models.clone())),
            None => (age < RETRY_AFTER).then_some(None),
        })
    };
    known_or_probe(&PROBING, known, || {
        let replies = ask(binding);
        if let Some(snapshot) = replies
            .as_ref()
            .and_then(|(_, _, usage)| usage.as_ref())
            .and_then(super::bridge::parse_usage_snapshot)
        {
            PROBED_USAGE.store(digest, snapshot);
        }
        let listing = replies
            .map(|(reply, settings, _)| Listing {
                models: model_options(&reply),
                settings,
                commands: catalog(&reply),
            })
            .filter(|listing| !listing.models.is_empty());
        let models = listing.as_ref().map(|listing| listing.models.clone());
        PROBED.store(digest, listing);
        models
    })
}

pub fn known_usage(binding: &AdmittedClaudeSdkBinding) -> Option<UsageSnapshot> {
    PROBED_USAGE.read(binding.binding_digest(), |snapshot, age| {
        (age < USAGE_REFRESH_COOLDOWN).then(|| snapshot.clone())
    })
}

pub fn probe_usage_outcome(binding: &AdmittedClaudeSdkBinding) -> UsageProbeOutcome {
    let known = || known_usage(binding).map(UsageProbeOutcome::Limits);
    known_or_probe(&PROBING, known, || {
        let Some((_, _, Some(usage))) = ask(binding) else {
            return UsageProbeOutcome::TransientFailure;
        };
        let outcome = super::bridge::parse_usage_probe_outcome(&usage);
        match &outcome {
            UsageProbeOutcome::Limits(snapshot) => {
                PROBED_USAGE.store(binding.binding_digest(), snapshot.clone());
            }
            UsageProbeOutcome::Unavailable => PROBED_USAGE.clear(),
            UsageProbeOutcome::TransientFailure => {}
        }
        outcome
    })
}

fn listed<T>(
    binding: &AdmittedClaudeSdkBinding,
    read: impl FnOnce(&Listing) -> Option<T>,
) -> Option<T> {
    PROBED.read(binding.binding_digest(), |listing, _| {
        read(listing.as_ref()?)
    })
}

pub fn known_models(binding: &AdmittedClaudeSdkBinding) -> Option<Vec<ModelOption>> {
    listed(binding, |listing| Some(listing.models.clone()))
}

pub fn known_start_mode(binding: &AdmittedClaudeSdkBinding) -> Option<&'static str> {
    listed(binding, |listing| {
        configured_mode(listing.settings.as_ref()?)
    })
}

pub fn known_forbidden_modes(binding: &AdmittedClaudeSdkBinding) -> Vec<SessionAccessMode> {
    let mut forbidden = listed(binding, |listing| {
        listing.settings.as_ref().map(modes_forbidden_by)
    })
    .unwrap_or_default();
    if !allows_full_access(runs_as_root(), &binding.effective_launch_environment()) {
        forbidden.push(SessionAccessMode::FullAccess);
    }
    forbidden
}

pub fn known_commands(binding: &AdmittedClaudeSdkBinding) -> Option<Vec<AvailableCommand>> {
    listed(binding, |listing| Some(listing.commands.clone()))
}

fn catalog(reply: &Value) -> Vec<AvailableCommand> {
    let Ok(commands) = super::bridge::catalog_commands(reply) else {
        return Vec::new();
    };
    place_commands(
        commands.into_iter().take(MAX_COMMANDS).collect(),
        crate::manifest::known_commands(),
        None,
        &|_| false,
    )
}

pub(super) fn modes_forbidden_by(settings: &Value) -> Vec<SessionAccessMode> {
    [
        (
            "/effective/permissions/disableBypassPermissionsMode",
            SessionAccessMode::FullAccess,
        ),
        (
            "/effective/permissions/disableAutoMode",
            SessionAccessMode::Auto,
        ),
        ("/effective/disableAutoMode", SessionAccessMode::Auto),
    ]
    .into_iter()
    .filter(|(setting, _)| {
        settings
            .pointer(setting)
            .is_some_and(|value| value == "disable")
    })
    .map(|(_, mode)| mode)
    .collect()
}

fn configured_mode(settings: &Value) -> Option<&'static str> {
    match settings
        .pointer("/effective/permissions/defaultMode")?
        .as_str()?
    {
        "manual" => Some("default"),
        mode => crate::known_mode(mode),
    }
}

type ProbeReplies = (Value, Option<Value>, Option<Value>);

fn run(executable: &Path, environment: &[(OsString, OsString)]) -> Option<Option<ProbeReplies>> {
    let mut command = Command::new(executable);
    command
        .args(sdk_args(allows_full_access(runs_as_root(), environment)))
        .args(PROBE_ARGS);
    let request = |id: &str, body: Value| json!({"type": "control_request", "request_id": id, "request": body});
    let requests = [
        request(REQUEST_ID, json!({"subtype": "initialize"})),
        request(SETTINGS_ID, json!({"subtype": "get_settings"})),
        request(USAGE_ID, super::bridge::usage_read_request()),
    ];
    let probe = LineProbe {
        environment,
        requests: &requests,
        capacity: 4,
        answer,
    };
    exchange_lines(command, probe, collect)
}

type Answer = (&'static str, Option<Value>);

fn collect(answers: &mpsc::Receiver<Answer>) -> Option<ProbeReplies> {
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let (mut initialized, mut settings, mut usage) = (None, None, None);
    while initialized.is_none() || settings.is_none() || usage.is_none() {
        let until = match initialized {
            Some(_) => deadline.min(Instant::now() + SETTINGS_TIMEOUT),
            None => deadline,
        };
        let Ok((id, reply)) = answers.recv_timeout(until.saturating_duration_since(Instant::now()))
        else {
            break;
        };
        if id == REQUEST_ID {
            initialized = Some(reply?);
        } else if id == SETTINGS_ID {
            settings = Some(reply);
        } else if id == USAGE_ID {
            usage = Some(reply);
        }
    }
    initialized.map(|initialized| (initialized, settings.flatten(), usage.flatten()))
}

fn answer(line: &str) -> Option<(&'static str, Option<Value>)> {
    let value = serde_json::from_str::<Value>(line).ok()?;
    let response = &value["response"];
    if value["type"] != "control_response" {
        return None;
    }
    let id = [REQUEST_ID, SETTINGS_ID, USAGE_ID]
        .into_iter()
        .find(|id| response["request_id"] == *id)?;
    let reply = (response["subtype"] == "success").then(|| response["response"].clone());
    Some((id, reply))
}

pub(crate) fn model_options(reply: &Value) -> Vec<ModelOption> {
    let entries = reply["models"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let models: Vec<ModelOption> = entries
        .iter()
        .take(LIMITS.wire.models_or_config_entries as usize)
        .filter_map(|entry| {
            let id = entry["value"].as_str().filter(|id| !id.is_empty())?;
            let display_name = entry["displayName"].as_str();
            if id == "default"
                || display_name
                    .is_some_and(|name| name.eq_ignore_ascii_case("Default (recommended)"))
            {
                return None;
            }
            Some(ModelOption {
                id: id.into(),
                name: display_name.unwrap_or(id).into(),
                description: entry["description"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .map(Into::into),
                is_default: Some(false),
                context_window: None,
                effort_levels: effort_levels(entry),
            })
        })
        .collect();
    models
        .into_iter()
        .enumerate()
        .map(|(index, model)| ModelOption {
            is_default: Some(index == 0),
            ..model
        })
        .collect()
}

fn effort_levels(entry: &Value) -> Option<Vec<String>> {
    if entry["supportsEffort"].as_bool() != Some(true) {
        return None;
    }
    let levels: Vec<String> = entry["supportedEffortLevels"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .filter(|level| !level.is_empty() && level.len() <= MAX_EFFORT_BYTES)
        .take(MAX_EFFORT_LEVELS)
        .map(Into::into)
        .collect();
    (!levels.is_empty()).then_some(levels)
}

pub fn launch_effort_option(
    model: &ModelOption,
    effort: &str,
) -> Option<sage_acp_protocol::session_config::ConfigOption> {
    let levels = model.effort_levels.as_ref()?;
    if effort != super::config::DEFAULT_EFFORT && !model.lists_effort(effort) {
        return None;
    }
    super::config::effort_option(levels.iter().map(String::as_str), effort).ok()
}
