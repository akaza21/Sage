use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageActivityId, SageAgentSessionId,
    SageItemId, SageTurnId,
};
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState};
use sage_acp_store::{
    ItemContent, ItemOrigin, ItemProjection, SubagentPresentationOrigin, ToolPresentation,
    TurnProjection,
};
use sage_domain::chat::{AgentChatSplit, WorkbenchWindowMode};
use sage_domain::resource::ResourceRef;
use sage_gpui_chat::agent::md_links::handle_markdown_link_click;
use sage_gpui_core::state::{EditorTabKind, WorkbenchState};
use sage_gpui_shell::shell::WorkbenchView;
use sage_ui_model::EditorChatPopoverMode;
use sage_workbench_store::{
    CreateSubthreadInput, CreateSubthreadOutcome, ToolTurnDisplay, WaitReason, WakeMode,
    WorkspaceMode, create_delegated_subthread,
};

use crate::editor_steps::wait_until;
use crate::project_with_chat::ProjectWithChat;

fn draw(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn open_window<'a>(
    at: &ProjectWithChat,
    cx: &'a mut TestAppContext,
) -> (Entity<WorkbenchState>, &'a mut VisualTestContext) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let sources = at.folder.join("repo/src");
    std::fs::create_dir(&sources).unwrap();
    std::fs::write(sources.join("sample.rs"), "fn one() {}\n").unwrap();
    let state = cx.new(|_| WorkbenchState::new(at.runtime.clone()));
    state.update(cx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.select_chat_in_project(&at.project.id, at.chat.clone(), cx);
    });
    let shown = state.clone();
    let (_, vcx) = cx.add_window_view(|window, cx| WorkbenchView::new(shown, window, cx));
    vcx.simulate_resize(size(px(1280.0), px(720.0)));
    draw(vcx);
    (state, vcx)
}

fn follow_link(state: &Entity<WorkbenchState>, vcx: &mut VisualTestContext) {
    vcx.update(|_, cx| handle_markdown_link_click("src/sample.rs#L1", state, cx));
    wait_until(vcx, "the linked file", |vcx| {
        state.read_with(vcx, |s, _| s.window_mode == WorkbenchWindowMode::Editor)
    });
    draw(vcx);
}

#[gpui::test]
fn a_linked_file_opens_and_back_returns_to_its_chat(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let other = at.runtime.create_chat(&at.project.id).unwrap();
    let (state, vcx) = open_window(&at, cx);
    state.update(vcx, |s, cx| {
        s.split_chats = Some(AgentChatSplit {
            project_id: at.project.id.clone(),
            primary_chat_id: at.chat.clone(),
            secondary_chat_id: other.clone(),
            split_percent: 50,
        });
        s.active_chat_id = Some(other.clone());
        cx.notify();
    });
    draw(vcx);
    for way_back in ["the button", "the keyboard"] {
        follow_link(&state, vcx);
        state.read_with(vcx, |s, _| {
            assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
            assert!(matches!(
                &s.editor_tabs[0].kind,
                EditorTabKind::File { resource, .. } if resource.relative_path == "src/sample.rs"
            ));
        });
        if way_back == "the button" {
            let back = vcx.debug_bounds("editor-back-to-chat").unwrap().center();
            vcx.simulate_click(back, Modifiers::default());
        } else {
            vcx.simulate_keystrokes("alt-left");
        }
        draw(vcx);
        state.read_with(vcx, |s, _| {
            assert_eq!(s.window_mode, WorkbenchWindowMode::Agent, "{way_back}");
            assert_eq!(s.active_chat_id.as_ref(), Some(&other), "{way_back}");
            assert!(s.split_chats.is_some(), "{way_back}");
        });
    }
}

#[gpui::test]
fn text_for_the_chat_beside_a_file_stays_in_its_draft(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let (state, vcx) = open_window(&at, cx);
    follow_link(&state, vcx);
    let draft = |vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| s.composer_drafts.get(&at.chat).cloned())
    };
    vcx.simulate_keystrokes("ctrl-alt-b");
    draw(vcx);
    assert!(vcx.debug_bounds("editor-chat").is_some());
    vcx.simulate_input("why this");
    draw(vcx);
    assert_eq!(draft(vcx).as_deref(), Some("why this"));

    vcx.simulate_keystrokes("ctrl-alt-b");
    draw(vcx);
    assert!(vcx.debug_bounds("editor-chat").is_none());
    vcx.simulate_input("x");
    draw(vcx);
    assert_eq!(draft(vcx).as_deref(), Some("why this"));

    state.update(vcx, |s, cx| {
        let file = ResourceRef {
            root_id: at.project.roots[0].id.clone(),
            relative_path: "src/sample.rs".into(),
        };
        s.set_editor_chat_mode(EditorChatPopoverMode::Pill, cx);
        s.add_file_to_editor_chat(&file, cx);
    });
    draw(vcx);
    assert_eq!(draft(vcx).as_deref(), Some("why this @src/sample.rs "));
}

