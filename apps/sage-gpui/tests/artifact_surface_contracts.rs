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
//! 4. HTML artifact Preview auto-starts one full-height live sandbox (no launch card, no inner
//!    `Preview | Source` bar), restarts it for another artifact, and stops its server when the
//!    artifact leaves view (Code mode, another right-pane tab, Editor mode). A finished selection
//!    inside the sandbox offers Comment, `Ctrl+C` copies it, Comment persists an annotation quoting
//!    it, and teardown leaves 0 live servers and 0 Sage Chromium processes.
//! 5. Saved Markdown annotations render persistent marks: quotes in plain prose become hoverable
//!    `sage-annotation:` links (code, links, and multi-line quotes stay highlight-only), hovering
//!    shows the comment card, and clicking opens the Comments drawer focused on that comment.
//! 6. Narrow HTML artifact headers (~420px and ~295px panes, v2, 2 artifacts) keep the title
//!    switcher readable (>= 50px) and clicking it opens its menu inside the pane; below 380px the
//!    version pill folds into `Copy ⌄`, whose `Version history` row opens the Versions menu.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::sync::Mutex;

/// Serializes tests that start a live HTML sandbox: its server count and Chromium are global.
static HTML_SANDBOX: Mutex<()> = Mutex::new(());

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
    ActiveSelectionScope, AnnotationMark, AnnotationMarks, ChatScopeSlot, SelectableMarkdown,
    SelectionCapture, SelectionScope, annotation_mark_ranges, format_selection_anchor,
    link_annotation_marks, link_annotation_marks_with_spans, mark_index_from_url,
    occurrence_from_anchor, occurrence_index_for_range, scope_container, slice_marks_for_segment,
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
    // A1: 0 notes + unmodified + 1 version + 1 artifact:
    // compact 40px single row, NO version chip, NO count pill, NO switcher chevron, Diff hidden,
    // Send to Chat COMPLETELY HIDDEN.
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
    assert_eq!(idle.version_chip_label, None);
    assert_eq!(idle.version_tooltip, None);
    assert!(!idle.show_artifact_switcher);
    assert_eq!(idle.switcher_tooltip, None);
    assert_eq!(idle.selector_menu_header, "1 artifact");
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

    // A1: 2 artifacts and 3 versions -> "v3" chip with "Version history" tooltip, title switcher
    // with "Switch artifact · 2 in this chat" tooltip, menu header "2 artifacts", no bare count pill.
    let multi = build_artifact_header_model(&ArtifactHeaderInput {
        kind: "Diagram",
        lang: "mermaid",
        title: "Flow",
        version: 3,
        version_count: 3,
        artifact_count: 2,
        is_dirty: true,
        staged_annotations: 0,
    });
    assert!(multi.show_diff_tab);
    assert!(multi.show_send_to_chat);
    assert_eq!(multi.send_label.as_deref(), Some("Send to Chat"));
    assert_eq!(multi.version_chip_label.as_deref(), Some("v3"));
    assert_eq!(multi.version_tooltip, Some("Version history"));
    assert!(multi.show_artifact_switcher);
    assert_eq!(
        multi.switcher_tooltip.as_deref(),
        Some("Switch artifact · 2 in this chat")
    );
    assert_eq!(multi.selector_menu_header, "2 artifacts");
    assert!(!multi.show_toc_toggle);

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

