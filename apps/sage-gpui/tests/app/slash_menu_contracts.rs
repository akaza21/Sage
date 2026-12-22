//! Black-box contract tests for the Composer `/` slash-command popover presentation and ranking.
//!
//! Contracts locked in:
//! 1. Cross-harness display titles format curated commands across Claude, Codex, Pi, Antigravity,
//!    and Sage built-ins into clean sans-serif titles with consistent kebab/snake/acronym fallback.
//! 2. Semantic icon mapping covers every command category with bundled outline icons and never
//!    falls back to the bare `/` slash icon.
//! 3. `ranked_slash_entries` matches both raw `/slug` queries and friendly display titles while
//!    preserving the raw command slug on every returned entry.

#[path = "../../src/agent/composer/slash_format.rs"]
mod slash_format;

use gpui::AssetSource as _;
use gpui_kit_assets::{Assets, IconName as AssetIcon};
use sage_gpui::agent::ranked_slash_entries;
use sage_gpui::runtime::SlashCommandEntry;

use self::slash_format::{format_slash_display_title, slash_semantic_icon, slash_shows_chevron};

const SAGE_EXTRA_ICON_PATHS: &[&str] = &[
    "icons/archive.svg",
    "icons/bot.svg",
    "icons/brain.svg",
    "icons/circle-alert.svg",
    "icons/columns-2.svg",
    "icons/cpu.svg",
    "icons/eye.svg",
    "icons/file-diff.svg",
    "icons/file-text.svg",
    "icons/folder.svg",
    "icons/folder-open.svg",
    "icons/folder-plus.svg",
    "icons/git-branch.svg",
    "icons/git-pull-request.svg",
    "icons/globe.svg",
    "icons/hand.svg",
    "icons/house.svg",
    "icons/images.svg",
    "icons/laptop.svg",
    "icons/layers.svg",
    "icons/layout-grid.svg",
    "icons/lightbulb.svg",
    "icons/list-checks.svg",
    "icons/list-tree.svg",
    "icons/lock.svg",
    "icons/message-square.svg",
    "icons/mic.svg",
    "icons/pencil.svg",
    "icons/pin.svg",
    "icons/pin-off.svg",
    "icons/refresh-cw.svg",
    "icons/rotate-cw.svg",
    "icons/search.svg",
    "icons/settings.svg",
    "icons/shield.svg",
    "icons/shield-alert.svg",
    "icons/shield-check.svg",
    "icons/sparkles.svg",
    "icons/square-pen.svg",
    "icons/terminal.svg",
    "icons/wrench.svg",
];

fn entry(name: &str, desc: &str, is_sage_builtin: bool) -> SlashCommandEntry {
    SlashCommandEntry {
        name: name.to_owned(),
        description: desc.to_owned(),
        hint: None,
        source_label: None,
        is_sage_builtin,
        is_action: false,
        native_control: None,
    }
}

