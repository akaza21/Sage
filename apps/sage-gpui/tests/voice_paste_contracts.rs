use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, Entity, ExternalPaths,
    Focusable as _, Image, ImageFormat, Modifiers, TestAppContext, VisualTestContext,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::BoundedVec;
use sage_acp_protocol::intent::ImageMediaType;
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::TurnProjection;
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::runtime::BackendEvent;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    ComposerAttachment, ComposerContextChip, DRAFT_CHAT_KEY, LoadedChat, PendingSendSnapshot,
    RightPaneLens, SentPrompt, SettingsSection, SubagentTranscriptRequest, WorkbenchState,
    compose_prompt,
};

mod chat_turns;
mod project_with_chat;
use chat_turns::{loaded, turn};
use project_with_chat::ProjectWithChat;

const SMALL_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x00, 0x02, 0x00,
    0x00, 0x05, 0x00, 0x01, 0xE2, 0x26, 0x05, 0x9B, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

fn picture() -> Vec<(ImageMediaType, Vec<u8>)> {
    vec![(ImageMediaType::Png, SMALL_PNG.to_vec())]
}

/// The agent is not a real one, so a message that is sent to it always fails.
fn state_of(at: &ProjectWithChat, cx: &mut TestAppContext) -> Entity<WorkbenchState> {
    cx.update(gpui_component::init);
    let mut agent = at.runtime.harness_definitions().remove(0);
    agent.install_state = "available".into();
    agent.binding_id = Some("not-an-agent".into());
    let state = cx.new(|_| WorkbenchState::new(at.runtime.clone()));
    state.update(cx, |s, cx| {
        s.selected_harness_id = Some(agent.id.clone());
        s.harnesses = vec![agent];
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.select_chat(at.chat.clone(), cx);
    });
    state
}

fn chat_with(at: &ProjectWithChat, chat: &str, turns: Vec<TurnProjection>) -> LoadedChat {
    let page = at.runtime.load_chat_page(&at.project.id, chat).unwrap();
    loaded(page, turns)
}

fn chat_with_turn(at: &ProjectWithChat, chat: &str, state: TurnState) -> LoadedChat {
    let page = at.runtime.load_chat_page(&at.project.id, chat).unwrap();
    let turn = turn(&page, 1, state, Vec::new());
    loaded(page, vec![turn])
}

fn send_failed(chat: &str, prompt: &str) -> BackendEvent {
    BackendEvent::SendFailed {
        chat_id: chat.into(),
        prompt: prompt.into(),
        error: "Send failed: offline".into(),
    }
}

fn message_box(window: &Entity<WorkbenchView>, vcx: &mut VisualTestContext) -> String {
    vcx.run_until_parked();
    window.read_with(vcx, |view, cx| view.composer_snapshot(false, cx).1)
}