#[gpui::test]
fn a1_artifact_header_rendered_version_chip_and_switcher_visibility(cx: &mut TestAppContext) {
    use gpui::{Styled as _, div};
    use sage_acp_protocol::contract::{
        BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageItemId,
        SageTurnId,
    };
    use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
    use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection, TextRole, TurnProjection};
    use sage_domain::chat::WorkbenchWindowMode;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::shell::WorkbenchView;
    use sage_gpui::state::{LoadedChat, RightPaneLens, WorkbenchState};
    use sage_ui_model::ChatViewModelCache;
    use uuid::Uuid;

    struct Host(gpui::Entity<WorkbenchView>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(1280.0)).h(px(720.0)).child(self.0.clone())
        }
    }
    fn settle(vcx: &mut VisualTestContext) {
        for _ in 0..4 {
            vcx.update(|w, cx| {
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
            });
            vcx.run_until_parked();
        }
    }

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-a1-{}", Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_id = rt.create_chat(&proj.id).unwrap();

    let make_loaded = |md_blocks: &[&str]| -> LoadedChat {
        let mut page = rt.load_chat_page(&proj.id, &chat_id).unwrap();
        let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();
        let tid = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
        let items: Vec<ItemProjection> = md_blocks
            .iter()
            .enumerate()
            .map(|(idx, text)| ItemProjection {
                id: SageItemId::parse(Uuid::new_v4().to_string()).unwrap(),
                project_id: page.project_id.clone(),
                chat_id: page.chat_id.clone(),
                session_id: sid.clone(),
                turn_id: tid.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: (idx + 1) as u64,
                origin: ItemOrigin::Primary,
                activity_id: None,
                lifecycle: ItemLifecycle::Completed,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 1000,
                updated_at: 1500,
                terminal_at: Some(1500),
                tool_state: None,
                content: ItemContent::Text {
                    role: TextRole::Assistant,
                    text: SafeText::new("text", *text).unwrap(),
                    phase: None,
                },
            })
            .collect();
        page.turns = BoundedVec::new(
            "turns",
            vec![TurnProjection {
                conversation_target: true,
                attached_context: Vec::new(),
                session_action: None,
                command: None,
                id: tid,
                session_id: sid,
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: 1,
                state: TurnState::Completed,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 1000,
                updated_at: 1500,
                terminal_at: Some(1500),
                usage: None,
                terminal_reason: None,
                items: BoundedVec::new("items", items).unwrap(),
                activities: BoundedVec::default(),
                browser_operations: BoundedVec::default(),
                browser_operations_collapsed: 0,
                session_activities: Vec::new(),
            }],
        )
        .unwrap();
        let mut cache = ChatViewModelCache::new();
        let view = cache.apply_page(&page).clone();
        LoadedChat { page, cache, view }
    };

    // Case 1: 1 artifact, 1 version -> NO version chip, NO switcher chevron.
    let loaded_single = make_loaded(&["```mermaid\nflowchart TD\nA --> B\n```"]);
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = WorkbenchWindowMode::Agent;
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_id.clone());
        s.sidebar_collapsed = true;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Artifacts;
        s.right_pane_tabs = vec![RightPaneLens::Artifacts];
        s.chat_pages.insert(chat_id.clone(), loaded_single);
        s
    });
    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| Host(cx.new(|cx| WorkbenchView::new(st_win, w, cx))));
    settle(vcx);

    assert!(vcx.debug_bounds("rp-art-selector").is_some());
    assert!(
        vcx.debug_bounds("rp-art-version-pill").is_none(),
        "A1: single version must NOT render version chip"
    );
    assert!(
        vcx.debug_bounds("rp-art-selector-chevron").is_none(),
        "A1: single artifact must NOT render switcher chevron"
    );

    // Case 2: 2 artifacts, 1st artifact updated (2 versions via DB) -> BOTH chevron and version
    // chip render, and clicking switcher opens menu with "<N> artifacts" header.
    let loaded_multi = make_loaded(&[
        "```mermaid\nflowchart TD\nA --> B\n```",
        "```mermaid\nsequenceDiagram\nUser->>App: Ping\n```",
    ]);
    state.update(vcx, |s, cx| {
        s.chat_pages.insert(chat_id.clone(), loaded_multi);
        s.projection_revision = s.projection_revision.wrapping_add(1);
        cx.notify();
    });
    settle(vcx);
    assert!(
        vcx.debug_bounds("rp-art-selector-chevron").is_some(),
        "A1: 2 artifacts must show switcher chevron"
    );
    let sel_b = vcx.debug_bounds("rp-art-selector").expect("selector");
    vcx.simulate_click(sel_b.center(), Modifiers::default());
    settle(vcx);
    assert!(
        vcx.debug_bounds("rp-art-selector-menu-header").is_some(),
        "A1: clicking switcher must show '<N> artifacts' header inside menu"
    );

    // AR1 + V2/V5/L5 live GPUI: Explorer chips, Load N more (>25 items), L5 item-level Jump to
    // a diagram buried after 20 paragraphs, and opening written docs/arch.md in Editor.
    use sage_acp_protocol::contract::SageRootId;
    use sage_acp_store::FileOperation;
    use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
    use sage_gpui::state::EditorTabKind;
    let doc_rel = "docs/arch.md";
    fs::create_dir_all(repo.join("docs")).unwrap();
    fs::write(repo.join(doc_rel), "# Architecture\n").unwrap();
    for i in 1..=28usize {
        rt.upsert_chat_artifact(&CreateArtifactInput {
            id: format!("spec-note-{i:02}"),
            project_id: proj.id.clone(),
            chat_id: chat_id.clone(),
            turn_id: None,
            title: format!("Spec Note {i:02}"),
            kind: ArtifactKind::Markdown,
            language: None,
            summary: format!("Summary {i:02}"),
            content: format!("# Spec Note {i:02}\nBody {i:02}"),
            actionable: false,
            now_ms: 1000 + i as i64,
        })
        .unwrap();
    }
    let root_id = proj.roots[0].id.clone();
    let safe_root = SageRootId::parse(root_id).unwrap();
    let mut page = rt.load_chat_page(&proj.id, &chat_id).unwrap();
    let sid = SageAgentSessionId::parse("sess-ar1-live").unwrap();
    let mut turns_newest_first = Vec::new();
    for rev_i in (1usize..=8).rev() {
        let tid = SageTurnId::parse(format!("turn-ar1-{rev_i:02}")).unwrap();
        let iid = SageItemId::parse(format!("item-ar1-{rev_i:02}")).unwrap();
        let body = if rev_i == 1 {
            format!(
                "{}\n```mermaid\nflowchart LR\nStart --> End\n```",
                "Lead-in paragraph line before the diagram.\n\n".repeat(22)
            )
        } else {
            format!(
                "Turn {rev_i}\n\n{}",
                "Spacer line for scrolling.\n\n".repeat(12)
            )
        };
        let mut items = vec![ar1_mk_item(
            &page.project_id,
            &page.chat_id,
            &sid,
            &tid,
            iid,
            1,
            ItemContent::Text {
                role: TextRole::Assistant,
                text: SafeText::new("text", body).unwrap(),
                phase: None,
            },
        )];
        if rev_i == 8 {
            items.push(ar1_mk_item(
                &page.project_id,
                &page.chat_id,
                &sid,
                &tid,
                SageItemId::parse("item-ar1-diff-08").unwrap(),
                2,
                ar1_mk_diff(&safe_root, &[doc_rel], FileOperation::Created),
            ));
        }
        turns_newest_first.push(ar1_mk_turn(&sid, &tid, rev_i as u64, items));
    }
    page.turns = BoundedVec::new("turns", turns_newest_first).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    state.update(vcx, |s, cx| {
        s.chat_pages
            .insert(chat_id.clone(), LoadedChat { page, cache, view });
        s.artifacts_revision = s.artifacts_revision.wrapping_add(1);
        s.projection_revision = s.projection_revision.wrapping_add(1);
        cx.notify();
    });
    settle(vcx);

    // PR-06c: the Catalog lives in the header's `Copy ⌄` menu; open the Explorable Catalog from
    // there and verify groups + explicit Load N more paging.
    let menu_b = vcx
        .debug_bounds("rp-art-export-toggle")
        .expect("Copy split chevron");
    vcx.simulate_click(menu_b.center(), Modifiers::default());
    settle(vcx);
    let browse_b = vcx
        .debug_bounds("rp-art-export-catalog")
        .expect("AR1: catalog row in the Copy menu");
    vcx.simulate_click(browse_b.center(), Modifiers::default());
    settle(vcx);
    assert!(vcx.debug_bounds("rp-art-explorer").is_some());
    assert!(vcx.debug_bounds("rp-art-group-documents").is_some());
    // V5: scroll explorer list to bottom, click "Load N more" (>25 items), and verify remaining items appear.
    let mut more_b = vcx
        .debug_bounds("rp-art-load-more")
        .expect("V2/V5: >25 items must show Load N more");
    let exp_b = vcx.debug_bounds("rp-art-explorer").expect("explorer");
    for _ in 0..16 {
        if f32::from(more_b.center().y) < f32::from(exp_b.bottom()) - 10.0 {
            break;
        }
        vcx.simulate_event(gpui::ScrollEvent {
            position: exp_b.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-180.0))),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        settle(vcx);
        more_b = vcx.debug_bounds("rp-art-load-more").expect("load more");
    }
    vcx.simulate_click(more_b.center(), Modifiers::default());
    settle(vcx);
    assert!(
        vcx.debug_bounds("rp-art-load-more").is_none(),
        "V5: clicking Load N more must reveal all remaining items"
    );

    // V4/V5: filter chip narrows to Diagrams so Turn 1's diagram is right at top of explorer.
    let diag_chip = vcx
        .debug_bounds("rp-art-chip-diagrams")
        .expect("V4/V5: Diagrams filter chip");
    vcx.simulate_click(diag_chip.center(), Modifiers::default());
    settle(vcx);
    assert!(vcx.debug_bounds("rp-art-group-documents").is_none());
    assert!(vcx.debug_bounds("rp-art-group-diagrams").is_some());

    // L5: click "Jump to message" on Turn 1's diagram (buried after 22 paragraphs) -> scrolls the
    // diagram itself comfortably into the viewport, not leaving it below the bottom edge.
    let jump_b = vcx
        .debug_bounds("rp-art-jump-item-ar1-01-mmd-0")
        .expect("AR1: jump button");
    vcx.simulate_click(jump_b.center(), Modifiers::default());
    settle(vcx);
    let turn1_row = vcx
        .debug_bounds("turn-row-turn-ar1-01")
        .expect("AR1: Turn 1 row must be scrolled into view");
    assert!(
        f32::from(turn1_row.origin.y) < 720.0 && f32::from(turn1_row.bottom()) > 0.0,
        "AR1: Jump to message must bring Turn 1 into viewport, got bounds {turn1_row:?}"
    );
    let diag_b = vcx
        .debug_bounds("diag-anchor-item-ar1-01-mmd-0")
        .expect("R9/L5: target diagram anchor bounds must exist after Jump to message");
    assert!(
        f32::from(diag_b.origin.y) >= 0.0 && f32::from(diag_b.origin.y) < 680.0,
        "L5: target diagram bounds must sit inside viewport, got {diag_b:?}"
    );
    // V5: reset to All, focus Explorer search box, type "arch" to filter to docs/arch.md, and click it -> opens Editor File tab.
    let all_chip = vcx.debug_bounds("rp-art-chip-all").expect("All chip");
    vcx.simulate_click(all_chip.center(), Modifiers::default());
    settle(vcx);
    let search_b = vcx.debug_bounds("rp-art-search").expect("V5: search box");
    vcx.simulate_click(search_b.center(), Modifiers::default());
    vcx.simulate_keystrokes("a r c h");
    settle(vcx);
    let file_b = vcx
        .debug_bounds("rp-art-row-file-docs/arch.md")
        .expect("AR1: filtered file artifact row");
    vcx.simulate_click(file_b.center(), Modifiers::default());
    settle(vcx);
    vcx.read(|cx| {
        let s = state.read(cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
        assert!(
            s.editor_tabs.iter().any(|t| matches!(
                &t.kind,
                EditorTabKind::File { resource, .. } if resource.relative_path == doc_rel
            )),
            "AR1: clicking workspace file artifact must open an Editor File tab"
        );
    });
    // R5: verify WorkbenchState's single artifact store exposes DB artifacts on a fresh state
    // whose right-pane Artifacts lens has NEVER been opened.
    let fresh_state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_id.clone());
        s.right_pane_open = false;
        s
    });
    fresh_state.update(cx, |s, cx| s.sync_overview_db_artifacts_async(cx));
    cx.run_until_parked();
    let overview_catalog = fresh_state.read_with(cx, |s, _| s.active_chat_artifact_catalog());
    assert!(
        overview_catalog.iter().any(|a| a.from_db),
        "R5/X8: state-owned Overview catalog must include DB artifacts with Artifacts pane NEVER opened"
    );
    let _ = fs::remove_dir_all(&base);
}

