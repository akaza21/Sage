//! Pure parser for `agy models` tab-separated output, grouping effort suffixes
//! (`-low`, `-medium`, `-high`, `-xhigh`, `-max`) into base `ModelOption`
//! families while keeping unsuffixed slugs verbatim.

use sage_domain::harness::ModelOption;

const MAX_MODEL_LINES: usize = 128;
const MAX_MODEL_FIELD_CHARS: usize = 128;

const EFFORT_SUFFIXES: [(&str, &str); 5] = [
    ("-low", "low"),
    ("-medium", "medium"),
    ("-high", "high"),
    ("-xhigh", "xhigh"),
    ("-max", "max"),
];

pub(crate) fn parse_models_output(bytes: &[u8]) -> Vec<ModelOption> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Vec::new();
    };
    let mut families: Vec<(String, String, Vec<&'static str>)> = Vec::new();
    let mut parsed_rows = 0usize;
    for raw_line in text.lines() {
        if parsed_rows >= MAX_MODEL_LINES {
            break;
        }
        let line = raw_line.trim();
        let Some((raw_id, raw_name)) = line.split_once('\t') else {
            continue;
        };
        let id = raw_id.trim();
        let name = raw_name.trim();
        if !valid_model_id(id) || !valid_display_name(name) {
            continue;
        }
        parsed_rows += 1;
        let (base_id, effort) = split_effort_suffix(id);
        let base_name = effort
            .map(|level| strip_display_effort_suffix(name, level))
            .unwrap_or(name);
        if let Some((_, _, levels)) = families.iter_mut().find(|(id, _, _)| id == base_id) {
            if let Some(level) = effort
                && !levels.contains(&level)
            {
                levels.push(level);
            }
        } else {
            let mut levels = Vec::new();
            if let Some(level) = effort {
                levels.push(level);
            }
            families.push((base_id.to_owned(), base_name.to_owned(), levels));
        }
    }
    families
        .into_iter()
        .enumerate()
        .map(|(index, (id, name, mut levels))| {
            levels.sort_by_key(|level| effort_rank(level));
            ModelOption {
                id,
                name,
                description: None,
                is_default: Some(index == 0),
                context_window: None,
                effort_levels: (!levels.is_empty())
                    .then(|| levels.into_iter().map(str::to_owned).collect()),
            }
        })
        .collect()
}

fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_MODEL_FIELD_CHARS
        && !id.chars().any(|ch| ch.is_control() || ch.is_whitespace())
}

fn valid_display_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_MODEL_FIELD_CHARS
        && !name.chars().any(char::is_control)
}

fn split_effort_suffix(id: &str) -> (&str, Option<&'static str>) {
    for (suffix, level) in EFFORT_SUFFIXES {
        if let Some(base) = id.strip_suffix(suffix)
            && !base.is_empty()
        {
            return (base, Some(level));
        }
    }
    (id, None)
}

fn strip_display_effort_suffix<'a>(name: &'a str, effort: &str) -> &'a str {
    let Some(open) = name.rfind(" (") else {
        return name;
    };
    let suffix = &name[open + 2..];
    let Some(inner) = suffix.strip_suffix(')') else {
        return name;
    };
    if inner.eq_ignore_ascii_case(effort) {
        let base = name[..open].trim_end();
        if !base.is_empty() {
            return base;
        }
    }
    name
}

fn effort_rank(level: &str) -> usize {
    EFFORT_SUFFIXES
        .iter()
        .position(|(_, known)| *known == level)
        .unwrap_or(EFFORT_SUFFIXES.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_AGY_MODELS: &str = "\
Fetching available models...
gemini-4-neon-high\tGemini 4 Neon (High)
gemini-4-neon-xhigh\tGemini 4 Neon (XHigh)
gemini-4-neon-medium\tGemini 4 Neon (Medium)
gemini-4-neon-low\tGemini 4 Neon (Low)
gemini-4-carbon-medium\tGemini 4 Carbon (Medium)
gemini-4-carbon-high\tGemini 4 Carbon (High)
gemini-4-carbon-low\tGemini 4 Carbon (Low)
gemini-pro-orchestrator-neon\tOrchestrator (Neon)
gemini-pro-orchestrator\tOrchestrator (Carbon)
claude-opus-5-5-low\tClaude Opus 5.5 (Low)
claude-opus-5-5-max\tClaude Opus 5.5 (Max)
claude-opus-5-5-high\tClaude Opus 5.5 (High)
";

    #[test]
    fn groups_effort_suffixed_models_canonically_and_keeps_orchestrators_verbatim() {
        let models = parse_models_output(SAMPLE_AGY_MODELS.as_bytes());
        assert_eq!(models.len(), 5);

        assert_eq!(models[0].id, "gemini-4-neon");
        assert_eq!(models[0].name, "Gemini 4 Neon");
        assert_eq!(models[0].is_default, Some(true));
        assert_eq!(models[0].context_window, None);
        assert_eq!(
            models[0].effort_levels.as_deref(),
            Some(&["low".into(), "medium".into(), "high".into(), "xhigh".into()][..])
        );

        assert_eq!(models[1].id, "gemini-4-carbon");
        assert_eq!(models[1].name, "Gemini 4 Carbon");
        assert_eq!(models[1].is_default, Some(false));
        assert_eq!(
            models[1].effort_levels.as_deref(),
            Some(&["low".into(), "medium".into(), "high".into()][..])
        );

        assert_eq!(models[2].id, "gemini-pro-orchestrator-neon");
        assert_eq!(models[2].name, "Orchestrator (Neon)");
        assert_eq!(models[2].effort_levels, None);

        assert_eq!(models[3].id, "gemini-pro-orchestrator");
        assert_eq!(models[3].name, "Orchestrator (Carbon)");
        assert_eq!(models[3].effort_levels, None);

        assert_eq!(models[4].id, "claude-opus-5-5");
        assert_eq!(models[4].name, "Claude Opus 5.5");
        assert_eq!(
            models[4].effort_levels.as_deref(),
            Some(&["low".into(), "high".into(), "max".into()][..])
        );
    }

    #[test]
    fn bounds_parsed_lines_and_drops_malformed_or_control_entries() {
        let mut lines = String::new();
        lines.push_str("bad id\tHas Space\n");
        lines.push_str("\tEmpty Id\n");
        lines.push_str("ctrl-id\tBad\x07Name\n");
        for i in 0..200 {
            lines.push_str(&format!("model-{i}\tModel {i}\n"));
        }
        let models = parse_models_output(lines.as_bytes());
        assert_eq!(models.len(), MAX_MODEL_LINES);
        assert_eq!(models[0].id, "model-0");
        assert_eq!(models[MAX_MODEL_LINES - 1].id, "model-127");
    }
}