#[gpui::test]
fn the_panel_comes_out_from_behind_a_chat_in_a_narrow_window(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let (state, vcx) = open_window(&at, cx);
    follow_link(&state, vcx);
    vcx.simulate_resize(size(px(720.0), px(720.0)));
    let toggle = |vcx: &mut VisualTestContext| {
        state.update(vcx, |s, cx| s.toggle_terminal(cx));
        draw(vcx);
        vcx.debug_bounds("editor-panel").is_some()
    };
    assert!(toggle(vcx));
    state.update(vcx, |s, cx| {
        s.set_editor_chat_mode(EditorChatPopoverMode::Docked, cx);
    });
    draw(vcx);
    assert!(vcx.debug_bounds("editor-panel").is_none());
    assert!(toggle(vcx), "shown again");
    let terminal_has_keyboard = vcx.update(|window, cx| {
        let view = window.root::<WorkbenchView>().flatten().unwrap();
        let terminal = view.read(cx).terminal_focus_handle(cx);
        terminal.is_focused(window)
    });
    assert!(terminal_has_keyboard);
    assert!(!toggle(vcx), "closed");
}

#[gpui::test]
fn a_request_to_start_another_agent_shows_in_folded_work(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let (state, vcx) = open_window(&at, cx);
    let child = state.update(vcx, |s, cx| {
        let created = create_delegated_subthread(
            s.runtime.engine().database(),
            CreateSubthreadInput {
                project_id: &at.project.id,
                parent_chat_id: &at.chat,
                parent_turn_id: None,
                title: "Review",
                initial_prompt: "Read the diff",
                role: "review",
                binding_id: Some("pi-rpc"),
                model_id: None,
                effort: None,
                access_mode: "readOnly",
                workspace_mode: WorkspaceMode::ReadOnly,
                wake_mode: WakeMode::Always,
                wait_reason: Some(WaitReason::SpawnApproval),
                client_request: None,
            },
            |_| "{}".into(),
        );
        let CreateSubthreadOutcome::Created(child) = created.unwrap() else {
            panic!("the child was not created");
        };
        let child = child.child_chat_id;
        s.transcript_display.tool_turn_display = ToolTurnDisplay::Collapsed;
        s.transcript_display.collapse_completed_tool_turns = true;

        let session = SageAgentSessionId::parse("session").unwrap();
        let turn = SageTurnId::parse("turn").unwrap();
        let loaded = s.chat_pages.get_mut(&at.chat).unwrap();
        let item = ItemProjection {
            id: SageItemId::parse("item").unwrap(),
            project_id: loaded.page.project_id.clone(),
            chat_id: loaded.page.chat_id.clone(),
            session_id: session.clone(),
            turn_id: turn.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: 1,
            origin: ItemOrigin::Primary,
            activity_id: None,
            lifecycle: ItemLifecycle::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 1,
            updated_at: 2,
            terminal_at: Some(2),
            tool_state: Some(ToolState::Completed),
            content: ItemContent::ToolCall {
                presentation: ToolPresentation::Subagent {
                    label: SafeText::new("label", "Review").unwrap(),
                    activity_id: Some(SageActivityId::parse(child.clone()).unwrap()),
                    task_lifecycle: None,
                    origin: SubagentPresentationOrigin::SageRun,
                },
                input_summary: None,
                output_summary: None,
            },
        };
        let turn = TurnProjection {
            conversation_target: true,
            attached_context: Vec::new(),
            session_action: None,
            command: None,
            access_mode: None,
            id: turn,
            session_id: session,
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: 1,
            state: TurnState::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 1,
            updated_at: 2,
            terminal_at: Some(2),
            usage: None,
            terminal_reason: None,
            items: BoundedVec::new("items", vec![item]).unwrap(),
            activities: BoundedVec::default(),
            browser_operations: BoundedVec::default(),
            browser_operations_collapsed: 0,
            session_activities: Vec::new(),
            has_file_checkpoint: false,
        };
        std::sync::Arc::make_mut(&mut loaded.page).turns =
            BoundedVec::new("turns", vec![turn]).unwrap();
        loaded.view = loaded.cache.apply_page_shared(&loaded.page);
        s.refresh_delegated_subthreads(&at.project.id, &at.chat);
        s.projection_revision += 1;
        cx.notify();
        child
    });
    draw(vcx);
    let card = format!("f1-spawn-card-{child}").leak();
    assert!(vcx.debug_bounds(card).is_some());
}
