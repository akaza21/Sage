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
    FileEditAttribution, HUMAN_EDIT_MTIME_GRACE_MS, MARKDOWN_PREVIEW_MAX_BYTES,
    MarkdownPreviewLink, MarkdownShortcut, classify_file_edit_attribution,
    classify_markdown_preview_link, is_markdown_path, match_markdown_shortcut,
    resolve_markdown_preview_image_target,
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
    if !cfg!(target_os = "macos") {
        let altgr_at = Keystroke {
            modifiers: secondary_mods(false, true),
            key: "v".to_owned(),
            key_char: Some("@".to_owned()),
        };
        assert_eq!(match_markdown_shortcut(&altgr_at), None);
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
        ("./C:/Windows/win.ini", MarkdownPreviewLink::Blocked),
        (
            "//fileserver/share/secret.txt",
            MarkdownPreviewLink::Blocked,
        ),
        (" JavaScript:alert(1)", MarkdownPreviewLink::Blocked),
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

    // Reproducer: untrusted data:image/svg+xml (with UNC href), remote pixels, file://, UNC,
    // drive paths, traversal, and inline .svg must be rejected; only workspace-relative rasters pass.
    let svg_unc = "data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg'><image href='\\\\attacker\\share\\x.png'/></svg>";
    for blocked in [
        svg_unc,
        "https://tracker.example/pixel.png",
        "http://127.0.0.1/pixel.png",
        "file:///etc/passwd.png",
        "//attacker/share/x.png",
        "./C:/Users/me/secret.png",
        "../../../escape.png",
        "./diagram.svg",
    ] {
        assert_eq!(
            resolve_markdown_preview_image_target(blocked, &active),
            None,
            "image target must be blocked: {blocked}"
        );
    }
    assert_eq!(
        resolve_markdown_preview_image_target("./img/arch.png", &active),
        Some(ResourceRef {
            root_id: "root-a".into(),
            relative_path: "docs/guides/img/arch.png".into(),
        })
    );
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
}

mod project_with_chat;

use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::state::{EditorTabKind, WorkbenchState};
use sage_gpui_core::terminal::TerminalDock;
use sage_gpui_editor::editor::EditorView;

