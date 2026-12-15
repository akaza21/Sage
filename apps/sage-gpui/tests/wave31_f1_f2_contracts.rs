//! Wave 31 F1 & F2 contract tests:
//! 1. F2: Subagent navigation lives in the pane header breadcrumb with the subagent's own harness
//!    icon, nested stack + `…` overflow past 3 levels, Escape / Alt+Left popping one level, and
//!    clicking the chat crumb restoring the parent chat and its exact scroll position.
//! 2. F1: Clicking any file link in an Agent chat opens a File tab in Editor mode (at the target
//!    line) with a `BackButton` control labelled with the chat title; clicking Back or Alt+Left
//!    restores Agent mode, the same chat (and split slot), and the same scroll offset; entering
//!    Editor directly shows no Back control.
//! 3. Rule 8 & `BackButton` single-source policy: obsolete right-pane file viewer & in-body
//!    subagent chrome are gone, and `back_button.rs` is the sole back-navigation icon owner.

use std::path::{Path, PathBuf};

use gpui::{
    AppContext as _, IntoElement, ParentElement as _, Styled as _, TestAppContext,
    VisualTestContext, div, px,
};
use sage_acp_protocol::codex_protocol::{
    ChildItem, ChildTextRole, ChildTranscriptSnapshot, ChildTurn,
};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageItemId, SageTurnId,
};
use sage_acp_protocol::intent::{NormalizedPayload, ToolCategory, ToolExecution};
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState};
use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection, TextRole, TurnProjection};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessBrand;
use sage_gpui::agent::{
    MAX_INLINE_SUBAGENT_CRUMBS, compute_breadcrumb_crumbs, md_links::handle_markdown_link_click,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    ChatScrollMemory, EditorTabKind, LoadedChat, SubagentTranscriptRequest, WorkbenchState,
};
use sage_ui_model::ChatViewModelCache;
use uuid::Uuid;

struct Wave31Host(gpui::Entity<WorkbenchView>);

impl gpui::Render for Wave31Host {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().w(px(1280.0)).h(px(720.0)).child(self.0.clone())
    }
}

fn draw_settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn seed_long_chat_page(
    rt: &BackendRuntime,
    proj_id: &str,
    chat_id: &str,
    title: &str,
) -> LoadedChat {
    let mut page = rt.load_chat_page(proj_id, chat_id).expect("load chat page");
    page.title = SafeText::new("title", title).expect("title");
    let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();
    let para = "Long transcript paragraph for scroll preservation testing across F1 and F2 navigation transitions. ".repeat(14);
    let mut turns = Vec::new();
    for ord in 1..=6u64 {
        let tid = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
        let iid = SageItemId::parse(Uuid::new_v4().to_string()).unwrap();
        turns.push(TurnProjection {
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
            created_at: (ord as i64) * 1000,
            updated_at: (ord as i64) * 1000 + 500,
            terminal_at: Some((ord as i64) * 1000 + 500),
            usage: None,
            terminal_reason: None,
            items: BoundedVec::new(
                "items",
                vec![ItemProjection {
                    id: iid,
                    project_id: page.project_id.clone(),
                    chat_id: page.chat_id.clone(),
                    session_id: sid.clone(),
                    turn_id: tid,
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                    ordinal: 1,
                    origin: ItemOrigin::Primary,
                    activity_id: None,
                    lifecycle: ItemLifecycle::Completed,
                    revision: EntityRevision::new(1).unwrap(),
                    created_at: (ord as i64) * 1000,
                    updated_at: (ord as i64) * 1000 + 500,
                    terminal_at: Some((ord as i64) * 1000 + 500),
                    tool_state: None,
                    content: ItemContent::Text {
                        role: TextRole::Assistant,
                        text: SafeText::new("text", format!("## Section {ord}\n\n{para}")).unwrap(),
                        phase: None,
                    },
                }],
            )
            .unwrap(),
            activities: BoundedVec::default(),
            browser_operations: BoundedVec::default(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
        });
    }
    turns.reverse();
    page.turns = BoundedVec::new("turns", turns).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    LoadedChat { page, cache, view }
}

fn setup_workspace(
    cx: &mut TestAppContext,
) -> (
    PathBuf,
    gpui::Entity<WorkbenchState>,
    String,
    String,
    String,
) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let base = std::env::temp_dir().join(format!("sage-w31-{}", Uuid::new_v4()));
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(
        repo.join("src/sample.rs"),
        "fn line_1() {}\nfn line_2() {}\nfn line_3() {}\nfn line_4() {}\n",
    )
    .unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat_a = rt.create_chat(&proj.id).unwrap();
    let chat_b = rt.create_chat(&proj.id).unwrap();
    let loaded_a = seed_long_chat_page(&rt, &proj.id, &chat_a, "Rust File And Folder Analysis");
    let loaded_b = seed_long_chat_page(&rt, &proj.id, &chat_b, "Secondary Split Thread");
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt);
        s.window_mode = WorkbenchWindowMode::Agent;
        s.active_project = Some(proj.clone());
        s.active_chat_id = Some(chat_a.clone());
        s.sidebar_collapsed = true;
        s.chat_pages.insert(chat_a.clone(), loaded_a);
        s.chat_pages.insert(chat_b.clone(), loaded_b);
        s
    });
    (base, state, proj.id, chat_a, chat_b)
}

