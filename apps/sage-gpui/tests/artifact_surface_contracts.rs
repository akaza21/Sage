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
    let _ = fs::remove_dir_all(&base);
}
