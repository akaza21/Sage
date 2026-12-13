use super::version_probe::StreamOutput;
use super::{HarnessExecutable, HarnessVersion};

const MAX_VERSION_SCAN_LINES: usize = 16;
const MAX_VERSION_LINE_BYTES: usize = 256;

pub(crate) fn parse_harness_display_version(
    harness: HarnessExecutable,
    output: &StreamOutput,
) -> Option<String> {
    let text = std::str::from_utf8(&output.bytes).ok()?;
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(MAX_VERSION_SCAN_LINES)
        .find_map(|line| parse_harness_version_line(harness, line))
}

fn parse_harness_version_line(harness: HarnessExecutable, line: &str) -> Option<String> {
    if line.is_empty() || line.len() > MAX_VERSION_LINE_BYTES {
        return None;
    }
    let version = match harness {
        HarnessExecutable::Antigravity => strip_prefix_ascii_ci(line, "agy ")
            .or_else(|| strip_prefix_ascii_ci(line, "antigravity "))
            .unwrap_or(line),
        HarnessExecutable::Codex => strip_prefix_ascii_ci(line, "codex-cli ")?,
        HarnessExecutable::Claude => strip_suffix_ascii_ci(line, " (Claude Code)")?,
        HarnessExecutable::Pi | HarnessExecutable::Gemini | HarnessExecutable::OpenCode => line,
        HarnessExecutable::OhMyPi => strip_prefix_ascii_ci(line, "omp ")?,
        HarnessExecutable::CursorAgent => line,
    }
    .trim();
    if harness == HarnessExecutable::CursorAgent
        && let Some(date_build) = parse_date_build(version)
    {
        return Some(date_build.to_string());
    }
    parse_semver_with_optional_prerelease(version)
}

fn strip_prefix_ascii_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

fn strip_suffix_ascii_ci<'a>(value: &'a str, suffix: &str) -> Option<&'a str> {
    let split = value.len().checked_sub(suffix.len())?;
    let tail = value.get(split..)?;
    tail.eq_ignore_ascii_case(suffix).then(|| &value[..split])
}

fn parse_semver_with_optional_prerelease(value: &str) -> Option<String> {
    if let Some((base, suffix)) = value.split_once('-') {
        let parsed = parse_version(base)?;
        if !suffix.is_empty()
            && suffix.len() <= 64
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
        {
            return Some(format!("{parsed}-{suffix}"));
        }
        return None;
    }
    parse_version(value).map(|version| version.to_string())
}

fn parse_date_build(value: &str) -> Option<HarnessVersion> {
    let (date, build) = value.split_once('-')?;
    if build.is_empty() || build.len() > 64 || !build.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut components = date.split('.');
    let major = parse_numeric(components.next()?)?;
    let minor = parse_numeric(components.next()?)?;
    let patch = parse_numeric(components.next()?)?;
    components.next().is_none().then_some(HarnessVersion {
        major,
        minor,
        patch,
    })
}

fn parse_version(value: &str) -> Option<HarnessVersion> {
    let mut components = value.split('.');
    let major = parse_component(components.next()?)?;
    let minor = parse_component(components.next()?)?;
    let patch = parse_component(components.next()?)?;
    components.next().is_none().then_some(HarnessVersion {
        major,
        minor,
        patch,
    })
}

fn parse_component(component: &str) -> Option<u32> {
    (component == "0" || !component.starts_with('0'))
        .then(|| parse_numeric(component))
        .flatten()
}

fn parse_numeric(component: &str) -> Option<u32> {
    (!component.is_empty()
        && component.len() <= 10
        && component.bytes().all(|byte| byte.is_ascii_digit()))
    .then(|| component.parse().ok())
    .flatten()
}
