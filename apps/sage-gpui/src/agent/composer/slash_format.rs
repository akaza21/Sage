//! Pure cross-harness display title formatting, semantic icon mapping, and submenu
//! chevron classification for the Composer `/` slash-command popover.

use gpui_kit_assets::IconName as AssetIcon;

/// Converts a raw slash command slug (e.g. `"/plan"`, `"a11y-debugging"`, `"foo-bar_baz"`)
/// into a clean UI sans-serif display title while preserving the underlying `/raw_name`
/// for filtering, Tab autocomplete, and execution.
pub(super) fn format_slash_display_title(raw_name: &str) -> String {
    let trimmed = raw_name.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(curated) = curated_display_title(&lower) {
        return curated.to_owned();
    }
    humanize_command_slug(trimmed)
}

fn curated_display_title(lower: &str) -> Option<&'static str> {
    match lower {
        "plan" => Some("Plan mode"),
        "compact" => Some("Compact"),
        "usage" => Some("Usage & billing"),
        "mcp" => Some("MCP"),
        "model" => Some("Model"),
        "models" => Some("Models"),
        "scoped-models" => Some("Scoped models"),
        "effort" => Some("Reasoning effort"),
        "reasoning" => Some("Reasoning"),
        "status" => Some("Status"),
        "clear" => Some("Clear"),
        "clear-draft" => Some("Clear draft"),
        "new" => Some("New chat"),
        "goal" => Some("Goal"),
        "access" => Some("Access permissions"),
        "permissions" => Some("Permissions"),
        "changes" => Some("Changes"),
        "overview" => Some("Overview"),
        "files" => Some("Files"),
        "editor" => Some("Editor"),
        "settings" => Some("Settings"),
        "review" => Some("Review"),
        "fast" => Some("Fast mode"),
        "boost" => Some("Boost"),
        "browser" => Some("Browser"),
        "schedule" => Some("Schedule"),
        "teamwork" => Some("Teamwork"),
        "swarm" => Some("Swarm"),
        "learn" => Some("Learn"),
        "context" => Some("Context"),
        "session" => Some("Session"),
        "reload-plugins" => Some("Reload plugins"),
        "reload-skills" => Some("Reload skills"),
        "grill-me" => Some("Grill me"),
        "a11y-debugging" => Some("A11y debugging"),
        "chrome-devtools" => Some("Chrome DevTools"),
        "pr" => Some("Pull request"),
        _ => None,
    }
}

fn humanize_command_slug(slug: &str) -> String {
    let mut out = String::with_capacity(slug.len());
    for (idx, token) in slug
        .split(|c: char| matches!(c, '-' | '_' | ':' | '/') || c.is_whitespace())
        .filter(|tok| !tok.is_empty())
        .enumerate()
    {
        if idx > 0 {
            out.push(' ');
        }
        let lower = token.to_ascii_lowercase();
        if let Some(special) = special_token(&lower, idx == 0) {
            out.push_str(special);
        } else if idx == 0 {
            let mut chars = lower.chars();
            if let Some(first) = chars.next() {
                for up in first.to_uppercase() {
                    out.push(up);
                }
                out.push_str(chars.as_str());
            }
        } else {
            out.push_str(&lower);
        }
    }
    out
}

fn special_token(lower: &str, is_first: bool) -> Option<&'static str> {
    match lower {
        "mcp" => Some("MCP"),
        "devtools" => Some("DevTools"),
        "a11y" => Some(if is_first { "A11y" } else { "a11y" }),
        "api" => Some("API"),
        "cli" => Some("CLI"),
        "ui" => Some("UI"),
        "ux" => Some("UX"),
        "pr" => Some("PR"),
        "prs" => Some("PRs"),
        "tdd" => Some("TDD"),
        "svg" => Some("SVG"),
        "sql" => Some("SQL"),
        "css" => Some("CSS"),
        "html" => Some("HTML"),
        "json" => Some("JSON"),
        "url" => Some("URL"),
        "llm" => Some("LLM"),
        "ai" => Some("AI"),
        "acp" => Some("ACP"),
        "gpui" => Some("GPUI"),
        "agy" => Some("AGY"),
        "github" => Some("GitHub"),
        "oauth" => Some("OAuth"),
        "ide" => Some("IDE"),
        "sdk" => Some("SDK"),
        _ => None,
    }
}

