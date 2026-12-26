use super::HarnessExecutable;
use super::version_probe::StreamOutput;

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
        && let Some((date, build)) = version.split_once('-')
        && let Some([year, month, day]) = version_numbers::<u32>(date)
        && (1..=64).contains(&build.len())
        && build.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Some(format!("{year}.{month}.{day}"));
    }
    is_semver_with_optional_prerelease(version).then(|| version.to_owned())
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

fn is_semver_with_optional_prerelease(value: &str) -> bool {
    let (base, suffix) = value.split_once('-').unwrap_or((value, "0"));
    (1..=64).contains(&suffix.len())
        && suffix
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        && version_numbers::<u32>(base).is_some()
        && !base
            .split('.')
            .any(|part| part.len() > 1 && part.starts_with('0'))
}

pub(crate) fn version_numbers<T: std::str::FromStr>(value: &str) -> Option<[T; 3]> {
    let mut parts = value.split('.').map(|part| {
        let plain = part.len() <= 10 && part.bytes().all(|byte| byte.is_ascii_digit());
        plain.then(|| part.parse().ok()).flatten()
    });
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}