fn draw(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

#[gpui::test]
fn markdown_preview_toggle_keeps_focus_and_side_by_side_shares_unsaved_edits(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let at = project_with_chat::ProjectWithChat::new();
    std::fs::write(at.folder.join("repo/README.md"), "# Initial Title\n").unwrap();
    let res = ResourceRef {
        root_id: at.project.roots[0].id.clone(),
        relative_path: "README.md".into(),
    };

    let state = cx.new(|_| WorkbenchState::new(at.runtime.clone()));
    state.update(cx, |s, cx| {
        s.select_chat_in_project(&at.project.id, at.chat.clone(), cx);
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
        s.open_file_tab(res.clone(), cx);
        assert_eq!(s.editor_tabs.len(), 1);
    });
    let st = state.clone();
    let (_, vcx) = cx.add_window_view(|window, cx| {
        let dock = cx.new(|cx| TerminalDock::new(st.clone(), window, cx));
        EditorView::new(st, dock, window, cx)
    });
    vcx.simulate_resize(size(px(1280.0), px(720.0)));
    draw(vcx);

    // .md file renders labelled Preview | Code switch and starts in Code view.
    assert!(vcx.debug_bounds("editor-md-mode-switch").is_some());
    assert!(vcx.debug_bounds("code-tab-editor-body").is_some());
    assert!(vcx.debug_bounds("editor-markdown-preview").is_none());

    // Click Preview -> mounts editor-markdown-preview and keeps focus inside sides so shortcut toggles back.
    let preview_btn = vcx.debug_bounds("editor-md-mode-preview").unwrap().center();
    vcx.simulate_click(preview_btn, Modifiers::default());
    draw(vcx);
    assert!(vcx.debug_bounds("editor-markdown-preview").is_some());
    assert!(vcx.debug_bounds("code-tab-editor-body").is_none());

    let toggle_key = if cfg!(target_os = "macos") {
        "cmd-shift-v"
    } else {
        "ctrl-shift-v"
    };
    vcx.simulate_keystrokes(toggle_key);
    draw(vcx);
    assert!(vcx.debug_bounds("code-tab-editor-body").is_some());
    assert!(vcx.debug_bounds("editor-markdown-preview").is_none());

    // Make an unsaved edit in Code, then Alt+Click Preview to open live preview side-by-side.
    vcx.simulate_input("\n## Live Unsaved Heading");
    draw(vcx);
    state.read_with(vcx, |s, _| {
        assert!(matches!(
            &s.editor_tabs[0].kind,
            EditorTabKind::File { dirty: true, .. }
        ));
    });

    let preview_btn = vcx.debug_bounds("editor-md-mode-preview").unwrap().center();
    vcx.simulate_click(
        preview_btn,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    draw(vcx);

    // Both Code and live Preview render simultaneously sharing the same unsaved CodeDocument.
    assert!(vcx.debug_bounds("editor-side-left").is_some());
    assert!(vcx.debug_bounds("editor-side-right").is_some());
    assert!(vcx.debug_bounds("code-tab-editor-body").is_some());
    assert!(vcx.debug_bounds("editor-markdown-preview").is_some());
    let before_height = vcx
        .debug_bounds("editor-markdown-preview")
        .unwrap()
        .size
        .height;

    // A further edit in the left Code pane stays live-synced without remounting or losing Preview.
    let code_body = vcx.debug_bounds("code-tab-editor-body").unwrap().center();
    vcx.simulate_click(code_body, Modifiers::default());
    draw(vcx);
    vcx.simulate_input("\n\nAdded live paragraph while preview is open.");
    draw(vcx);
    assert!(vcx.debug_bounds("editor-markdown-preview").is_some());
    assert_eq!(
        vcx.debug_bounds("editor-markdown-preview")
            .unwrap()
            .size
            .height,
        before_height
    );
    state.read_with(vcx, |s, _| {
        assert!(s.has_two_editor_sides());
        assert!(
            s.every_editor_tab()
                .all(|t| matches!(&t.kind, EditorTabKind::File { dirty: true, .. }))
        );
    });

    // Large Markdown file exceeding MARKDOWN_PREVIEW_MAX_BYTES refuses preview with a calm notice.
    let huge = "# Huge\n".to_owned() + &"word ".repeat(MARKDOWN_PREVIEW_MAX_BYTES / 4);
    std::fs::write(at.folder.join("repo/HUGE.md"), huge).unwrap();
    let huge_res = ResourceRef {
        root_id: at.project.roots[0].id.clone(),
        relative_path: "HUGE.md".into(),
    };
    state.update(vcx, |s, cx| {
        let ids: Vec<String> = s.every_editor_tab().map(|t| t.id.clone()).collect();
        for id in ids {
            s.close_editor_tab(&id, cx);
        }
        s.open_file_tab(huge_res, cx);
    });
    draw(vcx);
    let preview_btn = vcx.debug_bounds("editor-md-mode-preview").unwrap().center();
    vcx.simulate_click(preview_btn, Modifiers::default());
    draw(vcx);
    assert!(
        vcx.debug_bounds("editor-markdown-preview").is_none(),
        "disabled Preview pill must not render unbounded preview for large Markdown"
    );
    let code_body = vcx.debug_bounds("code-tab-editor-body").unwrap().center();
    vcx.simulate_click(code_body, Modifiers::default());
    draw(vcx);
    vcx.simulate_keystrokes(toggle_key);
    draw(vcx);
    assert!(vcx.debug_bounds("editor-markdown-preview").is_none());
    assert!(vcx.debug_bounds("editor-markdown-preview-large").is_some());

    // Clicking [Switch to Code] clears EditorView::markdown_previews so subsequent redraws stay in Code.
    let back_to_code = vcx
        .debug_bounds("editor-md-large-switch-code")
        .unwrap()
        .center();
    vcx.simulate_click(back_to_code, Modifiers::default());
    draw(vcx);
    state.update(vcx, |_, cx| cx.notify());
    draw(vcx);
    assert!(vcx.debug_bounds("editor-markdown-preview-large").is_none());
    assert!(vcx.debug_bounds("code-tab-editor-body").is_some());
}
