//! Black-box contract tests for Wave 3 Lane 3 (`artifact-surface`).
//!
//! Contracts locked in:
//! 1. Cross-pane text selection isolation (`selectable_md`): dragging inside `ArtifactPane`
//!    selects ONLY `ArtifactPane`, emits a `SelectionCapture`, and leaves `ChatPane(Primary)`
//!    completely unselected; pressing in `ChatPane(Primary)` immediately clears `ArtifactPane`.
//! 2. Claude Artifacts single-row header (`build_artifact_header_model`): exact `40px` height
//!    (zero empty list gap), `Diff` hidden when unmodified & single-version, and `Send to Chat`
//!    strictly hidden (`None`) at 0 staged annotations and 0 edits, shown with count at >0.
//! 3. Markdown TOC extraction, selection-anchored revision prompt formatting, and safe workspace
//!    artifact file persistence (no silent overwrite, traversal, drive letters, or `.git` writes).

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, IntoElement, Modifiers, MouseButton, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, point, px,
};
use gpui_component::{Root, h_flex};
use sage_gpui::agent::artifact_surface::{
    ARTIFACT_HEADER_HEIGHT_PX, ArtifactComment, ArtifactHeaderInput, CommentSide, SaveOutcome,
    build_artifact_header_model, compose_revision_prompt, extract_markdown_headings,
    validate_relative_artifact_path, write_artifact_file,
};
use sage_gpui::agent::selectable_md::{
    ActiveSelectionScope, ChatScopeSlot, SelectableMarkdown, SelectionCapture, SelectionScope,
    scope_container,
};

struct SplitSelectionHarness {
    captured: Rc<RefCell<Vec<Option<SelectionCapture>>>>,
}

impl Render for SplitSelectionHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let captured = self.captured.clone();
        let on_sel = Rc::new(
            move |cap: Option<SelectionCapture>, _: &mut Window, _: &mut gpui::App| {
                captured.borrow_mut().push(cap);
            },
        );
        h_flex()
            .size_full()
            .child(
                scope_container(
                    "test-chat-pane",
                    SelectionScope::ChatPane(ChatScopeSlot::Primary),
                    None,
                )
                .w(px(360.0))
                .h_full()
                .p(px(12.0))
                .child(SelectableMarkdown::new(
                    "test-chat-md",
                    "Left chat pane transcript line one\n\nLeft chat pane transcript line two",
                    SelectionScope::ChatPane(ChatScopeSlot::Primary),
                )),
            )
            .child(
                scope_container(
                    "test-art-pane",
                    SelectionScope::ArtifactPane,
                    Some(on_sel.clone()),
                )
                .w(px(360.0))
                .h_full()
                .p(px(12.0))
                .child(
                    SelectableMarkdown::new(
                        "test-art-md",
                        "Right artifact preview heading\n\nRight artifact preview paragraph",
                        SelectionScope::ArtifactPane,
                    )
                    .on_selection_change(on_sel),
                ),
            )
    }
}

