use sage_core::sync::lock;
use std::{
    ffi::OsString,
    path::Path,
    process::Command,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use sage_acp_core::{LineProbe, cache_entry, exchange_lines};
use sage_core::limits::LIMITS;
use sage_domain::harness::ModelOption;

use super::{
    ModelSummary,
    native_admission::AdmittedPiBinding,
    translator::payload::{parse_models, parse_state},
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const RETRY_AFTER: Duration = Duration::from_secs(10);
const STATE_ID: &str = "sage-pi-probe-state";
const MODELS_ID: &str = "sage-pi-probe-models";

const PROBE_ARGS: [&str; 10] = [
    "--mode",
    "rpc",
    "--no-session",
    "--no-tools",
    "--no-extensions",
    "--no-mcp",
    "--no-skills",
    "--no-prompt-templates",
    "--no-context-files",
    "--no-themes",
];

enum Probed {
    Models(Vec<ModelOption>),
    Failed(Instant),
}

const MAX_CACHED_BINDINGS: usize = 8;

static PROBED: Mutex<Vec<([u8; 32], Probed)>> = Mutex::new(Vec::new());
static PROBING: Mutex<()> = Mutex::new(());

pub(crate) fn invalidate_models_cache(digest: [u8; 32]) {
    lock(&PROBED).retain(|(key, _)| *key != digest);
}

pub(crate) fn models(binding: &AdmittedPiBinding) -> Option<Vec<ModelOption>> {
    let digest = binding.binding_digest();
    let ready = || match lock(&PROBED).iter().find(|(key, _)| *key == digest) {
        Some((_, Probed::Models(models))) => Some(Some(models.clone())),
        Some((_, Probed::Failed(at))) if at.elapsed() < RETRY_AFTER => Some(None),
        _ => None,
    };
    if let Some(known) = ready() {
        return known;
    }
    let _probing = lock(&PROBING);
    if let Some(known) = ready() {
        return known;
    }
    if binding.revalidate().is_err() {
        return None;
    }
    let (node_path, entrypoint_path) = binding.probe_launch();
    let probed = run(
        node_path,
        entrypoint_path,
        &sage_acp_core::inherited_environment(),
    )
    .map(|(state, available)| model_options(state.as_ref(), &available))
    .filter(|list| !list.is_empty());
    cache_entry(
        &PROBED,
        MAX_CACHED_BINDINGS,
        digest,
        probed
            .clone()
            .map_or_else(|| Probed::Failed(Instant::now()), Probed::Models),
    );
    probed
}

pub(crate) fn known_models(binding: &AdmittedPiBinding) -> Option<Vec<ModelOption>> {
    let digest = binding.binding_digest();
    match lock(&PROBED).iter().find(|(key, _)| *key == digest) {
        Some((_, Probed::Models(models))) => Some(models.clone()),
        _ => None,
    }
}

pub(crate) fn remember_live_models(
    binding_digest: [u8; 32],
    models: &[ModelSummary],
    current_model: Option<&str>,
) {
    let options = build_options(models.iter().cloned(), current_model);
    if options.is_empty() {
        return;
    }
    cache_entry(
        &PROBED,
        MAX_CACHED_BINDINGS,
        binding_digest,
        Probed::Models(options),
    );
}

/// Validates and builds the `pi.thinking` launch effort `ConfigOption` for a new Pi session.
pub fn launch_effort_option(
    model: &ModelOption,
    effort: &str,
) -> Option<sage_acp_protocol::session_config::ConfigOption> {
    let levels = model.effort_levels.as_ref()?;
    if !model.lists_effort(effort) || !super::translator::valid_thinking_level(effort) {
        return None;
    }
    let options: Vec<Value> = levels
        .iter()
        .map(|level| json!({ "value": level, "name": level }))
        .collect();
    let cfg = sage_acp_protocol::session_config::SessionConfig::from_wire(
        &json!({
            "configOptions": [{
                "id": "pi.thinking",
                "name": "Thinking",
                "category": "effort",
                "type": "select",
                "currentValue": effort,
                "options": options
            }]
        }),
        true,
    )
    .ok()?;
    cfg.config_options.as_slice().first().cloned()
}

fn format_model_key(model: &ModelSummary) -> Option<String> {
    let key = if model.provider.is_empty() {
        model.id.clone()
    } else {
        format!("{}:{}", model.provider, model.id)
    };
    (!key.is_empty() && key.len() <= 512).then_some(key)
}

fn build_options(
    models: impl IntoIterator<Item = ModelSummary>,
    current_model: Option<&str>,
) -> Vec<ModelOption> {
    let list: Vec<ModelOption> = models
        .into_iter()
        .take(LIMITS.wire.models_or_config_entries as usize)
        .filter_map(|model| {
            let id = format_model_key(&model)?;
            Some(ModelOption {
                id,
                name: model.name,
                description: (!model.provider.is_empty()).then_some(model.provider),
                is_default: Some(false),
                context_window: model.context_window,
                effort_levels: model.effort_levels,
            })
        })
        .collect();
    if list.is_empty() {
        return list;
    }
    let default = current_model
        .and_then(|current| list.iter().position(|option| option.id == current))
        .unwrap_or(0);
    list.into_iter()
        .enumerate()
        .map(|(index, option)| ModelOption {
            is_default: Some(index == default),
            ..option
        })
        .collect()
}

fn model_options(state: Option<&Value>, available: &Value) -> Vec<ModelOption> {
    let Ok(models) = parse_models(available) else {
        return Vec::new();
    };
    let current = state
        .and_then(|value| parse_state(value).ok())
        .and_then(|snapshot| snapshot.model)
        .and_then(|model| format_model_key(&model));
    build_options(models, current.as_deref())
}

fn answer(line: &str) -> Option<(&'static str, Value)> {
    let value = serde_json::from_str::<Value>(line).ok()?;
    if value["type"] != "response" || value["success"] != Value::Bool(true) {
        return None;
    }
    let id = [STATE_ID, MODELS_ID]
        .into_iter()
        .find(|expected| value["id"] == *expected)?;
    Some((id, value["data"].clone()))
}

fn run(
    node_path: &Path,
    entrypoint_path: &Path,
    environment: &[(OsString, OsString)],
) -> Option<(Option<Value>, Value)> {
    let entry_arg = entrypoint_path.as_os_str().to_os_string();
    let (program, entry_args) =
        sage_core::win32_path::ordinary_invocation(node_path, std::slice::from_ref(&entry_arg));
    let mut command = Command::new(&program);
    command.args(&entry_args).args(PROBE_ARGS);
    let requests = [
        json!({"type": "get_state", "id": STATE_ID}),
        json!({"type": "get_available_models", "id": MODELS_ID}),
    ];
    let probe = LineProbe {
        environment,
        requests: &requests,
        capacity: 2,
        answer,
    };
    exchange_lines(command, probe, collect).flatten()
}

fn collect(answers: &mpsc::Receiver<(&'static str, Value)>) -> Option<(Option<Value>, Value)> {
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let (mut state, mut models) = (None, None);
    while state.is_none() || models.is_none() {
        let Ok((id, data)) =
            answers.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        else {
            break;
        };
        if id == STATE_ID {
            state = Some(data);
        } else {
            models = Some(data);
        }
    }
    models.map(|available| (state, available))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{launch_effort_option, model_options};

    #[test]
    fn per_model_thinking_levels_follow_reasoning_and_thinking_level_map() {
        let available = json!({
            "models": [
                { "provider": "openai", "id": "gpt-4o", "name": "GPT-4o", "reasoning": false },
                {
                    "provider": "openai",
                    "id": "o3",
                    "name": "o3",
                    "reasoning": true,
                    "thinkingLevelMap": { "off": null, "minimal": null, "low": "low", "medium": "medium", "high": "high" }
                },
                {
                    "provider": "anthropic",
                    "id": "claude-sonnet-5-5",
                    "name": "Claude Sonnet 5.5",
                    "reasoning": true,
                    "thinkingLevelMap": { "off": null, "max": "max" }
                },
                {
                    "provider": "openai",
                    "id": "gpt-5",
                    "name": "GPT-5",
                    "reasoning": true
                }
            ]
        });
        let options = model_options(None, &available);
        assert_eq!(options.len(), 4);
        assert_eq!(options[0].effort_levels, None);
        assert_eq!(
            options[1].effort_levels.as_deref(),
            Some(&["low".into(), "medium".into(), "high".into()][..])
        );
        assert_eq!(
            options[2].effort_levels.as_deref(),
            Some(
                &[
                    "minimal".into(),
                    "low".into(),
                    "medium".into(),
                    "high".into(),
                    "max".into()
                ][..]
            )
        );
        assert_eq!(
            options[3].effort_levels.as_deref(),
            Some(
                &[
                    "off".into(),
                    "minimal".into(),
                    "low".into(),
                    "medium".into(),
                    "high".into()
                ][..]
            )
        );
        assert!(launch_effort_option(&options[1], "high").is_some());
        assert!(launch_effort_option(&options[1], "xhigh").is_none());
        assert!(launch_effort_option(&options[0], "high").is_none());
    }
}