#[gpui::test]
fn a_sent_message_shows_at_once_until_its_turn_is_there_or_it_is_cancelled(
    cx: &mut TestAppContext,
) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let chat = &at.chat;
    state.update(cx, |s, cx| {
        s.composer_drafts.insert(chat.clone(), "Explain".into());
        s.composer_drafts
            .insert(DRAFT_CHAT_KEY.into(), "Another chat".into());
        let png = Image::from_bytes(ImageFormat::Png, SMALL_PNG.to_vec());
        let snapshot = PendingSendSnapshot {
            raw_draft: "Explain".into(),
            attachments: vec![ComposerAttachment {
                id: "att-1".into(),
                label: "diagram.png".into(),
                kind: "image".into(),
                content: String::new(),
                byte_len: SMALL_PNG.len(),
                image_media_type: Some(ImageMediaType::Png),
                image_bytes: Some(SMALL_PNG.to_vec()),
                image_preview: Some(Arc::new(png)),
            }],
            chips: Vec::new(),
        };
        let (to, text) = (Some(chat.clone()), "Explain".to_owned());
        s.dispatch_prompt_with_snapshot(to, text, false, picture(), Some(snapshot), cx)
            .unwrap();
        let shown = &s.pending_send_turns[chat];
        assert_eq!(shown.display_text, "Explain");
        assert!(shown.images[0].decoded.is_some());
        assert!(s.is_chat_busy(chat));
        assert!(!s.composer_drafts.contains_key(chat));
        assert_eq!(s.composer_drafts[DRAFT_CHAT_KEY], "Another chat");

        let no_turn = chat_with(&at, chat, Vec::new());
        s.chat_pages.insert(chat.clone(), no_turn);
        assert!(!s.reconcile_pending_send_for_chat(chat));
        assert!(s.pending_send_turns.contains_key(chat));
        let started = chat_with_turn(&at, chat, TurnState::Running);
        s.chat_pages.insert(chat.clone(), started);
        assert!(s.reconcile_pending_send_for_chat(chat));
        assert!(!s.pending_send_turns.contains_key(chat));
        let deadline = Instant::now() + Duration::from_secs(10);
        while at.runtime.is_send_in_flight(chat) {
            assert!(Instant::now() < deadline, "the send never ended");
            std::thread::yield_now();
        }
        s.reconcile_pending_send_for_chat(chat);

        let ended = chat_with_turn(&at, chat, TurnState::Completed);
        s.chat_pages.insert(chat.clone(), ended);
        s.dispatch_prompt_to_chat(Some(chat.clone()), "Go on".into(), false, cx)
            .unwrap();
        s.cancel_active_send_or_turn(chat, cx);
        assert!(!s.pending_send_turns.contains_key(chat));
        assert_eq!(s.restored_drafts[chat], "Go on");

        s.active_chat_id = None;
        s.dispatch_prompt_to_chat(None, "Start".into(), false, cx)
            .unwrap();
        assert_eq!(s.composer_drafts[DRAFT_CHAT_KEY], "Another chat");
        assert!(s.is_chat_busy(DRAFT_CHAT_KEY));
        s.cancel_active_send_or_turn(DRAFT_CHAT_KEY, cx);
        assert!(!s.pending_send_turns.contains_key(DRAFT_CHAT_KEY));
    });
}

#[gpui::test]
fn opening_a_chat_whose_message_already_arrived_shows_it_once(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let (project, chat) = (&at.project.id, &at.chat);
    state.update(cx, |s, cx| {
        s.chat_pages.clear();
        s.dispatch_prompt_to_chat(Some(chat.clone()), "Start".into(), false, cx)
            .unwrap();
        let mut opened =
            std::sync::Arc::unwrap_or_clone(chat_with_turn(&at, chat, TurnState::Completed).page);
        s.apply_chat_page_update(project, chat, opened.clone(), false, cx);
        assert!(s.pending_send_turns.contains_key(chat), "an older turn");

        let mut started = turn(&opened, 2, TurnState::Running, Vec::new());
        started.created_at = sage_core::time::now_millis();
        opened.turns = BoundedVec::new("turns", vec![started]).unwrap();
        s.apply_chat_page_update(project, chat, opened, false, cx);
        assert!(!s.pending_send_turns.contains_key(chat));
    });
}

