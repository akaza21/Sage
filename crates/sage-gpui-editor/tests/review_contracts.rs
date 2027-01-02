use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::{contract::*, intent::*, lifecycle::*};
use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection, ToolPresentation, TurnProjection};
use sage_domain::resource::ResourceRef;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_editor::editor::review_bar::{review_bar_nav_state, step_to_review_file};

mod project_with_chat;

use self::project_with_chat::ProjectWithChat;

fn turn(
    (project, chat): (&str, &str),
    number: u64,
    state: TurnState,
    files: &[&ResourceRef],
) -> TurnProjection {
    let runtime_epoch = RuntimeEpoch::new(1).unwrap();
    let revision = EntityRevision::new(1).unwrap();
    let session_id = SageAgentSessionId::parse("session").unwrap();
    let id = SageTurnId::parse(format!("turn-{number}")).unwrap();
    let resources: Vec<_> = files
        .iter()
        .map(|file| SafeResourceLocation::Resource {
            resource: SafeResourceRef {
                root_id: SageRootId::parse(file.root_id.as_str()).unwrap(),
                relative_path: SafeText::new("path", file.relative_path.as_str()).unwrap(),
            },
        })
        .collect();
    let items = (!resources.is_empty())
        .then(|| ItemProjection {
            id: SageItemId::parse(format!("item-{number}")).unwrap(),
            project_id: SageProjectId::parse(project).unwrap(),
            chat_id: SageChatId::parse(chat).unwrap(),
            session_id: session_id.clone(),
            turn_id: id.clone(),
            runtime_epoch,
            ordinal: 1,
            origin: ItemOrigin::Primary,
            activity_id: None,
            lifecycle: ItemLifecycle::Completed,
            revision,
            created_at: 1,
            updated_at: 1,
            terminal_at: Some(2),
            tool_state: Some(ToolState::Completed),
            content: ItemContent::ToolCall {
                presentation: ToolPresentation::Edit {
                    label: SafeText::new("l", "Edit").unwrap(),
                    resources: BoundedVec::new("res", resources).unwrap(),
                    additions: Some(2),
                    deletions: Some(1),
                    preview_hunk: None,
                },
                input_summary: None,
                output_summary: None,
            },
        })
        .into_iter()
        .collect();
    TurnProjection {
        conversation_target: false,
        attached_context: vec![],
        session_action: None,
        command: None,
        access_mode: None,
        id,
        session_id,
        runtime_epoch,
        ordinal: number,
        state,
        revision,
        created_at: 1,
        updated_at: 1,
        terminal_at: (state == TurnState::Completed).then_some(2),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: vec![],
        has_file_checkpoint: false,
    }
}

#[gpui::test]
fn a_review_stays_on_its_answer_or_follows_the_newest(cx: &mut TestAppContext) {
    use TurnState::{Completed, Running};
    let at = ProjectWithChat::new();
    let (runtime, project, chat) = (&at.runtime, &at.project.id, &at.chat);
    let second = at.folder.join("second");
    std::fs::create_dir(&second).unwrap();
    let roots = runtime.add_project_root(project, &second).unwrap().roots;
    let file = |root: usize, path: &str| ResourceRef {
        root_id: roots[root].id.clone(),
        relative_path: path.into(),
    };
    let (old, new, end) = (file(0, "old.rs"), file(1, "new.rs"), file(0, "end.rs"));
    let (lib, second_lib) = (file(0, "src/lib.rs"), file(1, "src/lib.rs"));
    let answer =
        |number, state, files: &[&ResourceRef]| turn((project, chat), number, state, files);
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let show = |s: &mut WorkbenchState, turns, cx: &mut gpui::Context<WorkbenchState>| {
        let mut page = runtime.load_chat_page(project, chat).unwrap();
        page.turns = BoundedVec::new("turns", turns).unwrap();
        s.apply_chat_page_update(project, chat, page, true, cx);
    };
    let reviewed = |s: &WorkbenchState| {
        let review = s.editor_review.session.as_ref().unwrap();
        (review.turn_id.clone().unwrap(), review.turn_pinned)
    };
    let steps = |s: &WorkbenchState| {
        let nav = review_bar_nav_state(s, s.editor_review.session.as_ref().unwrap());
        (nav.counter, nav.next)
    };
    state.update(cx, |s, cx| {
        s.select_chat_in_project(project, chat.clone(), cx);
        let first = || answer(1, Completed, &[&old]);
        let both = || answer(2, Completed, &[&lib, &second_lib]);
        show(s, vec![both(), first()], cx);
        let pinned = Some("turn-1".into());
        s.open_diff_in_right_pane_for_chat(Some(chat.clone()), pinned.clone(), old.clone(), cx);
        assert_eq!(s.active_right_pane_pinned_turn(), Some("turn-1"));
        let newest = Some("turn-2".into());
        s.open_diff_in_right_pane_for_chat(Some(chat.clone()), newest, lib.clone(), cx);
        assert_eq!(s.active_right_pane_pinned_turn(), None);
        s.enter_editor_review_for_file_in_chat(Some(chat.clone()), pinned, old.clone(), cx);
        show(s, vec![answer(3, Running, &[]), both(), first()], cx);
        show(s, vec![answer(3, Completed, &[&new]), both(), first()], cx);
        assert_eq!(reviewed(s), ("turn-1".into(), true));
        let beside: Vec<_> = s
            .right_pane_this_turn()
            .1
            .iter()
            .map(|it| it.resource.clone())
            .collect();
        assert_eq!(beside, std::slice::from_ref(&new));

        s.enter_editor_review_for_file_in_chat(Some(chat.clone()), None, new.clone(), cx);
        let agent = &mut s.harnesses[0];
        agent.install_state = "available".into();
        agent.binding_id = Some("test".into());
        s.selected_harness_id = Some(agent.id.clone());
        show(
            s,
            vec![answer(4, Running, &[]), answer(3, Completed, &[&new])],
            cx,
        );
        assert!(s.queue_prompt(chat, "queued".into(), cx));
        assert_eq!(s.queued_prompts_for(chat).len(), 1);
        show(
            s,
            vec![answer(4, Completed, &[&end]), answer(3, Completed, &[&new])],
            cx,
        );
        assert!(s.queued_prompts_for(chat).is_empty());
        assert!(
            s.pending_sends.contains_key(chat),
            "the queued message is sent"
        );
        assert_eq!(reviewed(s), ("turn-4".into(), false));
        assert_eq!(steps(s).1, Some(end.clone()));

        show(s, vec![both()], cx);
        let both_libs = Some("turn-2".into());
        s.enter_editor_review_for_file_in_chat(Some(chat.clone()), both_libs, lib.clone(), cx);
        assert_eq!(steps(s), ("1 of 2".into(), Some(second_lib.clone())));
        assert_eq!(s.agent_comment_path(project, &lib), "src/lib.rs");
        let elsewhere = s.agent_comment_path(project, &second_lib);
        assert!(elsewhere.ends_with("/second/src/lib.rs"), "{elsewhere}");
    });
    cx.update(|cx| step_to_review_file(&state, second_lib.clone(), cx));
    state.update(cx, |s, cx| {
        assert_eq!(steps(s), ("2 of 2".into(), Some(lib.clone())));
        assert_eq!(s.editor_tabs.len(), 1, "one tab for all files");
        s.finish_review(cx);
        assert!(s.editor_tabs.is_empty() && s.editor_review.session.is_none());
    });
}
