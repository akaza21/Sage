use sage_domain::harness::ModelOption;

const MAX_MODEL_LINES: usize = 128;
const MAX_MODEL_FIELD_CHARS: usize = 128;

const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

pub(crate) fn parse_models_output(bytes: &[u8]) -> Vec<ModelOption> {
    let rows = std::str::from_utf8(bytes)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (id, name) = line.trim().split_once('\t')?;
            let (id, name) = (id.trim(), name.trim());
            (valid_field(id) && !id.contains(char::is_whitespace) && valid_field(name))
                .then_some((id, name))
        })
        .take(MAX_MODEL_LINES);
    let mut families: Vec<(&str, &str, Vec<usize>)> = Vec::new();
    for (id, name) in rows {
        let (id, effort) = split_effort(id);
        let at = families
            .iter()
            .position(|(known, ..)| *known == id)
            .unwrap_or_else(|| {
                let name = effort.map_or(name, |effort| without_effort(name, EFFORTS[effort]));
                families.push((id, name, Vec::new()));
                families.len() - 1
            });
        families[at].2.extend(effort);
    }
    families
        .into_iter()
        .enumerate()
        .map(|(index, (id, name, mut efforts))| {
            efforts.sort_unstable();
            efforts.dedup();
            ModelOption {
                id: id.to_owned(),
                name: name.to_owned(),
                description: None,
                is_default: Some(index == 0),
                context_window: None,
                effort_levels: (!efforts.is_empty())
                    .then(|| efforts.iter().map(|&at| EFFORTS[at].to_owned()).collect()),
            }
        })
        .collect()
}

fn valid_field(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_MODEL_FIELD_CHARS
        && !value.contains(char::is_control)
}

fn split_effort(id: &str) -> (&str, Option<usize>) {
    EFFORTS
        .iter()
        .enumerate()
        .find_map(|(at, effort)| {
            let base = id.strip_suffix(effort)?.strip_suffix('-')?;
            (!base.is_empty()).then_some((base, Some(at)))
        })
        .unwrap_or((id, None))
}

fn without_effort<'a>(name: &'a str, effort: &str) -> &'a str {
    name.strip_suffix(')')
        .and_then(|name| name.rsplit_once(" ("))
        .filter(|(base, stated)| stated.eq_ignore_ascii_case(effort) && !base.trim().is_empty())
        .map_or(name, |(base, _)| base.trim_end())
}