fn ar1_mk_turn(
    sid: &sage_acp_protocol::contract::SageAgentSessionId,
    tid: &sage_acp_protocol::contract::SageTurnId,
    ord: u64,
    items: Vec<sage_acp_store::ItemProjection>,
) -> sage_acp_store::TurnProjection {
    use sage_acp_protocol::contract::{BoundedVec, EntityRevision, RuntimeEpoch};
    use sage_acp_protocol::lifecycle::TurnState;
    sage_acp_store::TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        id: tid.clone(),
        session_id: sid.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: ord,
        state: TurnState::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1000 * ord as i64,
        updated_at: 1000 * ord as i64 + 500,
        terminal_at: Some(1000 * ord as i64 + 500),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    }
}

fn ar1_mk_item(
    pid: &sage_acp_protocol::contract::SageProjectId,
    cid: &sage_acp_protocol::contract::SageChatId,
    sid: &sage_acp_protocol::contract::SageAgentSessionId,
    tid: &sage_acp_protocol::contract::SageTurnId,
    iid: sage_acp_protocol::contract::SageItemId,
    ord: u64,
    content: sage_acp_store::ItemContent,
) -> sage_acp_store::ItemProjection {
    use sage_acp_protocol::contract::{EntityRevision, RuntimeEpoch};
    use sage_acp_protocol::lifecycle::ItemLifecycle;
    sage_acp_store::ItemProjection {
        id: iid,
        project_id: pid.clone(),
        chat_id: cid.clone(),
        session_id: sid.clone(),
        turn_id: tid.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: ord,
        origin: sage_acp_store::ItemOrigin::Primary,
        activity_id: None,
        lifecycle: ItemLifecycle::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1000,
        updated_at: 1500,
        terminal_at: Some(1500),
        tool_state: None,
        content,
    }
}

fn ar1_mk_diff(
    root: &sage_acp_protocol::contract::SageRootId,
    rels: &[&str],
    op: sage_acp_store::FileOperation,
) -> sage_acp_store::ItemContent {
    use sage_acp_protocol::contract::{BoundedVec, SafeText};
    use sage_acp_protocol::intent::{SafeResourceLocation, SafeResourceRef};
    sage_acp_store::ItemContent::FileChangeDiff {
        changes: BoundedVec::new(
            "changes",
            rels.iter()
                .map(|rel| sage_acp_store::FileChangeProjection {
                    resource: SafeResourceLocation::Resource {
                        resource: SafeResourceRef::new(root.clone(), *rel).unwrap(),
                    },
                    operation: op,
                    original_resource: None,
                    summary: SafeText::new("summary", "").unwrap(),
                    additions: Some(1),
                    deletions: Some(0),
                    pair_state: sage_acp_store::FilePairState::Unavailable,
                    snapshot_revision: 0,
                    old_bytes: None,
                    new_bytes: None,
                    content_digest: None,
                })
                .collect(),
        )
        .unwrap(),
        truncated: false,
    }
}

