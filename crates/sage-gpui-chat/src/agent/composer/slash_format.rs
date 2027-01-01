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
    Some(match lower {
        "plan" => "Plan mode",
        "usage" => "Usage & billing",
        "effort" => "Reasoning effort",
        "new" => "New chat",
        "access" => "Access permissions",
        "fast" => "Fast mode",
        "pr" => "Pull request",
        _ => return None,
    })
}

fn humanize_command_slug(slug: &str) -> String {
    let tokens = slug
        .split(|c: char| matches!(c, '-' | '_' | ':' | '/') || c.is_whitespace())
        .filter(|token| !token.is_empty());
    let words = tokens.enumerate().map(|(at, token)| {
        let lower = token.to_ascii_lowercase();
        if let Some(special) = special_token(&lower, at == 0) {
            return special.to_owned();
        }
        let mut chars = lower.chars();
        match chars.next().filter(|_| at == 0) {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => lower,
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

fn special_token(lower: &str, is_first: bool) -> Option<&'static str> {
    Some(match lower {
        "mcp" => "MCP",
        "devtools" => "DevTools",
        "a11y" => {
            if is_first {
                "A11y"
            } else {
                "a11y"
            }
        }
        "api" => "API",
        "cli" => "CLI",
        "ui" => "UI",
        "ux" => "UX",
        "pr" => "PR",
        "prs" => "PRs",
        "tdd" => "TDD",
        "svg" => "SVG",
        "sql" => "SQL",
        "css" => "CSS",
        "html" => "HTML",
        "json" => "JSON",
        "url" => "URL",
        "llm" => "LLM",
        "ai" => "AI",
        "acp" => "ACP",
        "gpui" => "GPUI",
        "agy" => "AGY",
        "github" => "GitHub",
        "oauth" => "OAuth",
        "ide" => "IDE",
        "sdk" => "SDK",
        _ => return None,
    })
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
    Some(match name {
        "plan" => AssetIcon::Lightbulb,
        "goal" => AssetIcon::ListChecks,
        "compact" => AssetIcon::Minimize,
        "clear" | "clear-draft" | "rewind" | "resume" | "reload" | "reload-plugins"
        | "reload-skills" => AssetIcon::RotateCw,
        "new" => AssetIcon::SquarePen,
        "schedule" | "cron" | "timer" | "automation" => AssetIcon::Calendar,
        "browser" | "chrome-devtools" => AssetIcon::Globe,
        "teamwork" | "swarm" => AssetIcon::Network,
        "agents" | "agent" => AssetIcon::Bot,
        "learn" | "teach" | "how" | "why" | "changelog" => AssetIcon::BookOpen,
        "boost" | "fast" => AssetIcon::Sparkles,
        "effort" | "reasoning" | "memory" | "recall" | "reflect" => AssetIcon::Brain,
        "model" | "models" | "scoped-models" => AssetIcon::Cpu,
        "mcp" | "plugin" | "plugins" | "tools" | "hooks" => AssetIcon::Wrench,
        "usage" | "status" | "context" | "session" => AssetIcon::ChartPie,
        "review" | "changes" | "diff" => AssetIcon::FileDiff,
        "pr" => AssetIcon::GitPullRequest,
        "tree" | "branch" => AssetIcon::GitBranch,
        "overview" => AssetIcon::Eye,
        "files" | "editor" | "copy" => AssetIcon::FileText,
        "project" | "import" => AssetIcon::Folder,
        "settings" | "config" | "hotkeys" => AssetIcon::Settings,
        "access" | "permissions" | "trust" | "login" | "logout" => AssetIcon::Shield,
        "grill-me" | "ask" | "help" | "share" => AssetIcon::MessageSquare,
        "a11y-debugging" => AssetIcon::Inspector,
        "search" => AssetIcon::Search,
        "sketch" | "impeccable" => AssetIcon::Palette,
        "voice" => AssetIcon::Mic,
        _ => return None,
    })
}

/// The first line with a word that the text holds gives the icon.
const ICONS_BY_WORD: [(AssetIcon, &str); 27] = [
    (AssetIcon::Lightbulb, "plan|brainstorm|idea"),
    (AssetIcon::ListChecks, "todo|step|checklist|goal|tdd|eval"),
    (AssetIcon::Minimize, "compact|compress|summarize history"),
    (
        AssetIcon::RotateCw,
        "clear|reset|reload|refresh|rewind|resume",
    ),
    (
        AssetIcon::Calendar,
        "schedule|timer|cron|recurring|automation",
    ),
    (AssetIcon::Globe, "browser|chrome|web|url|cookie|http"),
    (
        AssetIcon::Network,
        "teamwork|swarm|orchestrat|multi-agent|workflow",
    ),
    (AssetIcon::Bot, "subagent|agent|harness"),
    (AssetIcon::BookOpen, "learn|skill|teach|guide|docs|tutorial"),
    (
        AssetIcon::Inspector,
        "debug|a11y|accessibility|troubleshoot|forensic|audit|trace",
    ),
    (
        AssetIcon::Shield,
        "security|permission|access|auth|sandbox|trust",
    ),
    (AssetIcon::Brain, "effort|reasoning|thinking|memory|recall"),
    (AssetIcon::Sparkles, "boost|fast|optimiz|perf|polish"),
    (AssetIcon::Cpu, "model|cpu|resource|benchmark"),
    (
        AssetIcon::Wrench,
        "mcp|plugin|extension|integrat|migrat|hook|tool",
    ),
    (
        AssetIcon::ChartPie,
        "usage|quota|billing|cost|status|context",
    ),
    (AssetIcon::FileDiff, "diff|review|changes"),
    (
        AssetIcon::GitPullRequest,
        "pull-request|pull request|merge|ship",
    ),
    (AssetIcon::GitBranch, "branch|worktree|git"),
    (AssetIcon::Folder, "project|workspace|folder"),
    (AssetIcon::Settings, "setting|config|setup|preference"),
    (AssetIcon::Palette, "design|theme|sketch|visual|ui"),
    (AssetIcon::Mic, "voice|dictat|speech|audio"),
    (AssetIcon::Search, "search|find|grep|lookup"),
    (
        AssetIcon::MessageSquare,
        "grill|interview|ask|help|feedback",
    ),
    (AssetIcon::FileText, "file|editor|prompt|page|doc"),
    (AssetIcon::Eye, "overview|preview|watch"),
];

fn category_icon_for_text(text: &str) -> Option<AssetIcon> {
    let holds_one = |words: &str| words.split('|').any(|word| text.contains(word));
    let mut icons = ICONS_BY_WORD.iter();
    let (icon, _) = icons.find(|(_, words)| holds_one(words))?;
    Some(*icon)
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