#[test]
fn slash_display_titles_and_icons_cover_all_harnesses_without_bare_slash() {
    let title_cases = [
        // Claude / Codex / Pi / Antigravity / Sage curated titles
        ("/plan", "Plan mode"),
        ("/compact", "Compact"),
        ("/usage", "Usage & billing"),
        ("/mcp", "MCP"),
        ("/model", "Model"),
        ("/status", "Status"),
        ("/clear", "Clear"),
        ("/clear-draft", "Clear draft"),
        ("/new", "New chat"),
        ("/grill-me", "Grill me"),
        ("/a11y-debugging", "A11y debugging"),
        ("/chrome-devtools", "Chrome DevTools"),
        ("reload-plugins", "Reload plugins"),
        ("scoped-models", "Scoped models"),
        // Generic kebab/snake/acronym fallback
        ("foo-bar_baz", "Foo bar baz"),
        ("/mcp-app-development", "MCP app development"),
        ("pr-review", "PR review"),
        ("", ""),
    ];
    for (raw, expected) in title_cases {
        assert_eq!(
            format_slash_display_title(raw),
            expected,
            "unexpected display title for {raw:?}"
        );
    }

    let icon_cases = [
        (
            "/plan",
            "Plan carefully before executing a task.",
            AssetIcon::Lightbulb,
        ),
        (
            "/compact",
            "Compact the conversation now.",
            AssetIcon::Minimize,
        ),
        (
            "/schedule",
            "Run an instruction on a recurring schedule.",
            AssetIcon::Calendar,
        ),
        (
            "/browser",
            "Invoke a browser agent for web tasks.",
            AssetIcon::Globe,
        ),
        ("/teamwork", "Invoke a team of agents.", AssetIcon::Network),
        (
            "/learn",
            "Capture reusable skills or rules.",
            AssetIcon::BookOpen,
        ),
        (
            "/boost",
            "Invoke the Boost orchestrator.",
            AssetIcon::Sparkles,
        ),
        (
            "/a11y-debugging",
            "Accessibility debugging and auditing.",
            AssetIcon::Inspector,
        ),
        (
            "/grill-me",
            "Interview me to align on a plan.",
            AssetIcon::MessageSquare,
        ),
        ("/model", "Choose harness model.", AssetIcon::Cpu),
        ("/effort", "Choose thinking effort.", AssetIcon::Brain),
        ("/mcp", "Show MCP server status.", AssetIcon::Wrench),
        (
            "/usage",
            "Refresh provider usage and quota.",
            AssetIcon::ChartPie,
        ),
        ("/review", "Review diff changes.", AssetIcon::FileDiff),
        ("/goal", "Set a long-running goal.", AssetIcon::ListChecks),
        ("/access", "Choose access permissions.", AssetIcon::Shield),
        ("/settings", "Open Settings.", AssetIcon::Settings),
        (
            "/totally-custom-xyz",
            "Runs a bespoke command.",
            AssetIcon::Terminal,
        ),
    ];
    for (raw, desc, expected) in icon_cases {
        let icon = slash_semantic_icon(raw, desc);
        assert_ne!(
            icon.path(),
            AssetIcon::Slash.path(),
            "{raw} must never use bare slash icon"
        );
        assert_eq!(icon.path(), expected.path(), "unexpected icon for {raw}");
        let path = icon.path();
        let bundled = SAGE_EXTRA_ICON_PATHS.contains(&path.as_ref())
            || Assets.load(path.as_ref()).ok().flatten().is_some();
        assert!(bundled, "icon {path} for {raw} must exist in SageAssets");
    }

    assert!(slash_shows_chevron("/settings", false));
    assert!(slash_shows_chevron("/model", true));
    assert!(!slash_shows_chevron("/compact", false));
    assert!(!slash_shows_chevron("/grill-me", false));
}

#[test]
fn ranked_slash_entries_matches_raw_slug_and_friendly_title_preserving_raw_name() {
    let cmds = vec![
        entry(
            "a11y-debugging",
            "Chrome DevTools MCP accessibility audit.",
            false,
        ),
        entry("grill-me", "Interview me to align on a plan.", false),
        entry("compact", "Summarize history to free up context.", false),
        entry("plan", "Toggle plan mode.", true),
        entry("usage", "Refresh provider quota.", true),
    ];

    for (query, expected_raw) in [
        ("/a11y-debugging", "a11y-debugging"),
        ("A11y debugging", "a11y-debugging"),
        ("/grill-me", "grill-me"),
        ("Grill me", "grill-me"),
        ("Plan mode", "plan"),
        ("billing", "usage"),
        ("summarize history", "compact"),
    ] {
        let hits = ranked_slash_entries(query, &cmds);
        assert_eq!(
            hits.first().map(|e| e.name.as_str()),
            Some(expected_raw),
            "query {query:?} must rank raw slug {expected_raw:?} first"
        );
    }
}