#[gpui::test]
fn the_whole_draft_returns_after_a_failure_and_retry_sends_it_once(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let held_send = at.runtime.engine().harnesses().lock_rediscovery();
    state.update(cx, |s, cx| {
        for turn_appears in [false, true] {
            let chat = at.runtime.create_chat(&at.project.id).unwrap();
            let snapshot = PendingSendSnapshot {
                raw_draft: "First".into(),
                attachments: vec![ComposerAttachment {
                    id: "att-1".into(),
                    label: "notes.txt".into(),
                    kind: "text".into(),
                    content: "notes".into(),
                    byte_len: 5,
                    image_media_type: None,
                    image_bytes: None,
                    image_preview: None,
                }],
                chips: vec![ComposerContextChip {
                    id: "chip-1".into(),
                    label: "main.rs".into(),
                    payload: "fn main() {}".into(),
                    details: Vec::new(),
                    images: Vec::new(),
                    thumbnails: Vec::new(),
                    expanded: false,
                    citation: None,
                    dedupe_key: None,
                }],
            };
            let (to, text) = (Some(chat.clone()), "First".to_owned());
            s.dispatch_prompt_with_snapshot(to, text, false, Vec::new(), Some(snapshot), cx)
                .unwrap();
            if turn_appears {
                let started = chat_with_turn(&at, &chat, TurnState::Running);
                s.chat_pages.insert(chat.clone(), started);
                assert!(s.reconcile_pending_send_for_chat(&chat));
                s.reconcile_pending_send_for_chat(&chat);
            } else {
                let changed = BackendEvent::ProjectionChanged {
                    project_id: at.project.id.clone(),
                    chat_id: chat.clone(),
                };
                s.handle_backend_event(changed, cx);
                assert!(s.pending_send_turns.contains_key(&chat));
            }

            s.handle_backend_event(send_failed(&chat, "First"), cx);
            assert_eq!(s.restored_drafts[&chat], "First", "{turn_appears}");
            assert_eq!(s.attachments_for(&chat).len(), 1, "{turn_appears}");
            assert_eq!(s.context_chips_for(&chat).len(), 1, "{turn_appears}");
            assert!(!s.pending_sends.contains_key(&chat), "{turn_appears}");

            s.composer_drafts.insert(chat.clone(), "First".into());
            let (attachments, chips) = (s.attachments_for(&chat), s.context_chips_for(&chat));
            let sent = compose_prompt("First", attachments, chips);
            s.retry_sent_prompt(chat.clone(), sent, Vec::new(), cx);
            assert!(s.pending_send_turns.contains_key(&chat));
            assert!(!s.composer_drafts.contains_key(&chat));
            assert!(s.attachments_for(&chat).is_empty());
            assert!(s.context_chips_for(&chat).is_empty());
        }
    });
    drop(held_send);
}

