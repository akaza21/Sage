use std::{
    ffi::OsString,
    path::Path,
    process::Command,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::admission::{AdmittedClaudeSdkBinding, SDK_ARGS};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::usage::{UsageProbeOutcome, UsageSnapshot};
use sage_core::limits::LIMITS;
use sage_domain::harness::ModelOption;

use sage_acp_core::MAX_COMMANDS;
use sage_acp_core::{AvailableCommand, LineProbe, exchange_lines, lock, place_commands};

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

enum Probed {
    Models(Vec<ModelOption>, Option<Value>, Vec<AvailableCommand>),
    Failed(Instant, bool),
}

static PROBED: Mutex<Option<([u8; 32], Probed)>> = Mutex::new(None);
static PROBED_USAGE: Mutex<Option<([u8; 32], Instant, UsageSnapshot)>> = Mutex::new(None);
static PROBING: Mutex<()> = Mutex::new(());

pub fn invalidate_probe_cache(digest: [u8; 32]) {
    let mut probed = lock(&PROBED);
    if probed.as_ref().is_some_and(|(key, _)| *key == digest) {
        *probed = None;
    }
    let mut usage = lock(&PROBED_USAGE);
    if usage.as_ref().is_some_and(|(key, ..)| *key == digest) {
        *usage = None;
    }
}

pub fn models(binding: &AdmittedClaudeSdkBinding) -> Option<Vec<ModelOption>> {
    let digest = binding.binding_digest();
    let ready = || match lock(&PROBED).as_ref() {
        Some((key, Probed::Models(models, ..))) if *key == digest => Some(Some(models.clone())),
        Some((key, Probed::Failed(at, _))) if *key == digest && at.elapsed() < RETRY_AFTER => {
            Some(None)
        }
        _ => None,
    };
    if let Some(known) = ready() {
        return known;
    }
    let _probing = lock(&PROBING);
    if let Some(known) = ready() {
        return known;
    }
    let started = binding
        .revalidate()
        .ok()
        .and(binding.probe_executable())
        .and_then(|executable| run(executable, &binding.effective_launch_environment()));
    let unanswered = matches!(started, Some(None));
    let raw = started.flatten();
    if let Some(snapshot) = raw
        .as_ref()
        .and_then(|(_, _, usage)| usage.as_ref())
        .and_then(super::bridge::parse_usage_snapshot)
    {
        *lock(&PROBED_USAGE) = Some((digest, Instant::now(), snapshot));
    }
    let probed = raw
        .map(|(reply, settings, _)| (model_options(&reply), settings, catalog(&reply)))
        .filter(|(models, ..)| !models.is_empty());
    *lock(&PROBED) = Some((
        digest,
        probed.clone().map_or_else(
            || Probed::Failed(Instant::now(), unanswered),
            |(models, settings, commands)| Probed::Models(models, settings, commands),
        ),
    ));
    probed.map(|(models, ..)| models)
}

pub fn known_usage(binding: &AdmittedClaudeSdkBinding) -> Option<UsageSnapshot> {
    match lock(&PROBED_USAGE).as_ref() {
        Some((key, at, snapshot))
            if *key == binding.binding_digest() && at.elapsed() < USAGE_REFRESH_COOLDOWN =>
        {
            Some(snapshot.clone())
        }
        _ => None,
    }
}

pub fn probe_usage(binding: &AdmittedClaudeSdkBinding) -> Option<UsageSnapshot> {
    match probe_usage_outcome(binding) {
        UsageProbeOutcome::Limits(snapshot) => Some(snapshot),
        UsageProbeOutcome::Unavailable | UsageProbeOutcome::TransientFailure => None,
    }
}

pub fn probe_usage_outcome(binding: &AdmittedClaudeSdkBinding) -> UsageProbeOutcome {
    let digest = binding.binding_digest();
    let fresh = || match lock(&PROBED_USAGE).as_ref() {
        Some((key, at, snapshot)) if *key == digest && at.elapsed() < USAGE_REFRESH_COOLDOWN => {
            Some(snapshot.clone())
        }
        _ => None,
    };
    if let Some(snapshot) = fresh() {
        return UsageProbeOutcome::Limits(snapshot);
    }
    let _probing = lock(&PROBING);
    if let Some(snapshot) = fresh() {
        return UsageProbeOutcome::Limits(snapshot);
    }
    let reply = binding
        .revalidate()
        .ok()
        .and(binding.probe_executable())
        .and_then(|executable| run(executable, &binding.effective_launch_environment()))
        .flatten();
    let Some(usage_val) = reply.as_ref().and_then(|(_, _, usage)| usage.as_ref()) else {
        return UsageProbeOutcome::TransientFailure;
    };
    let outcome = super::bridge::parse_usage_probe_outcome(usage_val);
    match &outcome {
        UsageProbeOutcome::Limits(snapshot) => {
            *lock(&PROBED_USAGE) = Some((digest, Instant::now(), snapshot.clone()));
        }
        UsageProbeOutcome::Unavailable => {
            *lock(&PROBED_USAGE) = None;
        }
        UsageProbeOutcome::TransientFailure => {}
    }
    outcome
}

pub fn known_models(binding: &AdmittedClaudeSdkBinding) -> Option<Vec<ModelOption>> {
    match lock(&PROBED).as_ref() {
        Some((key, Probed::Models(models, ..))) if *key == binding.binding_digest() => {
            Some(models.clone())
        }
        _ => None,
    }
}

pub fn listing_failed(binding: &AdmittedClaudeSdkBinding) -> bool {
    matches!(
        lock(&PROBED).as_ref(),
        Some((key, Probed::Failed(_, true))) if *key == binding.binding_digest()
    )
}

pub fn known_start_mode(binding: &AdmittedClaudeSdkBinding) -> Option<&'static str> {
    with_known_settings(binding, configured_mode)
}

pub fn known_forbidden_modes(binding: &AdmittedClaudeSdkBinding) -> Vec<SessionAccessMode> {
    with_known_settings(binding, |settings| Some(modes_forbidden_by(settings))).unwrap_or_default()
}

fn with_known_settings<T>(
    binding: &AdmittedClaudeSdkBinding,
    read: impl FnOnce(&Value) -> Option<T>,
) -> Option<T> {
    match lock(&PROBED).as_ref() {
        Some((key, Probed::Models(_, settings, _))) if *key == binding.binding_digest() => {
            settings.as_ref().and_then(read)
        }
        _ => None,
    }
}

pub fn known_commands(binding: &AdmittedClaudeSdkBinding) -> Option<Vec<AvailableCommand>> {
    match lock(&PROBED).as_ref() {
        Some((key, Probed::Models(_, _, commands))) if *key == binding.binding_digest() => {
            Some(commands.clone())
        }
        _ => None,
    }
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
    command.args(SDK_ARGS).args(PROBE_ARGS);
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