/// Maps every slash command across all harnesses and Sage built-ins to a distinct,
/// bundled `gpui_kit_assets::IconName` outline icon (never a bare `/` slash).
pub(super) fn slash_semantic_icon(raw_name: &str, description: &str) -> AssetIcon {
    let name = raw_name.trim().trim_start_matches('/').to_ascii_lowercase();
    if let Some(exact) = exact_command_icon(&name) {
        return exact;
    }
    if let Some(by_name) = category_icon_for_text(&name) {
        return by_name;
    }
    let desc = description.to_ascii_lowercase();
    category_icon_for_text(&desc).unwrap_or(AssetIcon::Terminal)
}

fn exact_command_icon(name: &str) -> Option<AssetIcon> {
    match name {
        "plan" => Some(AssetIcon::Lightbulb),
        "goal" => Some(AssetIcon::ListChecks),
        "compact" => Some(AssetIcon::Minimize),
        "clear" | "clear-draft" | "rewind" | "resume" | "reload" | "reload-plugins"
        | "reload-skills" => Some(AssetIcon::RotateCw),
        "new" => Some(AssetIcon::SquarePen),
        "schedule" | "cron" | "timer" | "automation" => Some(AssetIcon::Calendar),
        "browser" | "chrome-devtools" => Some(AssetIcon::Globe),
        "teamwork" | "swarm" => Some(AssetIcon::Network),
        "agents" | "agent" => Some(AssetIcon::Bot),
        "learn" | "teach" | "how" | "why" | "changelog" => Some(AssetIcon::BookOpen),
        "boost" | "fast" => Some(AssetIcon::Sparkles),
        "effort" | "reasoning" | "memory" | "recall" | "reflect" => Some(AssetIcon::Brain),
        "model" | "models" | "scoped-models" => Some(AssetIcon::Cpu),
        "mcp" | "plugin" | "plugins" | "tools" | "hooks" => Some(AssetIcon::Wrench),
        "usage" | "status" | "context" | "session" => Some(AssetIcon::ChartPie),
        "review" | "changes" | "diff" => Some(AssetIcon::FileDiff),
        "pr" => Some(AssetIcon::GitPullRequest),
        "tree" | "branch" => Some(AssetIcon::GitBranch),
        "overview" => Some(AssetIcon::Eye),
        "files" | "editor" | "copy" => Some(AssetIcon::FileText),
        "project" | "import" => Some(AssetIcon::Folder),
        "settings" | "config" | "hotkeys" => Some(AssetIcon::Settings),
        "access" | "permissions" | "trust" | "login" | "logout" => Some(AssetIcon::Shield),
        "grill-me" | "ask" | "help" | "share" => Some(AssetIcon::MessageSquare),
        "a11y-debugging" => Some(AssetIcon::Inspector),
        "search" => Some(AssetIcon::Search),
        "sketch" | "impeccable" => Some(AssetIcon::Palette),
        "voice" => Some(AssetIcon::Mic),
        _ => None,
    }
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn category_icon_for_text(text: &str) -> Option<AssetIcon> {
    if contains_any(text, &["plan", "brainstorm", "idea"]) {
        Some(AssetIcon::Lightbulb)
    } else if contains_any(text, &["todo", "step", "checklist", "goal", "tdd", "eval"]) {
        Some(AssetIcon::ListChecks)
    } else if contains_any(text, &["compact", "compress", "summarize history"]) {
        Some(AssetIcon::Minimize)
    } else if contains_any(
        text,
        &["clear", "reset", "reload", "refresh", "rewind", "resume"],
    ) {
        Some(AssetIcon::RotateCw)
    } else if contains_any(
        text,
        &["schedule", "timer", "cron", "recurring", "automation"],
    ) {
        Some(AssetIcon::Calendar)
    } else if contains_any(text, &["browser", "chrome", "web", "url", "cookie", "http"]) {
        Some(AssetIcon::Globe)
    } else if contains_any(
        text,
        &["teamwork", "swarm", "orchestrat", "multi-agent", "workflow"],
    ) {
        Some(AssetIcon::Network)
    } else if contains_any(text, &["subagent", "agent", "harness"]) {
        Some(AssetIcon::Bot)
    } else if contains_any(
        text,
        &["learn", "skill", "teach", "guide", "docs", "tutorial"],
    ) {
        Some(AssetIcon::BookOpen)
    } else if contains_any(
        text,
        &[
            "debug",
            "a11y",
            "accessibility",
            "troubleshoot",
            "forensic",
            "audit",
            "trace",
        ],
    ) {
        Some(AssetIcon::Inspector)
    } else if contains_any(
        text,
        &[
            "security",
            "permission",
            "access",
            "auth",
            "sandbox",
            "trust",
        ],
    ) {
        Some(AssetIcon::Shield)
    } else if contains_any(
        text,
        &["effort", "reasoning", "thinking", "memory", "recall"],
    ) {
        Some(AssetIcon::Brain)
    } else if contains_any(text, &["boost", "fast", "optimiz", "perf", "polish"]) {
        Some(AssetIcon::Sparkles)
    } else if contains_any(text, &["model", "cpu", "resource", "benchmark"]) {
        Some(AssetIcon::Cpu)
    } else if contains_any(
        text,
        &[
            "mcp",
            "plugin",
            "extension",
            "integrat",
            "migrat",
            "hook",
            "tool",
        ],
    ) {
        Some(AssetIcon::Wrench)
    } else if contains_any(
        text,
        &["usage", "quota", "billing", "cost", "status", "context"],
    ) {
        Some(AssetIcon::ChartPie)
    } else if contains_any(text, &["diff", "review", "changes"]) {
        Some(AssetIcon::FileDiff)
    } else if contains_any(text, &["pull-request", "pull request", "merge", "ship"]) {
        Some(AssetIcon::GitPullRequest)
    } else if contains_any(text, &["branch", "worktree", "git"]) {
        Some(AssetIcon::GitBranch)
    } else if contains_any(text, &["project", "workspace", "folder"]) {
        Some(AssetIcon::Folder)
    } else if contains_any(text, &["setting", "config", "setup", "preference"]) {
        Some(AssetIcon::Settings)
    } else if contains_any(text, &["design", "theme", "sketch", "visual", "ui"]) {
        Some(AssetIcon::Palette)
    } else if contains_any(text, &["voice", "dictat", "speech", "audio"]) {
        Some(AssetIcon::Mic)
    } else if contains_any(text, &["search", "find", "grep", "lookup"]) {
        Some(AssetIcon::Search)
    } else if contains_any(text, &["grill", "interview", "ask", "help", "feedback"]) {
        Some(AssetIcon::MessageSquare)
    } else if contains_any(text, &["file", "editor", "prompt", "page", "doc"]) {
        Some(AssetIcon::FileText)
    } else if contains_any(text, &["overview", "preview", "watch"]) {
        Some(AssetIcon::Eye)
    } else {
        None
    }
}

/// Returns whether a slash command row opens a navigation surface, picker, or submenu
/// and should show a subtle trailing `>` chevron when no inline `<arg>` hint is present.
pub(super) fn slash_shows_chevron(raw_name: &str, is_submenu_control: bool) -> bool {
    if is_submenu_control {
        return true;
    }
    let name = raw_name.trim().trim_start_matches('/').to_ascii_lowercase();
    matches!(
        name.as_str(),
        "settings"
            | "editor"
            | "overview"
            | "changes"
            | "files"
            | "usage"
            | "model"
            | "models"
            | "scoped-models"
            | "effort"
            | "reasoning"
            | "access"
            | "permissions"
            | "mcp"
            | "project"
            | "work-in-a-project"
            | "branch"
    )
}