#[gpui::test]
fn f2_subagent_header_breadcrumb_nested_overflow_and_scroll_restore(cx: &mut TestAppContext) {
    assert_eq!(MAX_INLINE_SUBAGENT_CRUMBS, 3);
    assert_eq!(compute_breadcrumb_crumbs(1), (None, vec![0]));
    assert_eq!(compute_breadcrumb_crumbs(3), (None, vec![0, 1, 2]));
    assert_eq!(compute_breadcrumb_crumbs(4), (Some(0..2), vec![2, 3]));
    assert_eq!(compute_breadcrumb_crumbs(5), (Some(0..3), vec![3, 4]));

    let (base, state, _pid, chat_a, _chat_b) = setup_workspace(cx);
    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| Wave31Host(cx.new(|cx| WorkbenchView::new(st_win, w, cx))));
    draw_settle(vcx);

    // Record a deliberate mid-transcript scroll position before opening a subagent.
    let target_scroll_y = -240.0_f32;
    vcx.update(|_, cx| {
        ChatScrollMemory::record(&chat_a, target_scroll_y, false, cx);
    });

    state.update(vcx, |s, cx| {
        s.open_subagent_transcript(
            SubagentTranscriptRequest {
                parent_chat_id: chat_a.clone(),
                item_id: "item-sub-1".into(),
                child_thread_id: "child-1".into(),
                role_label: "App RS File Counter".into(),
                harness_id: Some("claude-code-sdk".into()),
                brand: Some(HarnessBrand::Claude),
                model: Some("claude-sonnet".into()),
            },
            cx,
        );
        // Seed a real child transcript snapshot with user prompt, tool call, and markdown answer.
        if let Some(frame) = s.subagent_stack.last_mut() {
            frame.loading = false;
            frame.error = None;
            frame.snapshot = Some(ChildTranscriptSnapshot {
                child_thread_id: "child-1".into(),
                parent_thread_id: "parent-1".into(),
                retention_limited: false,
                turns: vec![ChildTurn {
                    id: "ct-1".into(),
                    status: "completed".into(),
                    items: vec![
                        ChildItem {
                            id: "ci-1".into(),
                            role: Some(ChildTextRole::User),
                            observed_sequence: Some(1),
                            lifecycle: ItemLifecycle::Completed,
                            tool_state: None,
                            payload: NormalizedPayload::Text {
                                text: SafeText::new("text", "Count files in src/").unwrap(),
                                phase: None,
                            },
                        },
                        ChildItem {
                            id: "ci-2".into(),
                            role: None,
                            observed_sequence: Some(2),
                            lifecycle: ItemLifecycle::Completed,
                            tool_state: Some(ToolState::Completed),
                            payload: NormalizedPayload::ToolCall {
                                category: ToolCategory::List,
                                label: SafeText::new("label", "List src").unwrap(),
                                input_summary: None,
                                output_summary: None,
                                locations: BoundedVec::default(),
                                command_activity: Default::default(),
                                execution: ToolExecution::default(),
                            },
                        },
                        ChildItem {
                            id: "ci-3".into(),
                            role: Some(ChildTextRole::Assistant),
                            observed_sequence: Some(3),
                            lifecycle: ItemLifecycle::Completed,
                            tool_state: None,
                            payload: NormalizedPayload::Text {
                                text: SafeText::new("text", "**Found 1 file** in `src/`.").unwrap(),
                                phase: None,
                            },
                        },
                    ],
                }],
            });
        }
    });
    draw_settle(vcx);

    state.read_with(vcx, |s, _| {
        assert_eq!(s.subagent_stack.len(), 1);
        assert_eq!(
            s.subagent_stack[0].harness_id.as_deref(),
            Some("claude-code-sdk")
        );
        assert_eq!(s.subagent_stack[0].brand, Some(HarnessBrand::Claude));
        assert_eq!(
            s.subagent_stack[0].saved_parent_scroll_y,
            Some(target_scroll_y)
        );
    });
    assert!(
        vcx.debug_bounds("hdr-crumb-chat-primary").is_some(),
        "F2: parent chat crumb must render in pane header"
    );
    assert!(
        vcx.debug_bounds("hdr-crumb-sub-primary-0").is_some(),
        "F2: subagent crumb must render in pane header"
    );
    assert!(
        vcx.debug_bounds("subagent-transcript-scroll").is_some(),
        "F2: read-only subagent transcript scroll area must mount"
    );

    // Push 3 more nested subagents (total 4) -> overflow "…" control appears past 3 levels.
    for (idx, (child_id, role, brand)) in [
        ("child-2", "AST Scanner", HarnessBrand::Codex),
        ("child-3", "Symbol Indexer", HarnessBrand::Antigravity),
        ("child-4", "Leaf Verifier", HarnessBrand::Claude),
    ]
    .into_iter()
    .enumerate()
    {
        state.update(vcx, |s, cx| {
            s.open_subagent_transcript(
                SubagentTranscriptRequest {
                    parent_chat_id: chat_a.clone(),
                    item_id: format!("item-sub-{}", idx + 2),
                    child_thread_id: child_id.into(),
                    role_label: role.into(),
                    harness_id: None,
                    brand: Some(brand),
                    model: None,
                },
                cx,
            );
        });
    }
    draw_settle(vcx);
    assert!(
        vcx.debug_bounds("hdr-crumb-overflow-primary").is_some(),
        "F2: >3 nested subagent levels must show overflow ellipsis crumb"
    );

    // Alt+Left (`navigate_back`) pops one level (4 -> 3).
    state.update(vcx, |s, cx| s.navigate_back(cx));
    draw_settle(vcx);
    assert_eq!(state.read_with(vcx, |s, _| s.subagent_stack.len()), 3);

    // Clicking the parent chat crumb returns to depth 0 and restores parent scroll offset.
    state.update(vcx, |s, cx| s.truncate_subagent_stack(0, cx));
    draw_settle(vcx);
    assert!(state.read_with(vcx, |s, _| s.subagent_stack.is_empty()));
    let restored = vcx.read(|cx| ChatScrollMemory::last_for_chat(&chat_a, cx));
    assert!(
        restored.is_some_and(|m| (m.scroll_y - target_scroll_y).abs() <= 2.0 && !m.following),
        "F2: returning to parent chat via header crumb must restore saved scroll (got {restored:?})"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn f1_file_links_open_editor_with_back_to_chat_and_scroll_restore(cx: &mut TestAppContext) {
    let (base, state, pid, chat_a, chat_b) = setup_workspace(cx);
    // Put chat_a + chat_b into a split with secondary (chat_b) active so we also test split return.
    state.update(cx, |s, cx| {
        s.split_chats = Some(sage_domain::chat::AgentChatSplit {
            project_id: pid.clone(),
            primary_chat_id: chat_a.clone(),
            secondary_chat_id: chat_b.clone(),
            split_percent: 50,
        });
        s.active_chat_id = Some(chat_b.clone());
        cx.notify();
    });

    let st_win = state.clone();
    let (_host, vcx) =
        cx.add_window_view(move |w, cx| Wave31Host(cx.new(|cx| WorkbenchView::new(st_win, w, cx))));
    draw_settle(vcx);

    let saved_y = -185.0_f32;
    vcx.update(|_, cx| {
        ChatScrollMemory::record(&chat_b, saved_y, false, cx);
    });

    // Click a Markdown file link with a line number from Agent mode.
    vcx.update(|_, cx| {
        handle_markdown_link_click("src/sample.rs#L3", &state, cx);
    });
    draw_settle(vcx);

    state.read_with(vcx, |s, _| {
        assert_eq!(
            s.window_mode,
            WorkbenchWindowMode::Editor,
            "F1: file link click must switch to Editor mode"
        );
        let tab = s
            .editor_tabs
            .iter()
            .find(|t| s.active_editor_tab_id.as_deref() == Some(t.id.as_str()))
            .expect("F1: active File tab must open");
        assert!(
            matches!(&tab.kind, EditorTabKind::File { resource, .. } if resource.relative_path == "src/sample.rs"),
            "F1: opened tab must be a File tab for src/sample.rs"
        );
        let origin = s.editor_origin.as_ref().expect("F1: origin chat recorded");
        assert_eq!(origin.chat_id, chat_b);
        assert_eq!(origin.chat_title, "Secondary Split Thread");
        assert!(origin.split_secondary);
        assert_eq!(origin.scroll_y, Some(saved_y));
    });
    let back_bounds = vcx
        .debug_bounds("editor-back-to-chat")
        .expect("F1: BackButton must appear in Editor tab strip when opened from a chat");
    let icon_bounds = vcx
        .debug_bounds("editor-back-to-chat-icon")
        .expect("BackButton icon bounds");
    let label_bounds = vcx
        .debug_bounds("editor-back-to-chat-label")
        .expect("BackButton label bounds");
    assert!(
        (f32::from(back_bounds.size.height) - 28.0).abs() <= 0.5,
        "BackButton canonical height must be 28px (got {:?})",
        back_bounds.size.height
    );
    let icon_mid_y = f32::from(icon_bounds.origin.y) + f32::from(icon_bounds.size.height) * 0.5;
    let label_mid_y = f32::from(label_bounds.origin.y) + f32::from(label_bounds.size.height) * 0.5;
    assert!(
        (icon_mid_y - label_mid_y).abs() <= 0.5,
        "BackButton icon midline ({icon_mid_y}) must align optically with label midline ({label_mid_y})"
    );

    // Alt+Left (`navigate_back`) returns to Agent mode, same chat, same split, same scroll offset.
    state.update(vcx, |s, cx| s.navigate_back(cx));
    draw_settle(vcx);
    state.read_with(vcx, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
        assert_eq!(s.active_chat_id.as_deref(), Some(chat_b.as_str()));
        assert!(s.editor_origin.is_none());
        assert!(
            s.split_chats
                .as_ref()
                .is_some_and(|sp| sp.secondary_chat_id == chat_b)
        );
    });
    let restored = vcx.read(|cx| ChatScrollMemory::last_for_chat(&chat_b, cx));
    assert!(
        restored.is_some_and(|m| (m.scroll_y - saved_y).abs() <= 2.0 && !m.following),
        "F1: Back to chat must restore scroll offset (got {restored:?})"
    );

    // Entering Editor mode directly shows NO Back-to-chat control.
    state.update(vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
    });
    draw_settle(vcx);
    assert!(state.read_with(vcx, |s, _| s.editor_origin.is_none()));
    assert!(
        vcx.debug_bounds("editor-back-to-chat").is_none(),
        "F1: entering Editor directly must NOT render Back-to-chat control"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn wave31_rule8_deletions_and_back_button_single_source_policy() {
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for deleted in [
        "agent/right_pane/file_peek.rs",
        "agent/right_pane/file_peek_body.rs",
        "agent/right_pane/file_peek_menus.rs",
    ] {
        assert!(
            !src_root.join(deleted).exists(),
            "Rule 8: obsolete file viewer module {deleted} must be deleted"
        );
    }

    let forbidden = [
        "FilePeekContent",
        "peek_file_in_right_pane",
        "RightPaneLens::File,",
        "RightPaneLens::File =>",
        "RightPaneLens::File)",
        "subagent-back-top",
        "subagent-back-foot",
        "Subagent transcript · Read-only",
    ];
    // Non-back-navigation icon usages (history arrows, prev/next find/review/pagination/lightbox,
    // narrow popover submenu row). Every back-to-parent/view control MUST live in back_button.rs.
    let allowed_left_icon_files = [
        "back_button.rs",
        "browser/toolbar.rs",
        "shell/titlebar.rs",
        "editor/code_tab_find.rs",
        "editor/review_bar.rs",
        "settings/data_ops.rs",
        "shell/lightbox.rs",
        "agent/sidebar/chat_menu.rs",
    ];

    let mut stack = vec![src_root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let rel = path
                .strip_prefix(&src_root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&path).expect("read rust file");
            for pat in forbidden {
                assert!(
                    !text.contains(pat),
                    "Rule 8 violation: {rel} still contains superseded symbol `{pat}`"
                );
            }
            if (text.contains("IconName::ChevronLeft") || text.contains("IconName::ArrowLeft"))
                && !allowed_left_icon_files.contains(&rel.as_str())
            {
                panic!(
                    "BackButton policy violation: {rel} uses IconName::ChevronLeft/ArrowLeft directly instead of crate::back_button::BackButton"
                );
            }
        }
    }
}
