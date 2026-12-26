use std::{
    ffi::OsString,
    path::Path,
    process::Command,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use sage_acp_core::{LineProbe, ProbeCache, exchange_lines, known_or_probe};
use sage_acp_protocol::session_config::{ConfigOption, SessionConfig};
use sage_core::limits::LIMITS;
use sage_domain::harness::ModelOption;

use super::{
    ModelSummary,
    native_admission::AdmittedPiBinding,
    runtime::thinking_select,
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

const MAX_CACHED_BINDINGS: usize = 8;

static PROBED: ProbeCache<Option<Vec<ModelOption>>> = ProbeCache::new(MAX_CACHED_BINDINGS);
static PROBING: Mutex<()> = Mutex::new(());

pub(crate) fn invalidate_models_cache(digest: [u8; 32]) {
    PROBED.forget(digest);
}

pub(crate) fn models(binding: &AdmittedPiBinding) -> Option<Vec<ModelOption>> {
    let digest = binding.binding_digest();
    let known = || {
        PROBED.read(digest, |models, age| {
            (models.is_some() || age < RETRY_AFTER).then(|| models.clone())
        })
    };
    known_or_probe(&PROBING, known, || {
        binding.revalidate().ok()?;
        let (node_path, entrypoint_path) = binding.probe_launch();
        let probed = run(
            node_path,
            entrypoint_path,
            &sage_acp_core::inherited_environment(),
        )
        .map(|(state, available)| model_options(state.as_ref(), &available))
        .filter(|list| !list.is_empty());
        PROBED.store(digest, probed.clone());
        probed
    })
}

pub(crate) fn known_models(binding: &AdmittedPiBinding) -> Option<Vec<ModelOption>> {
    PROBED.read(binding.binding_digest(), |models, _| models.clone())
}

pub(crate) fn remember_live_models(
    binding_digest: [u8; 32],
    models: &[ModelSummary],
    current_model: Option<&str>,
) {
    let options = build_options(models.iter().cloned(), current_model);
    if !options.is_empty() {
        PROBED.store(binding_digest, Some(options));
    }
}

/// Validates and builds the `pi.thinking` launch effort `ConfigOption` for a new Pi session.
pub fn launch_effort_option(model: &ModelOption, effort: &str) -> Option<ConfigOption> {
    let levels = model.effort_levels.as_ref()?;
    if !model.lists_effort(effort) || !super::translator::valid_thinking_level(effort) {
        return None;
    }
    let options = json!({"configOptions": [thinking_select(levels, effort)]});
    let config = SessionConfig::from_wire(&options, true).ok()?;
    config.config_options.as_slice().first().cloned()
}

fn build_options(
    models: impl IntoIterator<Item = ModelSummary>,
    current_model: Option<&str>,
) -> Vec<ModelOption> {
    let mut list: Vec<ModelOption> = models
        .into_iter()
        .take(LIMITS.wire.models_or_config_entries as usize)
        .filter_map(|model| {
            Some(ModelOption {
                id: model.key()?,
                name: model.name,
                description: (!model.provider.is_empty()).then_some(model.provider),
                is_default: Some(false),
                context_window: model.context_window,
                effort_levels: model.effort_levels,
            })
        })
        .collect();
    let chosen = |option: &ModelOption| Some(option.id.as_str()) == current_model;
    let default = list.iter().position(chosen).unwrap_or(0);
    if let Some(option) = list.get_mut(default) {
        option.is_default = Some(true);
    }
    list
}

fn model_options(state: Option<&Value>, available: &Value) -> Vec<ModelOption> {
    let Ok(models) = parse_models(available) else {
        return Vec::new();
    };
    let current = state
        .and_then(|value| parse_state(value).ok())
        .and_then(|snapshot| snapshot.model)
        .and_then(|model| model.key());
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
    let (program, entry_args) =
        sage_core::win32_path::ordinary_invocation(node_path, &[entrypoint_path.into()]);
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
        let model = |reasoning: bool, map: serde_json::Value| {
            json!({"provider": "openai", "id": "o3", "name": "o3",
                "reasoning": reasoning, "thinkingLevelMap": map})
        };
        let low = json!({"off": null, "minimal": null, "low": "low"});
        let options = model_options(
            None,
            &json!({"models": [
                model(false, json!({})),
                model(true, low),
                model(true, json!({"off": null, "max": "max"})),
                model(true, json!({})),
            ]}),
        );
        let levels: Vec<_> = options
            .iter()
            .map(|option| option.effort_levels.as_ref().map(|levels| levels.join(" ")))
            .collect();
        assert_eq!(
            levels,
            [
                None,
                Some("low medium high".into()),
                Some("minimal low medium high max".into()),
                Some("off minimal low medium high".into()),
            ]
        );
        assert!(launch_effort_option(&options[1], "high").is_some());
        assert!(launch_effort_option(&options[1], "xhigh").is_none());
        assert!(launch_effort_option(&options[0], "high").is_none());
    }
}
