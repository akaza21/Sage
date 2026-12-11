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