#[gpui::test]
fn cross_pane_selection_scope_isolation_and_capture_contract(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let captured: Rc<RefCell<Vec<Option<SelectionCapture>>>> = Rc::new(RefCell::new(Vec::new()));
    let captured_view = captured.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|_| SplitSelectionHarness {
            captured: captured_view,
        });
        Root::new(view, window, cx)
    });
    let cx: &mut VisualTestContext = cx;
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    // Move pointer into Right ArtifactPane (idle hover pre-arms ArtifactPane before mouse-down).
    cx.simulate_mouse_move(point(px(400.0), px(20.0)), None, Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    cx.read(|cx| {
        assert_eq!(
            ActiveSelectionScope::current(cx),
            SelectionScope::ArtifactPane
        );
        assert!(ActiveSelectionScope::is_scope_selectable(
            SelectionScope::ArtifactPane,
            cx
        ));
        assert!(!ActiveSelectionScope::is_scope_selectable(
            SelectionScope::ChatPane(ChatScopeSlot::Primary),
            cx
        ));
    });

    // Drag across Right ArtifactPane (including into left padding of Right Pane).
    cx.simulate_mouse_down(
        point(px(374.0), px(18.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(680.0), px(70.0)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.simulate_mouse_up(
        point(px(680.0), px(70.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    cx.read(|cx| {
        let (art_sel, _) =
            ActiveSelectionScope::selected_text_in_scope(SelectionScope::ArtifactPane, cx);
        let (chat_sel, _) = ActiveSelectionScope::selected_text_in_scope(
            SelectionScope::ChatPane(ChatScopeSlot::Primary),
            cx,
        );
        assert!(
            art_sel.contains("Right artifact preview"),
            "expected ArtifactPane selection, got: {art_sel:?}"
        );
        assert!(
            chat_sel.is_empty(),
            "ChatPane must NOT bleed highlight when dragging in ArtifactPane, got: {chat_sel:?}"
        );
        let cap = ActiveSelectionScope::last_capture(cx).expect("SelectionCapture must be emitted");
        assert_eq!(cap.scope, SelectionScope::ArtifactPane);
        assert!(cap.selected_text.contains("Right artifact preview"));
    });
    assert!(
        captured
            .borrow()
            .iter()
            .flatten()
            .any(|c| c.scope == SelectionScope::ArtifactPane
                && c.selected_text.contains("Right artifact preview")),
        "SelectionCapture callback must receive ArtifactPane selection"
    );

    // Pressing inside Left ChatPane must switch ownership and clear ArtifactPane selection.
    cx.simulate_mouse_down(
        point(px(20.0), px(20.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(px(20.0), px(20.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    cx.read(|cx| {
        assert_eq!(
            ActiveSelectionScope::current(cx),
            SelectionScope::ChatPane(ChatScopeSlot::Primary)
        );
        let (art_sel, _) =
            ActiveSelectionScope::selected_text_in_scope(SelectionScope::ArtifactPane, cx);
        assert!(
            art_sel.is_empty(),
            "switching to ChatPane must clear ArtifactPane selection, got: {art_sel:?}"
        );
    });

    // Now drag in Left ChatPane and then switch back to ArtifactPane via activate_scope.
    cx.simulate_mouse_down(
        point(px(14.0), px(18.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(300.0), px(70.0)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.simulate_mouse_up(
        point(px(300.0), px(70.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });

    cx.read(|cx| {
        let (chat_sel, _) = ActiveSelectionScope::selected_text_in_scope(
            SelectionScope::ChatPane(ChatScopeSlot::Primary),
            cx,
        );
        let (art_sel, _) =
            ActiveSelectionScope::selected_text_in_scope(SelectionScope::ArtifactPane, cx);
        assert!(chat_sel.contains("Left chat pane"));
        assert!(art_sel.is_empty());
    });

    // Starting a press in ArtifactPane clears ChatPane immediately.
    cx.simulate_mouse_down(
        point(px(400.0), px(20.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.read(|cx| {
        assert_eq!(
            ActiveSelectionScope::current(cx),
            SelectionScope::ArtifactPane
        );
        let (chat_sel, _) = ActiveSelectionScope::selected_text_in_scope(
            SelectionScope::ChatPane(ChatScopeSlot::Primary),
            cx,
        );
        assert!(
            chat_sel.is_empty(),
            "starting selection in ArtifactPane must clear ChatPane, got: {chat_sel:?}"
        );
    });
}

#[test]
fn claude_artifacts_header_visibility_and_toc_contracts() {
    // 0 notes + unmodified + single version + single artifact:
    // compact 40px single row, Diff hidden, Send to Chat COMPLETELY HIDDEN (never disabled).
    let idle = build_artifact_header_model(&ArtifactHeaderInput {
        kind: "Doc",
        lang: "markdown",
        title: "Architecture",
        version: 1,
        version_count: 1,
        artifact_count: 1,
        is_dirty: false,
        staged_annotations: 0,
    });
    assert_eq!(idle.height_px, ARTIFACT_HEADER_HEIGHT_PX);
    assert_eq!(idle.height_px, 40.0);
    assert_eq!(idle.version_badge, "v1");
    assert!(!idle.show_version_switcher);
    assert!(!idle.show_artifact_count);
    assert!(!idle.show_diff_tab);
    assert!(idle.show_toc_toggle);
    assert!(!idle.show_send_to_chat);
    assert_eq!(idle.send_label, None);

    // Staged annotations > 0 reveals Send to Chat (N) pill.
    let annotated = build_artifact_header_model(&ArtifactHeaderInput {
        kind: "Doc",
        lang: "markdown",
        title: "Architecture",
        version: 1,
        version_count: 1,
        artifact_count: 1,
        is_dirty: false,
        staged_annotations: 3,
    });
    assert!(annotated.show_send_to_chat);
    assert_eq!(annotated.send_label.as_deref(), Some("Send to Chat (3)"));
    assert_eq!(annotated.comments_count, 3);
    assert!(!annotated.show_diff_tab);

    // Local edits reveal Diff tab and Send to Chat even with 0 annotations.
    let dirty = build_artifact_header_model(&ArtifactHeaderInput {
        kind: "Diagram",
        lang: "mermaid",
        title: "Flow",
        version: 2,
        version_count: 3,
        artifact_count: 4,
        is_dirty: true,
        staged_annotations: 0,
    });
    assert!(dirty.show_diff_tab);
    assert!(dirty.show_send_to_chat);
    assert_eq!(dirty.send_label.as_deref(), Some("Send to Chat"));
    assert!(dirty.show_version_switcher);
    assert!(dirty.show_artifact_count);
    assert_eq!(dirty.version_badge, "v2");
    assert!(!dirty.show_toc_toggle);

    // TOC heading extractor skips fenced code blocks.
    let headings = extract_markdown_headings(
        "# Title\n\n```bash\n# not a heading\n```\n\n## Layer 1\n### Sub\n",
    );
    assert_eq!(headings.len(), 3);
    assert_eq!(
        (
            headings[0].level,
            headings[0].text.as_str(),
            headings[0].line
        ),
        (1, "Title", 1)
    );
    assert_eq!(
        (
            headings[1].level,
            headings[1].text.as_str(),
            headings[1].line
        ),
        (2, "Layer 1", 7)
    );
    assert_eq!(
        (
            headings[2].level,
            headings[2].text.as_str(),
            headings[2].line
        ),
        (3, "Sub", 8)
    );
}

#[test]
fn revision_prompt_and_safe_workspace_save_contracts() {
    assert!(compose_revision_prompt("Doc", "Doc", "same", "same", &[]).is_none());

    let notes = [
        ArtifactComment {
            id: 1,
            side: CommentSide::New,
            line: 0,
            quote: "How Each Layer Works".into(),
            body: "Add a Mermaid diagram here".into(),
        },
        ArtifactComment {
            id: 2,
            side: CommentSide::Old,
            line: 2,
            quote: "old line".into(),
            body: "Keep fallback".into(),
        },
    ];
    let prompt = compose_revision_prompt(
        "Architecture",
        "Doc",
        "a\nold line\n",
        "a\nnew line\n",
        &notes,
    )
    .expect("revision prompt");
    assert!(prompt.contains("```diff"));
    assert!(prompt.contains("[Selection] `How Each Layer Works` — Add a Mermaid diagram here"));
    assert!(prompt.contains("[Removed L2] `old line` — Keep fallback"));

    assert_eq!(
        validate_relative_artifact_path(r"docs\arch.md"),
        Ok("docs/arch.md".into())
    );
    for bad in [
        "",
        "/etc/passwd",
        r"C:\a.md",
        "a.md:stream",
        "../x.md",
        ".git/config",
        "docs/",
    ] {
        assert!(
            validate_relative_artifact_path(bad).is_err(),
            "expected err for {bad}"
        );
    }

    let root =
        std::env::temp_dir().join(format!("sage-artifact-surface-save-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join(".git")).unwrap();
    assert_eq!(
        write_artifact_file(&root, "docs/plan.md", "v1", false),
        Ok(SaveOutcome::Written)
    );
    assert_eq!(
        write_artifact_file(&root, "docs/plan.md", "v2", false),
        Ok(SaveOutcome::AlreadyExists)
    );
    assert_eq!(fs::read_to_string(root.join("docs/plan.md")).unwrap(), "v1");
    assert_eq!(
        write_artifact_file(&root, "docs/plan.md", "v2", true),
        Ok(SaveOutcome::Written)
    );
    assert_eq!(fs::read_to_string(root.join("docs/plan.md")).unwrap(), "v2");
    assert!(write_artifact_file(&root, ".git/config", "bad", true).is_err());
    let _ = fs::remove_dir_all(&root);
}
