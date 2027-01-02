//! Black-box contract tests for Editor Markdown Preview, safe links, `"You + <Agent>"`
//! Source Control attribution, and the unified `"Back to Agent"` label.
//!
//! Locked contracts:
//! 1. Markdown paths (`.md`/`.markdown`/`.mdx`) and shortcuts (`Ctrl/Cmd+Shift+V` in-place,
//!    `Ctrl/Cmd+Alt+V` side-by-side) never collide with `Ctrl/Cmd+K` Quick Search.
//! 2. Markdown Preview link classification allows web, mailto, anchors, and in-workspace
//!    relative paths while strictly blocking `file://`, UNC, absolute paths, scripts, and `..`
//!    root escapes.
//! 3. Source Control attribution distinguishes Human-only, Agent-only, and Mixed
//!    (`"You + <Agent>"`) edits across dirty buffers, subsequent saves, and external edits,
//!    and Editor uses the single canonical `"Back to Agent"` return label.

use gpui::{Keystroke, Modifiers};
use sage_domain::resource::ResourceRef;
use sage_gpui_editor::editor::{
    BACK_TO_AGENT_LABEL, FileEditAttribution, HUMAN_EDIT_MTIME_GRACE_MS, MarkdownPreviewLink,
    MarkdownShortcut, classify_file_edit_attribution, classify_markdown_preview_link,
    is_markdown_path, match_markdown_shortcut,
};

fn secondary_mods(shift: bool, alt: bool) -> Modifiers {
    Modifiers {
        control: !cfg!(target_os = "macos"),
        platform: cfg!(target_os = "macos"),
        shift,
        alt,
        function: false,
    }
}

fn stroke(key: &str, modifiers: Modifiers) -> Keystroke {
    Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: None,
    }
}

#[test]
fn markdown_paths_and_shortcuts_never_collide_with_ctrl_k() {
    for (path, expected) in [
        ("README.md", true),
        ("docs/GUIDE.MARKDOWN", true),
        ("notes/page.mdx", true),
        ("src/main.rs", false),
        ("notes/readme.txt", false),
        ("docs/md", false),
    ] {
        assert_eq!(is_markdown_path(path), expected, "path={path}");
    }

    let cases = [
        (
            stroke("v", secondary_mods(true, false)),
            Some(MarkdownShortcut::TogglePreview),
        ),
        (
            stroke("V", secondary_mods(true, false)),
            Some(MarkdownShortcut::TogglePreview),
        ),
        (
            stroke("v", secondary_mods(false, true)),
            Some(MarkdownShortcut::OpenPreviewBeside),
        ),
        (stroke("k", secondary_mods(false, false)), None),
        (stroke("v", secondary_mods(false, false)), None),
        (stroke("v", Modifiers::default()), None),
        (stroke("v", secondary_mods(true, true)), None),
    ];
    for (ks, expected) in cases {
        assert_eq!(match_markdown_shortcut(&ks), expected, "key={ks:?}");
    }
}

#[test]
fn markdown_preview_links_allow_safe_targets_and_block_unsafe_schemes_or_escapes() {
    let active = ResourceRef {
        root_id: "root-a".into(),
        relative_path: "docs/guides/intro.md".into(),
    };
    let cases = [
        (
            "https://example.com/docs",
            MarkdownPreviewLink::ExternalWeb("https://example.com/docs".into()),
        ),
        (
            "http://localhost:3000/app",
            MarkdownPreviewLink::ExternalWeb("http://localhost:3000/app".into()),
        ),
        (
            "mailto:team@example.com",
            MarkdownPreviewLink::ExternalMailto("mailto:team@example.com".into()),
        ),
        (
            "#section-two",
            MarkdownPreviewLink::Anchor("section-two".into()),
        ),
        (
            "./setup.md#install",
            MarkdownPreviewLink::WorkspaceRelative(ResourceRef {
                root_id: "root-a".into(),
                relative_path: "docs/guides/setup.md".into(),
            }),
        ),
        (
            "../architecture.md",
            MarkdownPreviewLink::WorkspaceRelative(ResourceRef {
                root_id: "root-a".into(),
                relative_path: "docs/architecture.md".into(),
            }),
        ),
        // Unsafe targets must be blocked strictly
        ("file:///etc/passwd", MarkdownPreviewLink::Blocked),
        (
            "\\\\fileserver\\share\\secret.txt",
            MarkdownPreviewLink::Blocked,
        ),
        ("/etc/passwd", MarkdownPreviewLink::Blocked),
        ("C:\\Windows\\win.ini", MarkdownPreviewLink::Blocked),
        ("javascript:alert(1)", MarkdownPreviewLink::Blocked),
        ("data:text/html,<h1>x</h1>", MarkdownPreviewLink::Blocked),
        (
            "../../../outside-workspace.md",
            MarkdownPreviewLink::Blocked,
        ),
        ("", MarkdownPreviewLink::Blocked),
    ];
    for (raw, expected) in cases {
        assert_eq!(
            classify_markdown_preview_link(raw, &active),
            expected,
            "url={raw}"
        );
    }
}

#[test]
fn source_control_attribution_distinguishes_human_agent_and_mixed_edits() {
    let agent_ms = 100_000;
    let cases = [
        // Human-only edit (no agent record)
        (
            None,
            None,
            None,
            false,
            None,
            Some(agent_ms + 50_000),
            FileEditAttribution::HumanOnly,
            None,
        ),
        // Agent-only edit (within filesystem mtime grace, clean editor buffer)
        (
            Some(agent_ms),
            Some("Claude"),
            Some("Fix auth"),
            false,
            None,
            Some(agent_ms + HUMAN_EDIT_MTIME_GRACE_MS),
            FileEditAttribution::AgentOnly {
                agent_name: "Claude".into(),
                chat_title: "Fix auth".into(),
            },
            None,
        ),
        // Mixed edit: user has unsaved edits in Editor over agent-edited file
        (
            Some(agent_ms),
            Some("Claude"),
            Some("Fix auth"),
            true,
            None,
            Some(agent_ms),
            FileEditAttribution::Mixed {
                agent_name: "Claude".into(),
                chat_title: "Fix auth".into(),
            },
            Some("You + Claude".to_owned()),
        ),
        // Mixed edit: user saved file in Editor after agent finished
        (
            Some(agent_ms),
            Some("Codex"),
            Some("Refactor"),
            false,
            Some(agent_ms + 500),
            Some(agent_ms + 500),
            FileEditAttribution::Mixed {
                agent_name: "Codex".into(),
                chat_title: "Refactor".into(),
            },
            Some("You + Codex".to_owned()),
        ),
        // Mixed edit: external editor wrote file after mtime grace window
        (
            Some(agent_ms),
            Some("Pi"),
            Some("Polish"),
            false,
            None,
            Some(agent_ms + HUMAN_EDIT_MTIME_GRACE_MS + 1),
            FileEditAttribution::Mixed {
                agent_name: "Pi".into(),
                chat_title: "Polish".into(),
            },
            Some("You + Pi".to_owned()),
        ),
    ];

    for (agent_at, agent, chat, dirty, saved_at, disk_ms, expected, expected_badge) in cases {
        let got = classify_file_edit_attribution(agent_at, agent, chat, dirty, saved_at, disk_ms);
        assert_eq!(got, expected);
        assert_eq!(got.badge_label(), expected_badge);
    }

    assert_eq!(BACK_TO_AGENT_LABEL, "Back to Agent");
}
