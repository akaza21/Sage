use crate::types::{BrowserProcessRole, ProcessCategory};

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

fn utility_sub_type(command: &str) -> Option<&str> {
    let marker = "--utility-sub-type=";
    let start = command.find(marker)? + marker.len();
    let rest = &command[start..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    Some(&rest[..end])
}

fn webview_category(name: &str, command: &str) -> Option<ProcessCategory> {
    if !WEBVIEW_MARKERS.iter().any(|marker| name.contains(marker)) {
        return None;
    }
    let category = if command.contains("--type=renderer") || name.contains("webkitwebprocess") {
        ProcessCategory::WebviewRenderer
    } else if command.contains("--type=gpu-process") || name.contains("webkitgpuprocess") {
        ProcessCategory::WebviewGpu
    } else if command.contains("--type=utility")
        || command.contains("--type=crashpad-handler")
        || command.contains("--type=zygote")
        || name.contains("webkitnetworkprocess")
    {
        ProcessCategory::WebviewUtility
    } else {
        ProcessCategory::WebviewMain
    };
    Some(category)
}

/// Classifies a browser/webview process into a human-readable role from its full command line.
pub fn classify_browser_role(
    category: ProcessCategory,
    name: &str,
    full_command: &str,
) -> Option<BrowserProcessRole> {
    if !category.is_browser() {
        return None;
    }
    let name = name.to_lowercase();
    let command = full_command.to_lowercase();
    let role = if command.contains("--type=renderer") || name.contains("webkitwebprocess") {
        BrowserProcessRole::PageRenderer
    } else if command.contains("--type=gpu-process") || name.contains("webkitgpuprocess") {
        BrowserProcessRole::Gpu
    } else if command.contains("--type=utility")
        || command.contains("--utility-sub-type=")
        || name.contains("webkitnetworkprocess")
    {
        match utility_sub_type(&command) {
            Some(sub) if sub.contains("network") => BrowserProcessRole::Network,
            Some(sub) if sub.contains("storage") => BrowserProcessRole::Storage,
            Some(sub) if sub.contains("audio") => BrowserProcessRole::Audio,
            Some(sub) if sub.contains("video_capture") || sub.contains("videocapture") => {
                BrowserProcessRole::VideoCapture
            }
            Some(_) => BrowserProcessRole::Utility,
            None if name.contains("webkitnetworkprocess") => BrowserProcessRole::Network,
            None => BrowserProcessRole::Utility,
        }
    } else if command.contains("--type=crashpad-handler")
        || name.contains("crashpad")
        || command
            .split_whitespace()
            .next()
            .is_some_and(|exe| exe.contains("crashpad"))
    {
        BrowserProcessRole::CrashHandler
    } else if command.contains("--type=zygote") {
        BrowserProcessRole::Zygote
    } else {
        match category {
            ProcessCategory::WebviewMain => BrowserProcessRole::Browser,
            ProcessCategory::WebviewRenderer => BrowserProcessRole::PageRenderer,
            ProcessCategory::WebviewGpu => BrowserProcessRole::Gpu,
            ProcessCategory::WebviewUtility => BrowserProcessRole::Utility,
            _ => return None,
        }
    };
    Some(role)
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
    if parent_category.is_some_and(ProcessCategory::is_browser) {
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