#[gpui::test]
fn a_retry_waits_after_a_stop_and_leaves_the_message_box_alone(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let chat = &at.chat;
    let (_, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    let page = at.runtime.load_chat_page(&at.project.id, chat).unwrap();
    let mut stopped = turn(&page, 1, TurnState::Cancelled, Vec::new());
    stopped.terminal_at = Some(sage_core::time::now_millis());
    let stopped = loaded(page, vec![stopped]);
    state.update(vcx, |s, cx| {
        s.composer_drafts.insert(chat.clone(), "Half typed".into());
        s.chat_pages.insert(chat.clone(), stopped);
        s.retry_sent_prompt(chat.clone(), "Fix this".into(), Vec::new(), cx);
        assert!(s.pending_send_turns.is_empty(), "too soon after the stop");
    });
    for (resend, refused) in [(Some(SentPrompt::new("gone", "Fix this")), 0), (None, 1)] {
        state.update(vcx, |s, cx| {
            s.toasts.clear();
            let (session, turn) = ("gone".into(), "gone".into());
            s.rewind_chat_to_turn(chat.clone(), session, turn, false, resend, cx);
        });
        vcx.run_until_parked();
        let toasts = state.read_with(vcx, |s, _| s.toasts.len());
        assert_eq!(toasts, refused, "only a rewind that resends waits");
    }

    state.update(vcx, |s, cx| {
        let no_turn = chat_with(&at, chat, Vec::new());
        s.chat_pages.insert(chat.clone(), no_turn);
        for _ in 0..2 {
            s.retry_sent_prompt(chat.clone(), "Fix this".into(), Vec::new(), cx);
        }
        assert_eq!(s.pending_send_turns[chat].display_text, "Fix this");
        s.handle_backend_event(send_failed(chat, "Fix this"), cx);
        assert!(!s.restored_drafts.contains_key(chat));
        s.dispatch_prompt_to_chat(Some(chat.clone()), "Fix this".into(), false, cx)
            .unwrap();
        assert_eq!(s.composer_drafts[chat], "Half typed");
    });
}

#[gpui::test]
fn a_queued_message_shows_before_the_first_turn_and_keeps_its_picture(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let chat = &at.chat;
    let (_, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    let queued = state.update(vcx, |s, cx| {
        let no_turn = chat_with(&at, chat, Vec::new());
        s.chat_pages.insert(chat.clone(), no_turn);
        s.dispatch_prompt_to_chat(Some(chat.clone()), "First".into(), false, cx)
            .unwrap();
        assert!(s.queue_prompt(chat, "Next".into(), cx));
        s.queued_prompts_for(chat)[0].id
    });
    vcx.run_until_parked();
    let row = format!("queued-prompt-{queued}");
    assert!(vcx.debug_bounds(row.leak()).is_some());

    let chat = at.runtime.create_chat(&at.project.id).unwrap();
    state.update(vcx, |s, cx| {
        assert!(s.queue_prompt_with_plan_and_images(&chat, String::new(), false, picture(), cx));
        let queued = s.queued_prompts_for(&chat)[0].id;
        assert!(s.send_queued_now(&chat, queued, cx));
        s.handle_backend_event(send_failed(&chat, ""), cx);
        assert_eq!(s.attachments_for(&chat).len(), 1, "the picture is back");
        s.retry_sent_prompt(chat.clone(), String::new(), Vec::new(), cx);
        assert_eq!(s.pending_send_turns[&chat].images.len(), 1);

        s.active_chat_id = None;
        s.dispatch_prompt_to_chat(None, "Start".into(), false, cx)
            .unwrap();
        s.select_chat(chat.clone(), cx);
    });
    vcx.run_until_parked();
    state.read_with(vcx, |s, _| {
        assert!(!s.pending_send_turns.contains_key(DRAFT_CHAT_KEY));
        let open = s.active_chat_id.as_ref();
        assert_eq!(open, Some(&chat), "a chat that is ready later stays behind");
    });
}

#[gpui::test]
fn a_site_opened_beside_a_new_chat_stays_when_the_chat_starts(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let other = at.folder.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let other = at.runtime.create_project(&other).unwrap().project.unwrap();
    let state = state_of(&at, cx);
    for (project, chosen) in [
        (None, None),
        (Some(&at.project), None),
        (Some(&at.project), Some(&other.id)),
        (None, Some(&other.id)),
    ] {
        if let Some(project) = project {
            at.runtime.switch_project(&project.id).unwrap();
        }
        let sites = state.update(cx, |s, cx| {
            s.active_project = project.cloned();
            s.active_chat_id = None;
            s.sync_right_pane_tabs();
            if project.is_none() && chosen.is_some() {
                s.create_private_chat(cx);
            }
            let mut sites = vec![s.open_new_browser_tab(Some("https://a.test/".into()), cx)];
            if let Some(chosen) = chosen {
                s.attach_active_chat_to_project(chosen, cx);
            } else {
                s.dispatch_prompt_to_chat(None, "Start".into(), false, cx)
                    .unwrap();
                sites.push(s.open_new_browser_tab(Some("https://b.test/".into()), cx));
            }
            let sites = sites.into_iter();
            sites
                .map(|site| RightPaneLens::Browser(site.unwrap()))
                .collect::<Vec<_>>()
        });
        cx.run_until_parked();
        state.read_with(cx, |s, _| {
            assert_ne!(s.active_chat_id.as_ref(), Some(&at.chat));
            assert!(s.active_chat_id.is_some());
            assert_eq!(
                (&s.right_pane_tabs, Some(&s.right_pane_lens)),
                (&sites, sites.last())
            );
            let tab = s.browser_tabs.last().unwrap();
            let open = s.active_project.as_ref().map(|project| &project.id);
            assert_eq!(tab.project_id.as_ref(), open);
        });
    }

    at.runtime.switch_project(&at.project.id).unwrap();
    let site = state.update(cx, |s, cx| {
        let empty_chat = s.create_private_chat(cx);
        assert!(s.select_chat_in_project(&at.project.id, at.chat.clone(), cx));
        s.active_chat_id = None;
        s.sync_right_pane_tabs();
        let site = s.open_new_browser_tab(Some("https://c.test/".into()), cx);
        s.create_projectless_new_chat(cx);
        assert_eq!(s.active_chat_id, empty_chat);
        RightPaneLens::Browser(site.unwrap())
    });
    state.read_with(cx, |s, _| assert_eq!(s.right_pane_tabs, [site]));
}

#[gpui::test]
fn a_failed_message_is_told_once_where_its_chat_is_shown(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    state.update(cx, |s, cx| {
        s.handle_backend_event(send_failed(&at.chat, "Start"), cx);
        assert_eq!(s.last_send_errors[&at.chat], "Send failed: offline");
        assert!(s.toasts.is_empty(), "{:?}", s.toasts);
        let worker = SubagentTranscriptRequest {
            parent_chat_id: at.chat.clone(),
            item_id: "item".into(),
            child_thread_id: "child".into(),
            role_label: "Worker".into(),
            identity: sage_ui_model::resolve_native_identity(None, None, None, &[]),
            ui_state: sage_ui_model::SubagentUiState::Completed,
            state_reason: None,
            stalled: false,
        };
        for hidden_by in ["Surface", "a wide right pane", "a subagent's work"] {
            s.window_mode = WorkbenchWindowMode::Agent;
            s.right_pane_open = hidden_by == "a wide right pane";
            s.right_pane_expanded = s.right_pane_open;
            match hidden_by {
                "Surface" => s.window_mode = WorkbenchWindowMode::Surface,
                "a subagent's work" => s.open_subagent_transcript(worker.clone(), cx),
                _ => {}
            }
            s.toasts.clear();
            s.handle_backend_event(send_failed(&at.chat, "Start"), cx);
            assert_eq!(s.toasts.len(), 1, "hidden by {hidden_by}");
        }
    });
}

#[gpui::test]
fn a_queued_message_waits_after_an_uncertain_delivery(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let chat = &at.chat;
    state.update(cx, |s, cx| {
        for (turn_state, still_queued) in
            [(TurnState::DeliveryUnknown, 1), (TurnState::Completed, 0)]
        {
            let page = chat_with_turn(&at, chat, turn_state);
            s.chat_pages.insert(chat.clone(), page);
            if s.queued_prompts_for(chat).is_empty() {
                assert!(s.queue_prompt(chat, "Next".into(), cx));
            }
            let not_steered = BackendEvent::SteerFallback {
                chat_id: chat.clone(),
                queue_id: 0,
            };
            s.handle_backend_event(not_steered, cx);
            let queued = s.queued_prompts_for(chat).len();
            assert_eq!(queued, still_queued, "{turn_state:?}");
        }
    });
}

#[gpui::test]
fn editing_a_waiting_message_moves_it_to_the_message_box_unless_it_is_being_sent(
    cx: &mut TestAppContext,
) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let chat = &at.chat;
    let (_, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    let [planned, sending, stays] = state.update(vcx, |s, cx| {
        s.composer_drafts.insert(chat.clone(), "Half typed".into());
        assert!(s.queue_prompt_with_plan_and_images(chat, "Plan it".into(), true, picture(), cx));
        assert!(s.queue_prompt(chat, "On its way".into(), cx));
        assert!(s.queue_prompt(chat, "Stays".into(), cx));
        s.queued_prompts.get_mut(chat).unwrap()[1].steering = true;
        s.capture_voice_pre_dictation_draft(chat, "Half typed".into());
        [0, 1, 2].map(|index| s.queued_prompts_for(chat)[index].id)
    });
    vcx.run_until_parked();
    let pencil = |vcx: &mut VisualTestContext, id: u64| {
        let button = format!("queued-edit-{id}");
        vcx.debug_bounds(button.leak())
    };
    assert!(pencil(vcx, planned).is_none(), "while dictating");
    state.update(vcx, |s, cx| {
        s.edit_queued_prompt(chat, planned, cx);
        assert_eq!(s.queued_prompts_for(chat).len(), 3);
        s.stop_voice_dictation_with_mode(false, cx);
    });
    vcx.run_until_parked();
    assert!(pencil(vcx, sending).is_none());
    let edit = pencil(vcx, planned).unwrap().center();
    vcx.simulate_click(edit, Modifiers::default());
    state.update(vcx, |s, cx| s.edit_queued_prompt(chat, planned, cx));
    vcx.run_until_parked();

    state.update(vcx, |s, cx| {
        assert_eq!(s.composer_drafts[chat], "Plan it\n\nHalf typed");
        assert_eq!(s.attachments_for(chat).len(), 1);
        assert_eq!(s.composer_plan_modes.get(chat), Some(&true));
        s.edit_queued_prompt(chat, sending, cx);
        let left = s.queued_prompts_for(chat).iter().map(|q| q.id);
        assert_eq!(left.collect::<Vec<_>>(), [sending, stays]);
        assert!(s.queue_prompt(chat, "A comment on an artifact".into(), cx));
        assert!(s.queue_prompt_with_plan_and_images(chat, "Better".into(), true, vec![], cx));
        let texts = s.queued_prompts_for(chat).iter().map(|q| q.text.as_str());
        let expected = ["Better", "On its way", "Stays", "A comment on an artifact"];
        assert_eq!(texts.collect::<Vec<_>>(), expected);
        s.clear_composer_extras(chat, cx);
        s.composer_drafts.remove(chat);
        let images = picture();
        assert!(s.queue_prompt_with_plan_and_images(chat, "Drop me".into(), false, images, cx));
        let dropped = s.queued_prompts_for(chat).last().unwrap().id;
        s.edit_queued_prompt(chat, dropped, cx);
        s.restored_drafts.clear();
        assert!(s.queue_prompt(chat, "Waits".into(), cx));
        s.set_composer_draft(chat, String::new(), cx);
        let picture = s.attachments_for(chat)[0].id.clone();
        s.remove_attachment(chat, &picture, cx);
        assert!(s.queue_prompt_with_plan_and_images(chat, "Newest".into(), false, vec![], cx));
        assert_eq!(s.queued_prompts_for(chat).last().unwrap().text, "Newest");
    });
}

#[gpui::test]
fn editing_a_waiting_message_gives_its_files_back(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let chat = &at.chat;
    let file = |label: &str, kind: &str, content: &str| ComposerAttachment {
        id: String::new(),
        label: label.into(),
        kind: kind.into(),
        content: content.into(),
        byte_len: content.len(),
        image_media_type: None,
        image_bytes: None,
        image_preview: None,
    };
    let notes = "# Notes\n```\n[Attachment: old.md (code)]\n```\n\nEnd";
    let files = [
        file("notes (1).md", "code", notes),
        file(".env", "secret", ""),
    ];
    let sent = compose_prompt("Read these\n\nThen stop", &files, &[]);
    state.update(cx, |s, cx| {
        assert!(s.queue_prompt_with_plan_and_images(chat, sent.clone(), false, picture(), cx));
        s.edit_queued_prompt(chat, s.queued_prompts_for(chat)[0].id, cx);
        assert_eq!(s.restored_drafts[chat], "Read these\n\nThen stop");
        let back = s.attachments_for(chat);
        let labels: Vec<_> = back[1..].iter().map(|file| file.label.as_str()).collect();
        assert_eq!(labels, ["notes (1).md", ".env"]);
        assert_eq!(compose_prompt(&s.restored_drafts[chat], back, &[]), sent);

        assert!(s.queue_prompt(
            chat,
            compose_prompt("More", &vec![files[0].clone(); 7], &[]),
            cx
        ));
        s.edit_queued_prompt(chat, s.queued_prompts_for(chat)[0].id, cx);
        assert_eq!(
            s.attachments_for(chat).len(),
            3,
            "too many files stay queued"
        );
        assert_eq!(s.queued_prompts_for(chat).len(), 1);
    });
}

#[gpui::test]
fn deleting_a_chat_stops_its_starting_message(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    state.update(cx, |s, cx| {
        s.dispatch_prompt_to_chat(Some(at.chat.clone()), "Deleted".into(), false, cx)
            .unwrap();
        s.purge_chat_ephemeral_state(&at.chat, cx);
        assert!(!at.runtime.is_send_in_flight(&at.chat));
        assert!(!s.is_chat_busy(&at.chat));
    });
}

#[gpui::test]
fn dictated_words_join_the_draft_are_sent_whole_or_leave_with_cancel(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let chat = &at.chat;
    let (window, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    state.update(vcx, |s, cx| {
        s.start_or_toggle_voice_dictation(chat.clone(), cx);
        let opened = s.requested_settings_section;
        assert_eq!(opened, Some(SettingsSection::Voice), "no voice models yet");
        s.navigate_back(cx);
        s.composer_drafts.insert(chat.clone(), "Keep".into());
    });
    assert_eq!(message_box(&window, vcx), "Keep");
    let start = |s: &mut WorkbenchState| {
        let draft = s.composer_drafts[chat].clone();
        s.capture_voice_pre_dictation_draft(chat, draft);
        s.voice_state.dictating_chat_id = Some(chat.clone());
    };
    let heard = |text: &str, is_final| BackendEvent::VoiceDictationEvent {
        session_id: String::new(),
        target_chat_id: chat.clone(),
        text: text.into(),
        stable_text: String::new(),
        unstable_tail: String::new(),
        is_final,
    };
    let ended = || BackendEvent::VoiceDictationEnded {
        session_id: String::new(),
        error: None,
    };

    state.update(vcx, |s, cx| {
        start(s);
        s.handle_backend_event(heard("spoken words", true), cx);
        s.handle_backend_event(heard("and more", false), cx);
    });
    assert_eq!(message_box(&window, vcx), "Keep spoken words");
    state.update(vcx, |s, cx| {
        s.stop_voice_dictation_with_mode(false, cx);
        s.handle_backend_event(heard("too late", true), cx);
        s.handle_backend_event(ended(), cx);
    });
    assert_eq!(message_box(&window, vcx), "Keep");

    for (last_words, kept) in [
        (Some("please now"), "Keep with tests please now"),
        (None, "Keep with tests please now with tests please"),
    ] {
        state.update(vcx, |s, cx| {
            start(s);
            s.handle_backend_event(heard("with tests", true), cx);
            s.handle_backend_event(heard("please", false), cx);
            s.stop_voice_dictation_with_mode(true, cx);
            if let Some(words) = last_words {
                s.handle_backend_event(heard(words, true), cx);
            }
            s.handle_backend_event(ended(), cx);
            assert!(s.pending_send_turns.is_empty());
        });
        assert_eq!(message_box(&window, vcx), kept);
        let draft = state.read_with(vcx, |s, _| s.composer_drafts[chat].clone());
        assert_eq!(draft, kept);
    }

    state.update(vcx, |s, cx| {
        s.composer_drafts.insert(chat.clone(), "Ship".into());
        start(s);
        s.handle_backend_event(heard("the fix", false), cx);
        s.begin_voice_stop_and_send(chat.clone(), false, cx);
        assert!(
            s.pending_send_turns.is_empty(),
            "the last words are missing"
        );
        s.handle_backend_event(heard("the fix now", true), cx);
        s.handle_backend_event(ended(), cx);
        let sent = &s.pending_send_turns[chat].display_text;
        assert_eq!(sent, "Ship the fix now");
        assert!(!s.composer_drafts.contains_key(chat));
    });
}

#[gpui::test]
fn text_is_pasted_as_text_and_a_picture_is_attached(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    let (window, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    vcx.run_until_parked();
    vcx.update(|win, cx| {
        let message_box = window.read(cx).primary_composer_textarea(cx);
        message_box.focus_handle(cx).focus(win, cx);
    });
    let text = |text: &str| ClipboardEntry::String(ClipboardString::new(text.into()));
    let image = |format, bytes: &[u8]| {
        let image = Image::from_bytes(format, bytes.to_vec());
        ClipboardEntry::Image(image)
    };
    let png = || image(ImageFormat::Png, SMALL_PNG);
    for (entries, typed, attached) in [
        (vec![text("copied")], "copied", 0),
        (vec![png(), text(" cell")], "copied cell", 0),
        (vec![text(""), png()], "copied cell", 1),
        (vec![png()], "copied cell", 2),
        (vec![image(ImageFormat::Gif, b"GIF89a")], "copied cell", 2),
    ] {
        vcx.write_to_clipboard(ClipboardItem { entries });
        vcx.dispatch_action(gpui_component::input::Paste);
        assert_eq!(message_box(&window, vcx), typed, "{attached}");
        state.read_with(vcx, |s, _| {
            assert_eq!(s.composer_drafts[&at.chat], typed);
            assert_eq!(s.attachments_for(&at.chat).len(), attached, "{typed}");
        });
    }
    state.read_with(vcx, |s, _| {
        assert!(s.attachments_for(&at.chat)[0].image_preview.is_some());
        let refused = s.toasts.last().unwrap();
        assert!(refused.is_error, "{refused:?}");
    });
    let notices = |vcx: &VisualTestContext| {
        state.read_with(vcx, |s, _| s.composer_notices(&at.chat, false).concat())
    };
    for name in ["notes.txt", ".env"] {
        assert_eq!(notices(vcx), "");
        let file = at.folder.join(name);
        std::fs::write(&file, "TOKEN=1").unwrap();
        let paths = ExternalPaths(vec![file].into());
        let entries = vec![ClipboardEntry::ExternalPaths(paths)];
        vcx.write_to_clipboard(ClipboardItem { entries });
        vcx.dispatch_action(gpui_component::input::Paste);
        vcx.run_until_parked();
    }
    assert!(notices(vcx).starts_with(".env may hold passwords or keys."));
    let names = at.folder.join("profile").join("attachment-names.json");
    let names = std::fs::read_to_string(names).unwrap();
    assert!(names.contains("pasted-image.png"), "{names}");
}

#[gpui::test]
fn text_typed_in_a_new_chat_is_there_again_after_leaving_it(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let state = state_of(&at, cx);
    state.update(cx, |s, _| s.active_chat_id = None);
    let (window, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    let (project, other_chat) = (&at.project.id, &at.chat);
    let leave_and_open_a_new_chat = |vcx: &mut VisualTestContext| {
        state.update(vcx, |s, cx| {
            assert!(s.select_chat_in_project(project, other_chat.clone(), cx));
        });
        assert_eq!(message_box(&window, vcx), "");
        state.update(vcx, |s, cx| s.create_projectless_new_chat(cx));
    };

    vcx.update(|win, cx| {
        let message_box = window.read(cx).primary_composer_textarea(cx);
        message_box.focus_handle(cx).focus(win, cx);
    });
    vcx.simulate_input("first idea");
    leave_and_open_a_new_chat(vcx);
    assert_eq!(message_box(&window, vcx), "first idea");

    vcx.simulate_input(" grows");
    let full = Some(SessionAccessMode::FullAccess);
    state.update(vcx, |s, cx| {
        s.select_access_mode_for_chat(other_chat, full, cx);
        s.chat_selections.retain(|chat, _| chat == other_chat);
    });
    leave_and_open_a_new_chat(vcx);
    assert_eq!(message_box(&window, vcx), "first idea grows");
    state.update(vcx, |s, cx| {
        assert_eq!(s.selected_access_mode, None);
        let unsent_chat = s.active_chat_key();
        s.select_access_mode_for_chat(&unsent_chat, full, cx);
        s.create_projectless_new_chat(cx);
        assert_eq!(s.selected_access_mode, full, "New chat keeps the choice");
        s.composer_drafts
            .insert(DRAFT_CHAT_KEY.into(), "Typed without a chat".into());
        s.select_chat_in_project(project, other_chat.clone(), cx);
        assert_eq!(s.selected_access_mode, full);
        s.create_chat_in_project(project, cx).unwrap();
        assert_eq!(s.selected_access_mode, None);
    });
    let shown = message_box(&window, vcx);
    assert_eq!(shown, "", "a project's new chat starts blank");
}
