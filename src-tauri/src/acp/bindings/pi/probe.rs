//! Passive probe of Pi's installed CLI before any session starts: reads
//! `get_state` and `get_available_models` over disposable RPC stdio.

use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::acp::process::graceful_exit;
use sage_core::limits::LIMITS;
use sage_domain::harness::ModelOption;

use super::{
    ModelSummary,
    native_admission::{AdmittedPiBinding, launch_environment},
    translator::payload::{parse_models, parse_state},
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const PROBE_BYTES: u64 = 4 * 1024 * 1024;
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

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn cache_entry(digest: [u8; 32], entry: Probed) {
    let mut cache = lock(&PROBED);
    if let Some((_, existing)) = cache.iter_mut().find(|(key, _)| *key == digest) {
        *existing = entry;
        return;
    }
    if cache.len() >= MAX_CACHED_BINDINGS {
        cache.remove(0);
    }
    cache.push((digest, entry));
}

/// Returns cached or freshly probed models for the admitted Pi installation.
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
    let probed = run(node_path, entrypoint_path, &launch_environment())
        .map(|(state, available)| model_options(state.as_ref(), &available))
        .filter(|list| !list.is_empty());
    cache_entry(
        digest,
        probed
            .clone()
            .map_or_else(|| Probed::Failed(Instant::now()), Probed::Models),
    );
    probed
}

/// Returns only models already cached for this `binding`, without spawning.
pub(crate) fn known_models(binding: &AdmittedPiBinding) -> Option<Vec<ModelOption>> {
    let digest = binding.binding_digest();
    match lock(&PROBED).iter().find(|(key, _)| *key == digest) {
        Some((_, Probed::Models(models))) => Some(models.clone()),
        _ => None,
    }
}

/// Updates the pre-session cache from a live session's `get_available_models`.
pub(in crate::acp::bindings::pi) fn remember_live_models(
    binding_digest: [u8; 32],
    models: &[ModelSummary],
    current_model: Option<&str>,
) {
    let options = build_options(models.iter().cloned(), current_model);
    if options.is_empty() {
        return;
    }
    cache_entry(binding_digest, Probed::Models(options));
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
                effort_levels: None,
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

pub(crate) fn model_options(state: Option<&Value>, available: &Value) -> Vec<ModelOption> {
    let Ok(models) = parse_models(available) else {
        return Vec::new();
    };
    let current = state
        .and_then(|value| parse_state(value).ok())
        .and_then(|snapshot| snapshot.model)
        .and_then(|model| format_model_key(&model));
    build_options(models, current.as_deref())
}

fn profile_directory(environment: &[(OsString, OsString)]) -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    environment
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| PathBuf::from(value))
        .filter(|path| path.is_absolute() && path.is_dir())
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
    let mut command = Command::new(node_path);
    command
        .arg(entrypoint_path)
        .args(PROBE_ARGS)
        .env_clear()
        .envs(environment.iter().cloned())
        .current_dir(profile_directory(environment)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(sage_process::console::CREATION_FLAGS);
    }
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take();
    let mut stdin = child.stdin.take();
    let (sender, receiver) = mpsc::sync_channel(2);
    if let Some(stdout) = stdout {
        thread::spawn(move || {
            let lines = BufReader::new(stdout.take(PROBE_BYTES)).lines();
            for reply in lines.map_while(Result::ok).filter_map(|line| answer(&line)) {
                let _ = sender.try_send(reply);
            }
        });
    }
    let written = stdin.as_mut().is_some_and(|stdin| {
        writeln!(stdin, "{}", json!({"type": "get_state", "id": STATE_ID}))
            .and_then(|()| {
                writeln!(
                    stdin,
                    "{}",
                    json!({"type": "get_available_models", "id": MODELS_ID})
                )
            })
            .and_then(|()| stdin.flush())
            .is_ok()
    });
    let result = written.then(|| collect(&receiver)).flatten();
    thread::spawn(move || {
        let mut child = child;
        drop(stdin);
        graceful_exit::exit_or_kill(&mut child, Instant::now() + graceful_exit::EXIT_GRACE)
    });
    result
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
    use super::*;

    #[test]
    fn maps_pi_available_models_and_marks_active_state_model_default() {
        let state = json!({
            "model": {"provider": "anthropic", "id": "claude-opus-4-8", "name": "Claude Opus 4.8"}
        });
        let available = json!({
            "models": [
                {"provider": "anthropic", "id": "claude-fable-5", "name": "Claude Fable 5", "contextWindow": 1000000},
                {"provider": "anthropic", "id": "claude-opus-4-8", "name": "Claude Opus 4.8", "contextWindow": 1000000},
                {"provider": "openai", "id": "o3", "name": "o3", "contextWindow": 200000}
            ]
        });
        let options = model_options(Some(&state), &available);
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].id, "anthropic:claude-fable-5");
        assert_eq!(options[0].is_default, Some(false));
        assert_eq!(options[1].id, "anthropic:claude-opus-4-8");
        assert_eq!(options[1].name, "Claude Opus 4.8");
        assert_eq!(options[1].description.as_deref(), Some("anthropic"));
        assert_eq!(options[1].context_window, Some(1_000_000));
        assert_eq!(options[1].is_default, Some(true));
        assert_eq!(options[2].id, "openai:o3");
    }

    #[test]
    fn falls_back_to_first_model_when_state_is_absent() {
        let available = json!({
            "models": [
                {"provider": "openai", "id": "gpt-6.2-astra", "name": "GPT-6.2 Astra"},
                {"id": "local-model", "name": "Local Model"}
            ]
        });
        let options = model_options(None, &available);
        assert_eq!(options[0].id, "openai:gpt-6.2-astra");
        assert_eq!(options[0].is_default, Some(true));
        assert_eq!(options[1].id, "local-model");
        assert_eq!(options[1].description, None);
        assert_eq!(options[1].is_default, Some(false));
    }
}
