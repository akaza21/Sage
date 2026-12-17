use crate::types::ProcessCategory;

const SCRIPT_RUNTIMES: [&str; 3] = ["node", "bun", "deno"];
const WEBVIEW_MARKERS: [&str; 11] = [
    "msedgewebview2",
    "webkitwebprocess",
    "webkitgpuprocess",
    "webkitnetworkprocess",
    "webview2",
    "chrome",
    "chromium",
    "msedge",
    "brave",
    "google chrome",
    "microsoft edge",
];
const SHELLS: [&str; 11] = [
    "pwsh",
    "powershell",
    "cmd",
    "bash",
    "zsh",
    "sh",
    "fish",
    "nu",
    "wsl",
    "conhost",
    "openconsole",
];
const HARNESS_KEYWORDS: [(&str, &[&str]); 8] = [
    ("claude", &["claude"]),
    ("codex", &["codex"]),
    ("pi", &["pi-coding-agent"]),
    ("opencode", &["opencode"]),
    ("antigravity", &["antigravity"]),
    ("gemini", &["gemini"]),
    ("cursor", &["cursor"]),
    ("grok", &["grok"]),
];

fn stem(name: &str) -> &str {
    name.strip_suffix(".exe").unwrap_or(name)
}

fn keyword_group(text: &str) -> Option<&'static str> {
    HARNESS_KEYWORDS
        .iter()
        .find(|(_, words)| words.iter().any(|word| text.contains(word)))
        .map(|(group, _)| *group)
}

fn webview_category(name: &str, command: &str) -> Option<ProcessCategory> {
    if !WEBVIEW_MARKERS.iter().any(|marker| name.contains(marker)) {
        return None;
    }
    let category = if command.contains("--type=renderer") || name.contains("webkitwebprocess") {
        ProcessCategory::WebviewRenderer
    } else if command.contains("--type=gpu-process") || name.contains("webkitgpuprocess") {
        ProcessCategory::WebviewGpu
    } else if command.contains("--type=utility") || name.contains("webkitnetworkprocess") {
        ProcessCategory::WebviewUtility
    } else {
        ProcessCategory::WebviewMain
    };
    Some(category)
}

fn harness_group(name: &str, command: &str) -> Option<&'static str> {
    if SCRIPT_RUNTIMES.contains(&name) {
        return keyword_group(command);
    }
    if name == "pi" {
        return Some("pi");
    }
    keyword_group(name).or_else(|| keyword_group(stem(command.split_whitespace().next()?)))
}

pub(crate) fn classify_process(
    pid: u32,
    root_pid: u32,
    name: &str,
    command: &str,
    parent_category: Option<ProcessCategory>,
    parent_harness_group: Option<&str>,
) -> (ProcessCategory, Option<String>) {
    if pid == root_pid {
        return (ProcessCategory::App, None);
    }
    let name = name.to_lowercase();
    let command = command.to_lowercase();
    let name = stem(&name);
    if let Some(category) = webview_category(name, &command) {
        return (category, None);
    }
    if matches!(
        parent_category,
        Some(
            ProcessCategory::WebviewMain
                | ProcessCategory::WebviewRenderer
                | ProcessCategory::WebviewGpu
                | ProcessCategory::WebviewUtility
        )
    ) {
        return (ProcessCategory::WebviewUtility, None);
    }
    if let Some(group) = harness_group(name, &command) {
        return (ProcessCategory::Harness, Some(group.to_owned()));
    }
    if let Some(group) = parent_harness_group {
        return (ProcessCategory::AppChild, Some(group.to_owned()));
    }
    if SHELLS.contains(&name) || parent_category == Some(ProcessCategory::Terminal) {
        return (ProcessCategory::Terminal, None);
    }
    (ProcessCategory::AppChild, None)
}

#[cfg(test)]
mod tests;