#[test]
fn ar1_document_allowlist_and_chronological_multi_page_merge_contracts() {
    use sage_acp_protocol::contract::{
        BoundedVec, SafeText, SageAgentSessionId, SageItemId, SageRootId, SageTurnId,
    };
    use sage_acp_store::{FileOperation, ItemContent, TextRole};
    use sage_gpui::agent::artifact_surface::{
        ArtifactGroup, ArtifactOrigin, ChatArtifact, artifact_group_for_path,
        is_artifact_document_path, merge_chat_artifacts,
    };
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::state::LoadedChat;
    use sage_ui_model::ChatViewModelCache;
    use uuid::Uuid;

    // 1. Shared document/media allowlist table test (includes README.md; excludes code/config).
    for (path, want) in [
        ("README.md", Some(ArtifactGroup::Documents)),
        ("docs/guide.mdx", Some(ArtifactGroup::Documents)),
        ("notes.markdown", Some(ArtifactGroup::Documents)),
        ("spec.pdf", Some(ArtifactGroup::Documents)),
        ("arch.mmd", Some(ArtifactGroup::Diagrams)),
        ("flow.mermaid", Some(ArtifactGroup::Diagrams)),
        ("chart.svg", Some(ArtifactGroup::Diagrams)),
        ("index.html", Some(ArtifactGroup::PagesHtml)),
        ("page.htm", Some(ArtifactGroup::PagesHtml)),
        ("metrics.csv", Some(ArtifactGroup::Data)),
        ("export.tsv", Some(ArtifactGroup::Data)),
        ("shot.png", Some(ArtifactGroup::Images)),
        ("photo.jpg", Some(ArtifactGroup::Images)),
        ("pic.jpeg", Some(ArtifactGroup::Images)),
        ("anim.gif", Some(ArtifactGroup::Images)),
        ("hero.webp", Some(ArtifactGroup::Images)),
        ("src/main.rs", None),
        ("web/app.ts", None),
        ("web/ui.tsx", None),
        ("scripts/run.js", None),
        ("ml/train.py", None),
        ("package.json", None),
        ("Cargo.toml", None),
        ("ci.yaml", None),
        ("Cargo.lock", None),
        ("Dockerfile", None),
    ] {
        assert_eq!(artifact_group_for_path(path), want, "path={path}");
        assert_eq!(
            is_artifact_document_path(path),
            want.is_some(),
            "path={path}"
        );
    }

    // 2. Real merge_chat_artifacts across newest page (turn 2) + older page (turn 1):
    //    verifies V2 chronological ordinals, promoted diagram dedupe + origin_anchor, and .rs exclusion.
    let base = std::env::temp_dir().join(format!("sage-ar1-cat-{}", Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_id = rt.create_chat(&proj.id).unwrap();
    let safe_root = SageRootId::parse(proj.roots[0].id.clone()).unwrap();
    let mut page = rt.load_chat_page(&proj.id, &chat_id).unwrap();
    let sid = SageAgentSessionId::parse("sess-ar1-merge").unwrap();
    let promoted_src = "flowchart TD\nA[Auth] --> B[Store]";
    let t1 = SageTurnId::parse("turn-p2-01").unwrap();
    let t2 = SageTurnId::parse("turn-p1-02").unwrap();
    let older_turn = ar1_mk_turn(
        &sid,
        &t1,
        1,
        vec![ar1_mk_item(
            &page.project_id,
            &page.chat_id,
            &sid,
            &t1,
            SageItemId::parse("item-p2-01").unwrap(),
            1,
            ItemContent::Text {
                role: TextRole::Assistant,
                text: SafeText::new("text", format!("```mermaid\n{promoted_src}\n```")).unwrap(),
                phase: None,
            },
        )],
    );
    let newest_turn = ar1_mk_turn(
        &sid,
        &t2,
        2,
        vec![ar1_mk_item(
            &page.project_id,
            &page.chat_id,
            &sid,
            &t2,
            SageItemId::parse("item-p1-02").unwrap(),
            1,
            ar1_mk_diff(
                &safe_root,
                &["README.md", "src/lib.rs"],
                FileOperation::Updated,
            ),
        )],
    );
    page.turns = BoundedVec::new("turns", vec![newest_turn]).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    let loaded = LoadedChat { page, cache, view };
    let db_promoted = [ChatArtifact {
        id: "db-diag-1".into(),
        title: "Auth Flow".into(),
        kind: "Mermaid",
        lang: "mermaid".into(),
        markdown: promoted_src.into(),
        version: 1,
        version_count: 1,
        summary: None,
        from_db: true,
        origin: ArtifactOrigin::Db,
        origin_turn: None,
        origin_anchor: None,
    }];
    let older_arts =
        sage_gpui::agent::artifact_surface::extract_older_turn_artifacts(&[older_turn], &[], 256);
    let merged = merge_chat_artifacts(&db_promoted, Some(&loaded), &[], &older_arts);
    assert_eq!(
        merged.len(),
        2,
        "promoted diagram deduped + README.md (.rs excluded)"
    );
    assert_eq!(merged[0].origin_turn, Some(("turn-p2-01".into(), 1)));
    assert_eq!(merged[0].origin_anchor.as_deref(), Some("item-p2-01-mmd-0"));
    assert_eq!(merged[1].title, "README.md");
    assert_eq!(merged[1].origin_turn, Some(("turn-p1-02".into(), 2)));
    let _ = fs::remove_dir_all(&base);
}

#[gpui::test]
fn html_artifact_preview_autostarts_live_sandbox_and_tears_down_on_leave(cx: &mut TestAppContext) {
    use gpui::Entity;
    use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
    use sage_domain::chat::WorkbenchWindowMode as Mode;
    use sage_gpui::mermaid::viewers::EphemeralHtmlServer;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::shell::WorkbenchView;
    use sage_gpui::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};

    fn settle(vcx: &mut VisualTestContext) {
        for _ in 0..4 {
            vcx.update(|w, cx| {
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
            });
            vcx.run_until_parked();
        }
    }

    let _sandbox = HTML_SANDBOX.lock().unwrap_or_else(|e| e.into_inner());
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-html-live-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_id = rt.create_chat(&proj.id).unwrap();
    let user_select_all = "user-select:all;font:40px sans-serif;margin:0;padding:40px 16px";
    for (i, id) in ["html-a", "html-b"].into_iter().enumerate() {
        rt.upsert_chat_artifact(&CreateArtifactInput {
            id: id.into(),
            project_id: proj.id.clone(),
            chat_id: chat_id.clone(),
            turn_id: None,
            title: format!("Page {id}"),
            kind: ArtifactKind::Html,
            language: None,
            summary: String::new(),
            content: format!(
                "<html><body style='margin:0'><p style='{user_select_all}'>{id} revenue grew</p></body></html>"
            ),
            actionable: false,
            now_ms: 1000 + i as i64,
        })
        .unwrap();
    }
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Mode::Agent;
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_id.clone());
        s.sidebar_collapsed = true;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Artifacts;
        s.right_pane_tabs = vec![RightPaneLens::Artifacts, RightPaneLens::Files];
        s
    });
    let st_win = state.clone();
    let (_view, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st_win, w, cx));
    let wh = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(wh, gpui::size(px(1280.0), px(720.0)));
    settle(vcx);
    focus(vcx, &state, "html-a");

    let live_a = vcx
        .debug_bounds("rp-art-v-html-a-html-live")
        .expect("live sandbox auto-starts");
    assert!(
        f32::from(live_a.size.height) > 520.0,
        "fills pane height: {live_a:?}"
    );
    assert!(
        vcx.debug_bounds("rp-art-v-html-a-html-launch").is_none(),
        "no launch card"
    );
    assert_eq!(EphemeralHtmlServer::live_count(), 1);

    // PR-06c: a click selects the `user-select: all` paragraph; the finished sandbox selection
    // opens Comment / Ask / Copy, Ctrl+C copies it, and Comment persists an annotation quoting it.
    let quote = "html-a revenue grew";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while vcx.debug_bounds("rp-art-sel-comment").is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "sandbox selection popover"
        );
        if let Some(frame) = vcx.debug_bounds("browser-live-frame") {
            vcx.simulate_click(
                frame.origin + point(px(60.0), px(60.0)),
                Modifiers::default(),
            );
        }
        for _ in 0..4 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            settle(vcx);
        }
    }
    vcx.simulate_keystrokes("ctrl-c");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while vcx.read_from_clipboard().and_then(|c| c.text()).as_deref() != Some(quote) {
        assert!(
            std::time::Instant::now() < deadline,
            "Ctrl+C copies the sandbox selection"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
        settle(vcx);
    }
    click(vcx, "rp-art-sel-comment");
    settle(vcx);
    vcx.simulate_input("Cite the source");
    vcx.simulate_keystrokes("enter");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        settle(vcx);
        let saved = rt
            .read_artifact_with_versions(&proj.id, &chat_id, "html-a", None)
            .unwrap()
            .annotations;
        if let [note] = saved.as_slice() {
            assert_eq!(
                (note.quote.as_str(), note.comment.as_str()),
                (quote, "Cite the source")
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "annotation persisted: {saved:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    type Step = fn(&mut VisualTestContext, &Entity<WorkbenchState>);
    fn focus(v: &mut VisualTestContext, s: &Entity<WorkbenchState>, id: &str) {
        let target = Some(PendingArtifactFocus::Id(id.to_owned()));
        s.update(v, |s, cx| s.open_artifact_in_right_pane(target, cx));
    }
    fn click(v: &mut VisualTestContext, sel: &'static str) {
        let at = v.debug_bounds(sel).expect(sel).center();
        v.simulate_click(at, Modifiers::default());
    }
    fn lens(v: &mut VisualTestContext, s: &Entity<WorkbenchState>, lens: RightPaneLens) {
        s.update(v, |s, cx| s.open_right_pane_lens(lens, cx));
    }
    // (step, live servers after it): leaving the artifact frees the sandbox; returning restarts it.
    let steps: [(&str, Step, usize); 6] = [
        ("Switch artifact", |v, s| focus(v, s, "html-b"), 1),
        ("Code mode", |v, _| click(v, "rp-art-mode-code"), 0),
        ("Preview mode", |v, _| click(v, "rp-art-mode-preview"), 1),
        ("Files tab", |v, s| lens(v, s, RightPaneLens::Files), 0),
        (
            "Artifacts tab",
            |v, s| lens(v, s, RightPaneLens::Artifacts),
            1,
        ),
        (
            "Editor mode",
            |v, s| s.update(v, |s, cx| s.set_window_mode(Mode::Editor, cx)),
            0,
        ),
    ];
    for (name, step, live) in steps {
        step(vcx, &state);
        settle(vcx);
        assert_eq!(EphemeralHtmlServer::live_count(), live, "after {name}");
        let b_live = vcx.debug_bounds("rp-art-v-html-b-html-live").is_some();
        assert_eq!(b_live, live == 1, "after {name}");
        assert!(
            vcx.debug_bounds("rp-art-v-html-a-html-live").is_none(),
            "stale sandbox"
        );
    }
    // 0 orphan sandbox Chromium processes once the artifact leaves view.
    let monitor = sage_resource_monitor::ResourceMonitor::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let chromium = monitor
            .sample()
            .processes
            .into_iter()
            .filter(|p| p.command.contains("--remote-debugging-pipe"))
            .count();
        if chromium == 0 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{chromium} orphan Chromium"
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let _ = fs::remove_dir_all(&base);
}

#[gpui::test]
fn markdown_annotation_marks_link_prose_quotes_hover_and_focus_comment(cx: &mut TestAppContext) {
    use sage_core::artifacts::{ArtifactKind, CreateAnnotationInput, CreateArtifactInput};
    use sage_domain::chat::WorkbenchWindowMode as Mode;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::shell::WorkbenchView;
    use sage_gpui::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};

    let mark_occ = |id: &str, quote: &str, occurrence: usize| AnnotationMark {
        id: id.into(),
        quote: quote.into(),
        comment: "Confirm with QA".into(),
        meta: "You · Open".into(),
        occurrence,
        kind: sage_gpui::agent::selectable_md::AnnotationMarkKind::ArtifactComment,
    };
    let mark = |quote: &str| mark_occ("a1", quote, 0);
    // (source, quote, linked source): only plain-prose occurrences become hoverable links.
    let cases = [
        (
            "Ship it Friday.",
            "it Friday",
            Some("Ship [it Friday](sage-annotation:0)."),
        ),
        (
            "`it Friday` then it Friday",
            "it Friday",
            Some("`it Friday` then [it Friday](sage-annotation:0)"),
        ),
        ("```\nit Friday\n```", "it Friday", None),
        ("See [it Friday](https://x.dev).", "it Friday", None),
        ("Ship **it** Friday", "it Friday", None),
        ("one\ntwo", "one\ntwo", None),
    ];
    for (source, quote, linked) in cases {
        let out = link_annotation_marks(source, &[mark(quote)]);
        assert_eq!(out, linked.unwrap_or(source), "{source:?}");
    }
    // Repeated quotes target their own occurrence independently, and inline code / bold / prior
    // mark links share one plain-prose counting domain across capture, linking, and highlighting.
    assert_eq!(format_selection_anchor(1, 0), "Selection · v1");
    assert_eq!(format_selection_anchor(2, 1), "Selection · v2 · #2");
    assert_eq!(occurrence_from_anchor("Selection · v1"), 0);
    assert_eq!(occurrence_from_anchor("Selection · v2 · #2"), 1);
    let rep_marks = [
        mark_occ("a1", "annotation", 0),
        mark_occ("a2", "annotation", 1),
    ];
    let rep_linked = link_annotation_marks("annotation and annotation", &rep_marks);
    assert_eq!(
        rep_linked,
        "[annotation](sage-annotation:0) and [annotation](sage-annotation:1)"
    );
    assert_eq!(
        occurrence_index_for_range(
            "[annotation](sage-annotation:0) and annotation",
            "annotation",
            36
        ),
        1
    );
    // R2 Repro 1: inline code before two plain-prose occurrences.
    let code_first = "Use `Review session` here.\n\nReview session one.\n\nReview session two.";
    let p2_pos = code_first.find("Review session one").unwrap();
    assert_eq!(
        occurrence_index_for_range(code_first, "Review session", p2_pos),
        0
    );
    let (linked_one, _) =
        link_annotation_marks_with_spans(code_first, &[mark_occ("r1", "Review session", 0)]);
    let p3_pos = linked_one.find("Review session two").unwrap();
    assert_eq!(
        occurrence_index_for_range(&linked_one, "Review session", p3_pos),
        1
    );
    let (linked_both, spans_both) = link_annotation_marks_with_spans(
        code_first,
        &[
            mark_occ("r1", "Review session", 0),
            mark_occ("r2", "Review session", 1),
        ],
    );
    assert!(linked_both.contains("Use `Review session` here."));
    assert!(linked_both.contains("[Review session](sage-annotation:0) one."));
    assert!(linked_both.contains("[Review session](sage-annotation:1) two."));
    // R2 Repro 2: bold-split text before plain-prose occurrence highlights the plain one, not bold.
    let bold_first = "**Review** session a.\n\nReview session b.";
    let b_pos = bold_first.find("Review session b").unwrap();
    assert_eq!(
        occurrence_index_for_range(bold_first, "Review session", b_pos),
        0
    );
    let (bold_linked, bold_spans) =
        link_annotation_marks_with_spans(bold_first, &[mark_occ("b1", "Review session", 0)]);
    assert!(
        bold_linked.contains("**Review** session a.\n\n[Review session](sage-annotation:0) b.")
    );
    let sliced = slice_marks_for_segment(
        &AnnotationMarks {
            marks: std::sync::Arc::new(rep_marks.to_vec()),
            on_click: std::sync::Arc::new(|_, _, _| {}),
        },
        "second annotation",
        "first annotation\n",
    );
    assert_eq!(sliced.marks.len(), 1);
    assert_eq!(sliced.marks[0].id, "a2");
    assert_eq!(sliced.marks[0].occurrence, 0);
    // Highlight-only quotes still mark the rendered text; overlapping marks never double-paint.
    let rendered = "Ship it Friday and launch";
    let marks = [
        mark("it Friday"),
        mark("Friday and"),
        mark("launch"),
        mark("absent"),
    ];
    assert_eq!(
        annotation_mark_ranges(rendered, &marks),
        vec![5..14, 19..25]
    );
    assert_eq!(mark_index_from_url("sage-annotation:3"), Some(3));
    assert_eq!(mark_index_from_url("https://sage-annotation:3"), None);

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    // Verify RenderedText::range_for_source aligns highlights with linked spans for both R2 repros.
    {
        use gpui_component::text::TextViewState;
        let tv_code = cx.new(|cx| TextViewState::markdown(&linked_both, cx));
        let tv_bold = cx.new(|cx| TextViewState::markdown(&bold_linked, cx));
        cx.run_until_parked();
        let rt_code = tv_code.read_with(cx, |tv, _| tv.rendered_text());
        let r0 = rt_code
            .range_for_source(spans_both[0].clone().unwrap())
            .unwrap();
        let r1 = rt_code
            .range_for_source(spans_both[1].clone().unwrap())
            .unwrap();
        assert!(rt_code.as_str()[r0.start..].starts_with("Review session one."));
        assert!(rt_code.as_str()[r1.start..].starts_with("Review session two."));
        let rt_bold = tv_bold.read_with(cx, |tv, _| tv.rendered_text());
        let rb = rt_bold
            .range_for_source(bold_spans[0].clone().unwrap())
            .unwrap();
        assert!(rt_bold.as_str()[rb.start..].starts_with("Review session b."));
    }
    let base = std::env::temp_dir().join(format!("sage-marks-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_id = rt.create_chat(&proj.id).unwrap();
    let quote = "Ship the Friday launch checklist";
    rt.upsert_chat_artifact(&CreateArtifactInput {
        id: "plan".into(),
        project_id: proj.id.clone(),
        chat_id: chat_id.clone(),
        turn_id: None,
        title: "Launch plan".into(),
        kind: ArtifactKind::Markdown,
        language: None,
        summary: String::new(),
        content: format!("{quote} today.\n\n{quote} tomorrow."),
        actionable: false,
        now_ms: 1000,
    })
    .unwrap();
    rt.add_artifact_annotation(&CreateAnnotationInput {
        id: "note-1".into(),
        project_id: proj.id.clone(),
        chat_id: chat_id.clone(),
        artifact_id: "plan".into(),
        version: Some(1),
        quote: quote.into(),
        anchor: "Selection · v1".into(),
        comment: "Confirm the date with QA".into(),
        now_ms: 1001,
    })
    .unwrap();
    rt.add_artifact_annotation(&CreateAnnotationInput {
        id: "note-2".into(),
        project_id: proj.id.clone(),
        chat_id: chat_id.clone(),
        artifact_id: "plan".into(),
        version: Some(1),
        quote: quote.into(),
        anchor: "Selection · v1 · #2".into(),
        comment: "Second occurrence note".into(),
        now_ms: 1002,
    })
    .unwrap();
    rt.upsert_chat_artifact(&CreateArtifactInput {
        id: "notes".into(),
        project_id: proj.id.clone(),
        chat_id: chat_id.clone(),
        turn_id: None,
        title: "Release notes".into(),
        kind: ArtifactKind::Markdown,
        language: None,
        summary: String::new(),
        content: "Keep release notes concise.".into(),
        actionable: false,
        now_ms: 1003,
    })
    .unwrap();
    rt.add_artifact_annotation(&CreateAnnotationInput {
        id: "notes-1".into(),
        project_id: proj.id.clone(),
        chat_id: chat_id.clone(),
        artifact_id: "notes".into(),
        version: Some(1),
        quote: "release notes".into(),
        anchor: "Selection · v1".into(),
        comment: "Mention migration step".into(),
        now_ms: 1004,
    })
    .unwrap();
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Mode::Agent;
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_id.clone());
        s.sidebar_collapsed = true;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Artifacts;
        s.right_pane_tabs = vec![RightPaneLens::Artifacts];
        s
    });
    let st_win = state.clone();
    let (_view, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st_win, w, cx));
    let wh = vcx.update(|w, _| w.window_handle());
    vcx.simulate_window_resize(wh, gpui::size(px(1280.0), px(720.0)));
    let target = Some(PendingArtifactFocus::Id("plan".into()));
    state.update(vcx, |s, cx| s.open_artifact_in_right_pane(target, cx));
    let settle = |vcx: &mut VisualTestContext| {
        for _ in 0..4 {
            vcx.update(|w, cx| {
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
            });
            vcx.run_until_parked();
        }
    };
    settle(vcx);

    // The quote's first line sits at the preview's top-left padding (14px, 22px lines).
    let preview = vcx.debug_bounds("rp-artifact-preview").expect("preview");
    let on_mark = preview.origin + point(px(14.0 + 40.0), px(14.0 + 11.0));
    vcx.simulate_mouse_move(on_mark, None, Modifiers::default());
    settle(vcx);
    assert!(
        vcx.debug_bounds("annotation-mark-tooltip").is_some(),
        "hovering the mark shows its comment card"
    );
    assert!(vcx.debug_bounds("rp-art-comments-drawer").is_none());
    assert!(
        vcx.debug_bounds("rp-art-send").is_some(),
        "header Send to Chat is visible while Comments drawer is closed"
    );
    vcx.simulate_click(on_mark, Modifiers::default());
    settle(vcx);
    assert!(
        vcx.debug_bounds("rp-art-comments-drawer").is_some(),
        "clicking a mark opens the Comments drawer"
    );
    assert!(
        vcx.debug_bounds("ann-focused-card").is_some()
            && vcx.debug_bounds("ann-focused-card-note-1").is_some(),
        "clicking mark #1 focuses note-1"
    );
    assert!(
        vcx.debug_bounds("rp-art-send").is_none() && vcx.debug_bounds("rp-art-ann-send").is_some(),
        "VQ2: opening Comments hides duplicate header Send CTA while drawer owns Send"
    );
    // Hovering and clicking mark #2 on paragraph 2 shows its hover card and focuses note-2.
    let on_mark_2 = preview.origin + point(px(14.0 + 40.0), px(14.0 + 42.0));
    vcx.simulate_mouse_move(on_mark_2, None, Modifiers::default());
    settle(vcx);
    assert!(
        vcx.debug_bounds("annotation-mark-tooltip").is_some(),
        "hovering mark #2 shows its comment card"
    );
    vcx.simulate_click(on_mark_2, Modifiers::default());
    settle(vcx);
    assert!(
        vcx.debug_bounds("ann-focused-card-note-2").is_some()
            && vcx.debug_bounds("ann-focused-card-note-1").is_none(),
        "clicking mark #2 must focus specifically note-2"
    );
    // Edit note-2 through the real drawer Edit -> Save UI so save_edit_artifact_annotation and
    // the serialized DB queue are exercised end to end, then verify survival after reopen.
    let edit_at = vcx
        .debug_bounds("rp-art-ann-edit-note-2")
        .expect("edit btn")
        .center();
    vcx.simulate_click(edit_at, Modifiers::default());
    settle(vcx);
    vcx.simulate_keystrokes("space u p d a t e d");
    settle(vcx);
    let save_at = vcx
        .debug_bounds("ann-edit-save")
        .expect("save btn")
        .center();
    vcx.simulate_click(save_at, Modifiers::default());
    settle(vcx);
    // Re-hovering mark #2 after an in-place edit re-renders the URL-cached tooltip from live marks.
    vcx.simulate_mouse_move(on_mark_2, None, Modifiers::default());
    settle(vcx);
    assert!(
        vcx.debug_bounds("annotation-mark-tooltip").is_some(),
        "re-hovering mark #2 after editing shows updated hover card"
    );
    // Double-clicking Send with no live harness stages feedback ONCE in composer; sending a
    // second artifact appends its block without overwriting the first artifact's staged feedback.
    let send_at = vcx.debug_bounds("rp-art-ann-send").expect("send").center();
    vcx.simulate_click(send_at, Modifiers::default());
    settle(vcx);
    // Dismiss bottom-right toasts (which occlude clicks until auto-expired/dismissed) so the
    // follow-up click genuinely reaches rp-art-ann-send instead of hitting the toast overlay.
    state.update(vcx, |s, cx| {
        assert!(
            s.toasts.iter().any(|t| t
                .message
                .contains("Added artifact feedback to chat composer")),
            "first fallback Send click must report staged-in-composer toast"
        );
        s.toasts.clear();
        cx.notify();
    });
    settle(vcx);
    vcx.simulate_click(send_at, Modifiers::default());
    settle(vcx);
    state.update(vcx, |s, cx| {
        assert!(
            s.toasts
                .iter()
                .any(|t| t.message.contains("already in the chat composer")),
            "second fallback Send click must report already-staged toast"
        );
        s.toasts.clear();
        s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id("notes".into())), cx);
    });
    settle(vcx);
    let send_b = vcx
        .debug_bounds("rp-art-ann-send")
        .or_else(|| vcx.debug_bounds("rp-art-send"))
        .expect("notes send")
        .center();
    vcx.simulate_click(send_b, Modifiers::default());
    settle(vcx);
    let (draft, chips) = state.read_with(vcx, |s, _| {
        (
            s.composer_drafts.get(&chat_id).cloned().unwrap_or_default(),
            s.composer_context_chips
                .get(&chat_id)
                .cloned()
                .unwrap_or_default(),
        )
    });
    assert!(
        draft.trim().is_empty(),
        "fallback Send must stage structured composer chips without pasting raw markdown into textarea: {draft:?}"
    );
    assert_eq!(
        chips
            .iter()
            .filter(|c| c.payload.contains("Review feedback on \"Launch plan\""))
            .count(),
        1,
        "double-clicking Send on fallback must keep artifact A staged once: {:?}",
        chips.iter().map(|c| &c.label).collect::<Vec<_>>()
    );
    assert_eq!(
        chips
            .iter()
            .filter(|c| c.payload.contains("Review feedback on \"Release notes\""))
            .count(),
        1,
        "sending artifact B on fallback must append without replacing artifact A: {:?}",
        chips.iter().map(|c| &c.label).collect::<Vec<_>>()
    );
    // Poll briefly for the background SQLite persist queue to flush, then reopen BackendRuntime
    // and rebuild WorkbenchView to confirm both occurrence marks and the edit survive restart.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let reopened = loop {
        let reopened = BackendRuntime::open_in(profile.clone()).unwrap();
        let loaded = reopened
            .read_artifact_with_versions(&proj.id, &chat_id, "plan", None)
            .unwrap();
        assert_eq!(
            loaded.unresolved_annotations.len(),
            2,
            "composer fallback must not prematurely resolve open annotations"
        );
        if loaded
            .annotations
            .iter()
            .any(|a| a.id == "note-2" && a.comment == "Second occurrence note updated")
        {
            assert_eq!(
                loaded
                    .annotations
                    .iter()
                    .find(|a| a.id == "note-2")
                    .unwrap()
                    .anchor,
                "Selection · v1 · #2"
            );
            break reopened;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "UI edit did not persist to SQLite: {:?}",
            loaded.annotations
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    let state2 = cx.new(|_| {
        let mut s = WorkbenchState::new(reopened);
        s.window_mode = Mode::Agent;
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_id.clone());
        s.sidebar_collapsed = true;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Artifacts;
        s.right_pane_tabs = vec![RightPaneLens::Artifacts];
        s
    });
    let st_win2 = state2.clone();
    let (_view2, vcx2) = cx.add_window_view(move |w, cx| WorkbenchView::new(st_win2, w, cx));
    let wh2 = vcx2.update(|w, _| w.window_handle());
    vcx2.simulate_window_resize(wh2, gpui::size(px(1280.0), px(720.0)));
    state2.update(vcx2, |s, cx| {
        s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id("plan".into())), cx);
    });
    settle(vcx2);
    let preview2 = vcx2.debug_bounds("rp-artifact-preview").expect("preview2");
    let mark1_2 = preview2.origin + point(px(14.0 + 40.0), px(14.0 + 11.0));
    let mark2_2 = preview2.origin + point(px(14.0 + 40.0), px(14.0 + 42.0));
    vcx2.simulate_click(mark1_2, Modifiers::default());
    settle(vcx2);
    assert!(vcx2.debug_bounds("ann-focused-card-note-1").is_some());
    vcx2.simulate_click(mark2_2, Modifiers::default());
    settle(vcx2);
    assert!(
        vcx2.debug_bounds("ann-focused-card-note-2").is_some()
            && vcx2.debug_bounds("ann-focused-card-note-1").is_none(),
        "rebuilt WorkbenchView after restart must restore both occurrence marks"
    );
    let _ = fs::remove_dir_all(&base);
}

#[gpui::test]
fn narrow_html_header_keeps_switcher_readable_and_opens_menu(cx: &mut TestAppContext) {
    use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
    use sage_domain::chat::WorkbenchWindowMode as Mode;
    use sage_gpui::mermaid::viewers::EphemeralHtmlServer;
    use sage_gpui::runtime::BackendRuntime;
    use sage_gpui::shell::WorkbenchView;
    use sage_gpui::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};

    let _sandbox = HTML_SANDBOX.lock().unwrap_or_else(|e| e.into_inner());
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-narrow-{}", uuid::Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_id = rt.create_chat(&proj.id).unwrap();
    // A Markdown sibling plus an HTML artifact at v2: switcher chevron, version pill, Diff segment.
    let arts = [
        ("doc", ArtifactKind::Markdown, "# Overview seams plan"),
        (
            "page",
            ArtifactKind::Html,
            "<html><body><p>v1</p></body></html>",
        ),
        (
            "page",
            ArtifactKind::Html,
            "<html><body><p>v2</p></body></html>",
        ),
    ];
    for (i, (id, kind, content)) in arts.into_iter().enumerate() {
        rt.upsert_chat_artifact(&CreateArtifactInput {
            id: id.into(),
            project_id: proj.id.clone(),
            chat_id: chat_id.clone(),
            turn_id: None,
            title: format!("Overview Popover {id} Prototype"),
            kind,
            language: None,
            summary: String::new(),
            content: content.into(),
            actionable: false,
            now_ms: 1000 + i as i64,
        })
        .unwrap();
    }
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Mode::Agent;
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_id.clone());
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Artifacts;
        s.right_pane_tabs = vec![RightPaneLens::Artifacts];
        s
    });
    let st_win = state.clone();
    let (_view, vcx) = cx.add_window_view(move |w, cx| WorkbenchView::new(st_win, w, cx));
    let wh = vcx.update(|w, _| w.window_handle());
    let settle = |vcx: &mut VisualTestContext| {
        for _ in 0..4 {
            vcx.update(|w, cx| {
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
            });
            vcx.run_until_parked();
        }
    };
    let click = |vcx: &mut VisualTestContext, sel: &'static str| {
        let at = vcx.debug_bounds(sel).expect(sel).center();
        vcx.simulate_click(at, Modifiers::default());
        settle(vcx);
    };
    state.update(vcx, |s, cx| {
        s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id("page".into())), cx);
    });
    vcx.simulate_window_resize(wh, gpui::size(px(946.0), px(1040.0)));
    // Sidebar collapsed (~420px pane), open (~295px), and collapsed again: the header re-tiers
    // from the newly painted width with no other input.
    for (collapsed, ultra) in [(true, false), (false, true), (true, false)] {
        state.update(vcx, |s, cx| {
            s.sidebar_collapsed = collapsed;
            cx.notify();
        });
        settle(vcx);
        let pane = vcx
            .debug_bounds("rp-art-v-page-html-live")
            .expect("HTML preview");
        let pane_w = f32::from(pane.size.width);
        assert!((280.0..440.0).contains(&pane_w), "pane width {pane_w}");
        let sel = vcx.debug_bounds("rp-art-selector").expect("switcher");
        assert!(f32::from(sel.size.width) >= 50.0, "{pane_w}px: {sel:?}");
        assert_eq!(vcx.debug_bounds("rp-art-version-pill").is_none(), ultra);
        click(vcx, "rp-art-selector");
        assert!(vcx.debug_bounds("rp-art-selector-menu-header").is_some());
        let menu = vcx.debug_bounds("rp-art-menu-Selector").expect("menu");
        assert!(
            menu.right() <= pane.right() && menu.left() >= pane.left(),
            "{menu:?}"
        );
        click(vcx, "rp-art-selector");
        if ultra {
            // Version history stays reachable from `Copy ⌄`.
            click(vcx, "rp-art-export-toggle");
            click(vcx, "rp-art-export-versions");
            assert!(vcx.debug_bounds("rp-art-versions-menu").is_some());
            vcx.simulate_keystrokes("escape");
            settle(vcx);
        }
    }
    state.update(vcx, |s, cx| s.set_window_mode(Mode::Editor, cx));
    settle(vcx);
    assert_eq!(EphemeralHtmlServer::live_count(), 0, "sandbox released");
    let _ = fs::remove_dir_all(&base);
}
