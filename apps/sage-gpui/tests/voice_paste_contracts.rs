//! Black-box contract tests for Wave 2 Lane C (`send-voice-paste`):
//!
//! Contracts locked in:
//! 1. 0ms `PendingSendTurn` creation on Enter/Send (both existing chat and `DRAFT_CHAT_KEY`),
//!    flicker-free survival across intermediate empty `ProjectionChanged`, seamless reconciliation
//!    without duplicate turn once persisted, `SendFailed` draft/attachment restore, and cold-start cancel.
//! 2. Voice dictation speaking lifecycle: `Settings, Voice` deep-link when models are missing,
//!    rolling 96-sample `waveform_samples` ring buffer, live partial tracking, `Stop & Keep`
//!    committing finalized + interim text for editing, `Stop & Send` immediately dispatching a 0ms
//!    `PendingSendTurn`, and `Cancel` restoring the pre-dictation draft cleanly.
//! 3. `Ctrl+V` / `Paste` clipboard classification & live Composer paste: text and rich text+image
//!    never swallowed, image-only attaches thumbnail chip without binary garbage, and unsupported
//!    image formats emit a clear error toast instead of failing silently.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, ExternalPaths, Focusable as _,
    Image, ImageFormat, Modifiers, TestAppContext,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, ProjectionRevision, RuntimeEpoch, SafeText, SageAgentSessionId,
    SageChatId, SageItemId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::intent::ImageMediaType;
use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
use sage_acp_store::{AcpChatPage, ItemContent, ItemOrigin, ItemProjection, TurnProjection};
use sage_domain::harness::{HarnessDefinition, HarnessTransport};
use sage_gpui::agent::{split_voice_display_segments, voice_active_word_color};
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    ClipboardPastePayload, ComposerAttachment, ComposerContextChip, DRAFT_CHAT_KEY, LoadedChat,
    PendingSendSnapshot, SettingsSection, WorkbenchState, append_voice_transcript,
    classify_clipboard_paste, pending_turn_reconciled,
};
use sage_gpui::theme::SagePalette;
use sage_ui_model::ChatViewModelCache;
use uuid::Uuid;

/// Minimal valid 1x1 transparent PNG payload.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x00, 0x02, 0x00,
    0x00, 0x05, 0x00, 0x01, 0xE2, 0x26, 0x05, 0x9B, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-w2c-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn stub_available_harness() -> HarnessDefinition {
    HarnessDefinition {
        id: "test-harness".into(),
        name: "Test Harness".into(),
        description: "Test".into(),
        install_state: "available".into(),
        source: "builtin".into(),
        transport: HarnessTransport::Acp,
        binding_id: Some("test-binding".into()),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: Some("1.0.0".into()),
        version_checking: false,
        bound_version: Some("1.0.0".into()),
        characterisation: None,
        unavailable_reason: None,
        sign_in: None,
        brand: None,
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: None,
        binary_source: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
    }
}

fn synthetic_page(pid: &str, cid: &str, turn_ids: &[&str]) -> AcpChatPage {
    let proj_id = SageProjectId::parse(pid).unwrap();
    let chat_id = SageChatId::parse(cid).unwrap();
    let sid = SageAgentSessionId::parse("sess-1").unwrap();
    let turns: Vec<TurnProjection> = turn_ids
        .iter()
        .enumerate()
        .map(|(idx, tid)| {
            let turn_id = SageTurnId::parse(*tid).unwrap();
            let item = ItemProjection {
                id: SageItemId::parse(format!("item-{tid}")).unwrap(),
                project_id: proj_id.clone(),
                chat_id: chat_id.clone(),
                session_id: sid.clone(),
                turn_id: turn_id.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: 1,
                origin: ItemOrigin::Primary,
                activity_id: None,
                lifecycle: ItemLifecycle::Completed,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 100 + idx as i64,
                updated_at: 100 + idx as i64,
                terminal_at: Some(100 + idx as i64),
                tool_state: None,
                content: ItemContent::UserPrompt {
                    text: SafeText::new("text", "hello").unwrap(),
                },
            };
            TurnProjection {
                conversation_target: true,
                attached_context: Vec::new(),
                session_action: None,
                command: None,
                id: turn_id,
                session_id: sid.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                ordinal: (turn_ids.len() - idx) as u64,
                state: TurnState::Running,
                revision: EntityRevision::new(1).unwrap(),
                created_at: 100 + idx as i64,
                updated_at: 100 + idx as i64,
                terminal_at: None,
                usage: None,
                terminal_reason: None,
                items: BoundedVec::new("items", vec![item]).unwrap(),
                activities: BoundedVec::new("activities", Vec::new()).unwrap(),
                browser_operations: BoundedVec::new("browserOperations", Vec::new()).unwrap(),
                browser_operations_collapsed: 0,
                session_activities: Vec::new(),
            }
        })
        .collect();
    AcpChatPage {
        session_config: None,
        restored_session_config: None,
        session_config_notice: None,
        goal: sage_acp_core::GoalState::NoGoal,
        usage: false,
        session_surface: None,
        project_id: proj_id,
        chat_id,
        title: SafeText::new("title", "Test Chat").unwrap(),
        projection_revision: ProjectionRevision::new(1).unwrap(),
        current_session_id: Some(sid),
        sessions: BoundedVec::new("sessions", Vec::new()).unwrap(),
        turns: BoundedVec::new("turns", turns).unwrap(),
        next_cursor: None,
        forked_from: None,
        forked_from_turn_id: None,
        imported_history: false,
        child_projection_epoch: 0,
        session_notices: Vec::new(),
    }
}

fn loaded_chat(page: AcpChatPage) -> LoadedChat {
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    LoadedChat { page, cache, view }
}

fn wait_for_send_to_end(runtime: &BackendRuntime, chat_id: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.is_send_in_flight(chat_id) {
        assert!(std::time::Instant::now() < deadline, "the send never ended");
        std::thread::yield_now();
    }
}

#[gpui::test]
fn pending_send_turn_renders_at_0ms_reconciles_without_duplicates_and_supports_cancel(
    cx: &mut TestAppContext,
) {
    let profile = temp_dir("pending-send-profile");
    let repo = temp_dir("pending-send-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let cid = runtime.create_chat(&pid).expect("create chat");
    let refused_before_discovery = HarnessDefinition {
        binding_id: Some(String::new()),
        ..stub_available_harness()
    };

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.harnesses = vec![refused_before_discovery];
        s.selected_harness_id = Some("test-harness".into());
        s.select_chat(cid.clone(), cx);
        s.composer_drafts
            .insert(cid.clone(), "Explain the send pipeline".into());
        s.composer_drafts
            .insert(DRAFT_CHAT_KEY.into(), "Another chat".into());

        let img_att = ComposerAttachment {
            id: "att-1".into(),
            label: "diagram.png".into(),
            kind: "image".into(),
            content: String::new(),
            byte_len: TINY_PNG.len(),
            image_media_type: Some(ImageMediaType::Png),
            image_bytes: Some(TINY_PNG.to_vec()),
            image_preview: Some(Arc::new(Image::from_bytes(
                ImageFormat::Png,
                TINY_PNG.to_vec(),
            ))),
        };
        let res = s.dispatch_prompt_with_snapshot(
            Some(cid.clone()),
            "Explain the send pipeline".into(),
            false,
            vec![(ImageMediaType::Png, TINY_PNG.to_vec())],
            Some(PendingSendSnapshot {
                raw_draft: "Explain the send pipeline".into(),
                attachments: vec![img_att],
                chips: Vec::new(),
            }),
            cx,
        );
        assert_eq!(res.as_deref(), Ok(cid.as_str()));

        // 0ms synchronous check: PendingSendTurn is populated immediately with image preview.
        let pending = s
            .pending_send_turns
            .get(&cid)
            .expect("PendingSendTurn must exist synchronously at 0ms");
        assert!(pending.sending);
        assert_eq!(pending.display_text, "Explain the send pipeline");
        assert_eq!(pending.images.len(), 1);
        assert_eq!(pending.images[0].label, "diagram.png");
        assert!(pending.images[0].decoded.is_some());
        assert_eq!(pending.baseline_turn_count, 0);
        assert!(s.is_chat_busy(&cid));
        assert!(!s.composer_drafts.contains_key(&cid));
        assert_eq!(s.composer_drafts[DRAFT_CHAT_KEY], "Another chat");

        // Intermediate session-start ProjectionChanged (still 0 turns) must NOT clear PendingSendTurn.
        let empty_page = synthetic_page(&pid, &cid, &[]);
        assert!(!pending_turn_reconciled(pending, &empty_page));
        s.chat_pages.insert(cid.clone(), loaded_chat(empty_page));
        assert!(!s.reconcile_pending_send_for_chat(&cid));
        assert!(s.pending_send_turns.contains_key(&cid));

        // Real persisted turn arrives: PendingSendTurn reconciles cleanly with zero duplicate.
        let persisted_page = synthetic_page(&pid, &cid, &["turn-1"]);
        assert!(pending_turn_reconciled(
            s.pending_send_turns.get(&cid).unwrap(),
            &persisted_page
        ));
        s.chat_pages
            .insert(cid.clone(), loaded_chat(persisted_page));
        assert!(s.reconcile_pending_send_for_chat(&cid));
        assert!(!s.pending_send_turns.contains_key(&cid));
        wait_for_send_to_end(&runtime, &cid);
        s.reconcile_pending_send_for_chat(&cid);
        assert!(!s.pending_sends.contains_key(&cid));

        // Cold-start cancel during follow-up send restores draft & clears PendingSendTurn calmly.
        let followup = s.dispatch_prompt_with_snapshot(
            Some(cid.clone()),
            "Follow-up question".into(),
            false,
            Vec::new(),
            None,
            cx,
        );
        assert!(followup.is_ok());
        assert!(s.pending_send_turns.contains_key(&cid));
        // Clear cancellable_turn_id to simulate idle prior turn while cold-starting follow-up.
        s.chat_pages.get_mut(&cid).unwrap().view.cancellable_turn_id = None;
        s.cancel_active_send_or_turn(&cid, cx);
        assert!(!s.pending_send_turns.contains_key(&cid));
        assert_eq!(
            s.restored_drafts.get(&cid).map(String::as_str),
            Some("Follow-up question")
        );
        assert!(
            s.toasts
                .last()
                .is_some_and(|t| !t.is_error && t.message.contains("Cancelled"))
        );

        // SendFailed clears PendingSendTurn, restores draft + attachments, and pushes error toast.
        let failed_res = s.dispatch_prompt_with_snapshot(
            Some(cid.clone()),
            "Retry me".into(),
            false,
            Vec::new(),
            Some(PendingSendSnapshot {
                raw_draft: "Retry me".into(),
                attachments: Vec::new(),
                chips: Vec::new(),
            }),
            cx,
        );
        assert!(failed_res.is_ok());
        s.restored_drafts.clear();
        s.handle_backend_event(
            BackendEvent::SendFailed {
                chat_id: cid.clone(),
                prompt: "Retry me".into(),
                error: "Send failed: offline".into(),
            },
            cx,
        );
        assert!(!s.pending_send_turns.contains_key(&cid));
        assert_eq!(
            s.restored_drafts.get(&cid).map(String::as_str),
            Some("Retry me")
        );
        assert!(s.toasts.last().is_some_and(|t| t.is_error));

        // Sending directly from DRAFT_CHAT_KEY populates 0ms PendingSendTurn without blocking UI.
        s.active_chat_id = None;
        let draft_res = s.dispatch_prompt_with_snapshot(
            None,
            "Instant draft message".into(),
            false,
            Vec::new(),
            None,
            cx,
        );
        assert_eq!(draft_res.as_deref(), Ok(DRAFT_CHAT_KEY));
        assert_eq!(s.composer_drafts[DRAFT_CHAT_KEY], "Another chat");
        assert!(s.pending_send_turns.contains_key(DRAFT_CHAT_KEY));
        assert!(s.is_chat_busy(DRAFT_CHAT_KEY));
        s.cancel_active_send_or_turn(DRAFT_CHAT_KEY, cx);
        assert!(!s.pending_send_turns.contains_key(DRAFT_CHAT_KEY));
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn the_whole_draft_returns_after_a_failure_and_retry_sends_it_once(cx: &mut TestAppContext) {
    let profile = temp_dir("late-failure-profile");
    let repo = temp_dir("late-failure-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let chats = [false, true].map(|appears| (runtime.create_chat(&pid).unwrap(), appears));
    let shown = runtime.create_chat(&pid).expect("create chat");

    let held_send = runtime.harnesses().lock_rediscovery();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.harnesses = vec![stub_available_harness()];
        s.selected_harness_id = Some("test-harness".into());
        s.select_chat(shown, cx);
        for (chat, turn_appears) in chats {
            s.dispatch_prompt_with_snapshot(
                Some(chat.clone()),
                "First message".into(),
                false,
                Vec::new(),
                Some(PendingSendSnapshot {
                    raw_draft: "First message".into(),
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
                }),
                cx,
            )
            .expect("dispatch");
            if turn_appears {
                let page = synthetic_page(&pid, &chat, &["turn-1"]);
                s.chat_pages.insert(chat.clone(), loaded_chat(page));
                assert!(s.reconcile_pending_send_for_chat(&chat));
                s.reconcile_pending_send_for_chat(&chat);
            } else {
                let changed = BackendEvent::ProjectionChanged {
                    project_id: pid.clone(),
                    chat_id: chat.clone(),
                };
                s.handle_backend_event(changed, cx);
                assert!(s.pending_send_turns.contains_key(&chat));
            }

            s.handle_backend_event(
                BackendEvent::SendFailed {
                    chat_id: chat.clone(),
                    prompt: "First message".into(),
                    error: "Send failed: offline".into(),
                },
                cx,
            );
            assert_eq!(
                s.restored_drafts.get(&chat).map(String::as_str),
                Some("First message")
            );
            assert_eq!(s.attachments_for(&chat).len(), 1);
            assert_eq!(s.context_chips_for(&chat).len(), 1);
            assert!(!s.pending_sends.contains_key(&chat));

            s.composer_drafts
                .insert(chat.clone(), "First message".into());
            let sent = sage_gpui::state::compose_prompt(
                "First message",
                s.attachments_for(&chat),
                s.context_chips_for(&chat),
            );
            s.retry_sent_prompt(chat.clone(), sent, Vec::new(), cx);
            assert!(s.pending_send_turns.contains_key(&chat));
            assert!(!s.composer_drafts.contains_key(&chat));
            assert!(s.attachments_for(&chat).is_empty() && s.context_chips_for(&chat).is_empty());
        }
    });

    drop(held_send);
    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn a_retry_leaves_the_box_alone_and_a_queued_message_shows_before_the_first_turn(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let profile = temp_dir("failed-retry-profile");
    let repo = temp_dir("failed-retry-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let chat = runtime.create_chat(&pid).expect("create chat");
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let (_, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));

    state.update(vcx, |s, cx| {
        s.harnesses = vec![stub_available_harness()];
        s.selected_harness_id = Some("test-harness".into());
        s.set_window_mode(sage_domain::chat::WorkbenchWindowMode::Agent, cx);
        s.select_chat(chat.clone(), cx);
        s.chat_pages
            .insert(chat.clone(), loaded_chat(synthetic_page(&pid, &chat, &[])));
        s.composer_drafts.insert(chat.clone(), "Half typed".into());
        let mut stopped = synthetic_page(&pid, &chat, &["stopped"]);
        let mut turns = stopped.turns.as_slice().to_vec();
        turns[0].state = TurnState::Cancelled;
        turns[0].terminal_at = Some(sage_core::time::now_millis());
        stopped.turns = BoundedVec::new("turns", turns).unwrap();
        s.chat_pages.insert(chat.clone(), loaded_chat(stopped));
        s.retry_sent_prompt(chat.clone(), "Fix this".into(), Vec::new(), cx);
        assert!(s.pending_send_turns.is_empty(), "too soon after the stop");
        let just_stopped = s.chat_pages.remove(&chat).unwrap();
        s.chat_pages.insert("stopped".into(), just_stopped);
        s.chat_pages
            .insert(chat.clone(), loaded_chat(synthetic_page(&pid, &chat, &[])));
        for _ in 0..2 {
            s.retry_sent_prompt(
                chat.clone(),
                "Fix this\n\nComment on main.rs".into(),
                Vec::new(),
                cx,
            );
        }
        assert_eq!(s.composer_drafts[&chat], "Half typed");
        assert_eq!(
            s.pending_send_turns[&chat].display_text,
            "Fix this\n\nComment on main.rs"
        );
        s.handle_backend_event(
            BackendEvent::SendFailed {
                chat_id: chat.clone(),
                prompt: "Fix this\n\nComment on main.rs".into(),
                error: "Send failed: offline".into(),
            },
            cx,
        );
        assert!(!s.restored_drafts.contains_key(&chat));
        s.dispatch_prompt_to_chat(Some(chat.clone()), "Fix this".into(), false, cx)
            .unwrap();
        assert_eq!(s.composer_drafts[&chat], "Half typed");
        assert!(s.queue_prompt(&chat, "Next".into(), cx));
        cx.notify();
    });
    vcx.run_until_parked();
    for (resend, refused) in [(true, 0), (false, 1)] {
        let resend = resend.then(|| sage_gpui::state::SentPrompt::new("gone", "Fix this"));
        state.update(vcx, |s, cx| {
            s.toasts.clear();
            let (chat, session, turn) = ("stopped".into(), "gone".into(), "stopped".into());
            s.rewind_chat_to_turn(chat, session, turn, false, resend, cx);
        });
        vcx.run_until_parked();
        let toasts = state.read_with(vcx, |s, _| s.toasts.len());
        assert_eq!(toasts, refused, "only a rewind that resends waits");
    }
    let queued = state.read_with(vcx, |s, _| s.queued_prompts_for(&chat)[0].id);
    assert!(
        vcx.debug_bounds(Box::leak(
            format!("queued-prompt-{queued}").into_boxed_str()
        ))
        .is_some()
    );

    let chat = runtime.create_chat(&pid).expect("create chat");
    let picture = vec![(ImageMediaType::Png, TINY_PNG.to_vec())];
    state.update(vcx, |s, cx| {
        assert!(s.queue_prompt_with_plan_and_images(&chat, String::new(), false, picture, cx));
        let queued = s.queued_prompts_for(&chat)[0].id;
        assert!(s.send_queued_now(&chat, queued, cx));
        let failed = BackendEvent::SendFailed {
            chat_id: chat.clone(),
            prompt: String::new(),
            error: "Send failed: offline".into(),
        };
        s.handle_backend_event(failed, cx);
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
        assert_eq!(s.active_chat_id.as_ref(), Some(&chat));
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn a_queued_message_waits_after_an_uncertain_delivery(cx: &mut TestAppContext) {
    let profile = temp_dir("uncertain-queue-profile");
    let repo = temp_dir("uncertain-queue-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let chat = runtime.create_chat(&pid).expect("create chat");

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.harnesses = vec![stub_available_harness()];
        s.selected_harness_id = Some("test-harness".into());
        for (turn_state, still_queued) in
            [(TurnState::DeliveryUnknown, 1), (TurnState::Completed, 0)]
        {
            let mut page = synthetic_page(&pid, &chat, &["turn-1"]);
            let mut turn = page.turns.as_slice()[0].clone();
            turn.state = turn_state;
            turn.terminal_at = Some(100);
            page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
            s.chat_pages.insert(chat.clone(), loaded_chat(page));
            if s.queued_prompts_for(&chat).is_empty() {
                assert!(s.queue_prompt(&chat, "Next".into(), cx));
            }

            s.handle_backend_event(
                BackendEvent::SteerFallback {
                    chat_id: chat.clone(),
                    queue_id: 0,
                },
                cx,
            );
            assert_eq!(s.queued_prompts_for(&chat).len(), still_queued);
        }
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn editing_a_waiting_message_moves_it_to_the_message_box_unless_it_is_being_sent(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let profile = temp_dir("edit-waiting-profile");
    let repo = temp_dir("edit-waiting-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let chat = runtime.create_chat(&pid).expect("create chat");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let (_, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    let picture = vec![(ImageMediaType::Png, TINY_PNG.to_vec())];
    let (planned, sending, stays) = state.update(vcx, |s, cx| {
        s.set_window_mode(sage_domain::chat::WorkbenchWindowMode::Agent, cx);
        s.select_chat(chat.clone(), cx);
        s.composer_drafts.insert(chat.clone(), "Half typed".into());
        assert!(s.queue_prompt_with_plan_and_images(&chat, "Plan it".into(), true, picture, cx));
        assert!(s.queue_prompt(&chat, "On its way".into(), cx));
        assert!(s.queue_prompt(&chat, "Stays".into(), cx));
        s.queued_prompts.get_mut(&chat).unwrap()[1].steering = true;
        s.capture_voice_pre_dictation_draft(&chat, "Half typed".into());
        (
            s.queued_prompts_for(&chat)[0].id,
            s.queued_prompts_for(&chat)[1].id,
            s.queued_prompts_for(&chat)[2].id,
        )
    });
    vcx.run_until_parked();
    let edit = |id: u64| Box::leak(format!("queued-edit-{id}").into_boxed_str()) as &'static str;
    assert!(vcx.debug_bounds(edit(planned)).is_none());
    state.update(vcx, |s, cx| {
        s.edit_queued_prompt(&chat, planned, cx);
        assert_eq!(s.queued_prompts_for(&chat).len(), 3);
        s.stop_voice_dictation_with_mode(false, cx);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds(edit(sending)).is_none());
    let pencil = vcx.debug_bounds(edit(planned)).expect("pencil").center();
    vcx.simulate_event(gpui::MouseDownEvent {
        position: pencil,
        click_count: 2,
        ..gpui::MouseDownEvent::default()
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        position: pencil,
        click_count: 2,
        ..gpui::MouseUpEvent::default()
    });
    assert_eq!(
        state.read_with(vcx, |s, _| s.queued_prompts_for(&chat).len()),
        3
    );
    vcx.simulate_click(pencil, Modifiers::default());
    state.update(vcx, |s, cx| s.edit_queued_prompt(&chat, planned, cx));
    vcx.run_until_parked();

    state.update(vcx, |s, cx| {
        assert_eq!(s.composer_drafts[&chat], "Plan it\n\nHalf typed");
        assert_eq!(s.attachments_for(&chat).len(), 1);
        assert_eq!(s.composer_plan_modes.get(&chat), Some(&true));
        s.edit_queued_prompt(&chat, sending, cx);
        let left = s.queued_prompts_for(&chat).iter().map(|q| q.id);
        assert_eq!(left.collect::<Vec<_>>(), [sending, stays]);
        assert!(s.restored_drafts.is_empty());
        assert!(s.queue_prompt(&chat, "A comment on an artifact".into(), cx));
        let better = "Plan it better".to_owned();
        assert!(s.queue_prompt_with_plan_and_images(&chat, better, true, Vec::new(), cx));
        assert!(s.queue_prompt_with_plan_and_images(&chat, "New".into(), false, Vec::new(), cx));
        let texts = s.queued_prompts_for(&chat).iter().map(|q| q.text.as_str());
        assert_eq!(
            texts.collect::<Vec<_>>(),
            [
                "Plan it better",
                "On its way",
                "Stays",
                "A comment on an artifact",
                "New"
            ]
        );
    });
    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn deleting_a_chat_stops_its_starting_message(cx: &mut TestAppContext) {
    let profile = temp_dir("deleted-send-profile");
    let repo = temp_dir("deleted-send-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let chat = runtime.create_chat(&pid).expect("create chat");

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.harnesses = vec![stub_available_harness()];
        s.selected_harness_id = Some("test-harness".into());
        s.dispatch_prompt_to_chat(Some(chat.clone()), "Deleted".into(), false, cx)
            .expect("dispatch");

        s.purge_chat_ephemeral_state(&chat, cx);

        assert!(!runtime.is_send_in_flight(&chat));
        assert!(!s.is_chat_busy(&chat));
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn voice_dictation_deep_links_voice_settings_and_inserts_transcript_into_draft(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let profile = temp_dir("voice-profile");
    let repo = temp_dir("voice-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let cid = runtime.create_chat(&pid).expect("create chat");

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.set_window_mode(sage_domain::chat::WorkbenchWindowMode::Agent, cx)
    });
    let (window, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));

    // 0. Platform-safe microphone permission status and zero-idle-worker idempotent stop contracts.
    let perm = runtime.microphone_permission_status();
    #[cfg(not(target_os = "macos"))]
    assert_eq!(perm, sage_voice::MicrophonePermissionStatus::SystemManaged);
    #[cfg(target_os = "macos")]
    assert_ne!(perm, sage_voice::MicrophonePermissionStatus::SystemManaged);
    assert!(!runtime.has_active_voice_worker());
    runtime.stop_voice_dictation(false);
    runtime.stop_voice_dictation(true);
    assert!(!runtime.has_active_voice_worker());

    // 1. Missing voice models deep-links directly to Settings, Voice (not Appearance).
    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.select_chat(cid.clone(), cx);
            s.start_or_toggle_voice_dictation(cid.clone(), cx);
            assert_eq!(s.requested_settings_section, Some(SettingsSection::Voice));
            assert!(s.settings_page_open());
            assert!(
                s.toasts
                    .last()
                    .is_some_and(|t| t.message.contains("Settings, Voice"))
            );
        });
    });

    // 2. Partial + multi-utterance final dictation inserts cleanly into textarea & persists draft.
    assert_eq!(append_voice_transcript("", "  hello "), "hello");
    assert_eq!(append_voice_transcript("hello", "world"), "hello world");
    assert_eq!(append_voice_transcript("hello ", "world"), "hello world");

    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.voice_state.dictating_chat_id = Some(cid.clone());
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "refactor the".into(),
                    stable_text: "refactor".into(),
                    unstable_tail: "the".into(),
                    is_final: false,
                },
                cx,
            );
            assert_eq!(s.voice_state.partial_text, "refactor the");
            assert_eq!(s.voice_state.stable_partial_text, "refactor");
            assert_eq!(s.voice_state.unstable_tail_text, "the");

            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "refactor the composer".into(),
                    stable_text: String::new(),
                    unstable_tail: String::new(),
                    is_final: true,
                },
                cx,
            );
            assert!(s.voice_state.stable_partial_text.is_empty());
            assert!(s.voice_state.unstable_tail_text.is_empty());
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "and add tests".into(),
                    stable_text: String::new(),
                    unstable_tail: String::new(),
                    is_final: true,
                },
                cx,
            );
        });
    });
    state.update(vcx, |s, cx| s.navigate_back(cx));
    vcx.run_until_parked();

    vcx.update(|_, cx| {
        let ta = window.read(cx).primary_composer_textarea(cx);
        assert_eq!(
            ta.read(cx).value().as_ref(),
            "refactor the composer and add tests"
        );
        assert_eq!(
            state.read(cx).composer_drafts.get(&cid).map(String::as_str),
            Some("refactor the composer and add tests")
        );
    });

    // 3. Stop & Insert flush fallback preserves unfinalized partial when worker exits cleanly.
    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.voice_state.dictating_chat_id = Some(cid.clone());
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "right now".into(),
                    stable_text: "right".into(),
                    unstable_tail: "now".into(),
                    is_final: false,
                },
                cx,
            );
            s.stop_voice_dictation_with_mode(true, cx);
            s.handle_backend_event(
                BackendEvent::VoiceDictationEnded {
                    session_id: String::new(),
                    error: None,
                },
                cx,
            );
        });
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        let ta = window.read(cx).primary_composer_textarea(cx);
        assert_eq!(
            ta.read(cx).value().as_ref(),
            "refactor the composer and add tests right now"
        );
    });

    // 4. Cancel discards unfinalized partial text without touching the draft.
    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.voice_state.dictating_chat_id = Some(cid.clone());
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "discard me".into(),
                    stable_text: "discard".into(),
                    unstable_tail: "me".into(),
                    is_final: false,
                },
                cx,
            );
            s.stop_voice_dictation_with_mode(false, cx);
            s.handle_backend_event(
                BackendEvent::VoiceDictationEnded {
                    session_id: String::new(),
                    error: None,
                },
                cx,
            );
        });
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        let ta = window.read(cx).primary_composer_textarea(cx);
        assert_eq!(
            ta.read(cx).value().as_ref(),
            "refactor the composer and add tests right now"
        );
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn voice_waveform_history_cancel_restore_stop_keep_and_stop_send_contracts(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let profile = temp_dir("voice-wave-profile");
    let repo = temp_dir("voice-wave-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let cid = runtime.create_chat(&pid).expect("create chat");

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, _| {
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent
    });
    let (window, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));

    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.harnesses = vec![stub_available_harness()];
            s.selected_harness_id = Some("test-harness".into());
            s.select_chat(cid.clone(), cx);
            s.composer_drafts
                .insert(cid.clone(), "Keep this draft".into());
            cx.notify();
        });
    });
    vcx.run_until_parked();

    // 1. Rolling 96-sample waveform_samples history shifts left, normalizes into 0..=1, and stays bounded.
    vcx.update(|_, cx| {
        let initial = state.read(cx).voice_live_metrics();
        assert_eq!(initial.waveform_samples.len(), 96);
        assert!(initial.waveform_samples.iter().all(|&v| v == 0.0));

        // Feed 10 silent frames, a speech burst, then 100 quiet frames (>96 total).
        for _ in 0..10 {
            runtime.record_voice_audio_level(0.001);
        }
        let silent = state.read(cx).voice_live_metrics();
        assert_eq!(silent.waveform_samples.len(), 96);
        assert!(silent.waveform_samples.iter().all(|&v| v < 0.04));

        runtime.record_voice_audio_level(0.08);
        runtime.record_voice_audio_level(0.10);
        let during_speech = state.read(cx).voice_live_metrics();
        assert_eq!(during_speech.waveform_samples.len(), 96);
        assert!(during_speech.speaking);
        let peak_right = *during_speech.waveform_samples.last().unwrap();
        assert!(peak_right > 0.35 && peak_right <= 1.0);

        // Push 20 silent samples: earlier speech peak must have shifted left by 20 slots.
        for _ in 0..20 {
            runtime.record_voice_audio_level(0.0);
        }
        let shifted = state.read(cx).voice_live_metrics();
        assert_eq!(shifted.waveform_samples.len(), 96);
        assert!(shifted.waveform_samples[75] > 0.35);
        assert!(*shifted.waveform_samples.last().unwrap() < 0.04);

        // Push 110 more samples: length never exceeds 96 and all values remain within 0.0..=1.0.
        for idx in 0..110 {
            runtime.record_voice_audio_level(if idx % 3 == 0 { 0.05 } else { 0.0 });
        }
        let bounded = state.read(cx).voice_live_metrics();
        assert_eq!(bounded.waveform_samples.len(), 96);
        assert!(
            bounded
                .waveform_samples
                .iter()
                .all(|&v| v.is_finite() && (0.0..=1.0).contains(&v))
        );
    });

    // 2. Cancel discards BOTH finalized dictated utterances and interim tail, restoring pre-dictation draft.
    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.capture_voice_pre_dictation_draft(&cid, "Keep this draft".into());
            s.voice_state.dictating_chat_id = Some(cid.clone());
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "plus spoken words".into(),
                    stable_text: String::new(),
                    unstable_tail: String::new(),
                    is_final: true,
                },
                cx,
            );
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "and live tail".into(),
                    stable_text: "and live".into(),
                    unstable_tail: "tail".into(),
                    is_final: false,
                },
                cx,
            );
            cx.notify();
        });
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        // While dictating, finalized text merged into textarea & live partial is tracked.
        let ta = window.read(cx).primary_composer_textarea(cx);
        assert_eq!(
            ta.read(cx).value().as_ref(),
            "Keep this draft plus spoken words"
        );
        assert_eq!(state.read(cx).voice_state.partial_text, "and live tail");

        // Cancel restores pre-dictation draft and ignores stale late worker events.
        state.update(cx, |s, cx| {
            s.stop_voice_dictation_with_mode(false, cx);
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "stale late final".into(),
                    stable_text: String::new(),
                    unstable_tail: String::new(),
                    is_final: true,
                },
                cx,
            );
            s.handle_backend_event(
                BackendEvent::VoiceDictationEnded {
                    session_id: String::new(),
                    error: None,
                },
                cx,
            );
        });
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        let ta = window.read(cx).primary_composer_textarea(cx);
        assert_eq!(ta.read(cx).value().as_ref(), "Keep this draft");
        assert_eq!(
            state.read(cx).composer_drafts.get(&cid).map(String::as_str),
            Some("Keep this draft")
        );
        assert!(state.read(cx).pending_send_turns.is_empty());
        // Waveform telemetry reset cleanly to 96 zeros on stop.
        assert!(
            state
                .read(cx)
                .voice_live_metrics()
                .waveform_samples
                .iter()
                .all(|&v| v == 0.0)
        );
    });

    // 3. Stop & Keep commits finalized + interim text into the textarea for editing without sending.
    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.capture_voice_pre_dictation_draft(&cid, "Keep this draft".into());
            s.voice_state.dictating_chat_id = Some(cid.clone());
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "with tests".into(),
                    stable_text: String::new(),
                    unstable_tail: String::new(),
                    is_final: true,
                },
                cx,
            );
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "please".into(),
                    stable_text: String::new(),
                    unstable_tail: "please".into(),
                    is_final: false,
                },
                cx,
            );
            s.stop_voice_dictation_with_mode(true, cx);
            assert!(s.voice_state.stopping);
            // Worker finishes final decode pass and emits trailing words in Final before SessionEnded:
            // must supersede the older partial cleanly without losing or duplicating words.
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "please ASAP".into(),
                    stable_text: String::new(),
                    unstable_tail: String::new(),
                    is_final: true,
                },
                cx,
            );
            s.handle_backend_event(
                BackendEvent::VoiceDictationEnded {
                    session_id: String::new(),
                    error: None,
                },
                cx,
            );
        });
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        let ta = window.read(cx).primary_composer_textarea(cx);
        assert_eq!(
            ta.read(cx).value().as_ref(),
            "Keep this draft with tests please ASAP"
        );
        assert!(state.read(cx).pending_send_turns.is_empty());
        assert!(!state.read(cx).voice_state.stopping);
    });

    // 3b. Word-by-word stable vs active_tail split + high-contrast sky-blue highlight contracts.
    assert_eq!(
        split_voice_display_segments(
            "Hello",
            "we should fix",
            "this ASAP",
            "we should fix this ASAP"
        ),
        ("Hello we should fix".to_owned(), "this ASAP".to_owned())
    );
    assert_eq!(
        split_voice_display_segments("", "", "never highlight an entire five word clause", ""),
        (
            "never highlight an entire five".to_owned(),
            "word clause".to_owned()
        )
    );
    let dark_p = SagePalette::dark();
    let light_p = SagePalette::light();
    let dark_hi = voice_active_word_color(&dark_p);
    let light_hi = voice_active_word_color(&light_p);
    assert_ne!(
        dark_hi, dark_p.accent,
        "active word highlight must use bright sky-blue, not dark indigo accent"
    );
    assert!(
        dark_hi.l >= 0.62 && dark_hi.h >= 0.55 && dark_hi.h <= 0.65,
        "dark sky-blue highlight must stay bright and readable: {dark_hi:?}"
    );
    assert!(
        light_hi.l <= 0.58 && light_hi.h >= 0.55 && light_hi.h <= 0.66,
        "light blue highlight must maintain clear contrast on white: {light_hi:?}"
    );

    // 4. Lossless Stop & Send awaits worker Final flush before dispatching PendingSendTurn.
    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.composer_drafts.insert(cid.clone(), "Ship".into());
            s.capture_voice_pre_dictation_draft(&cid, "Ship".into());
            s.voice_state.dictating_chat_id = Some(cid.clone());
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "the waveform".into(),
                    stable_text: "the".into(),
                    unstable_tail: "waveform".into(),
                    is_final: false,
                },
                cx,
            );
            s.begin_voice_stop_and_send(cid.clone(), false, cx);
            assert!(s.voice_state.stopping);
            assert!(
                s.pending_send_turns.is_empty(),
                "Stop & Send must wait for Final flush before dispatching"
            );
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "the waveform ASAP".into(),
                    stable_text: String::new(),
                    unstable_tail: String::new(),
                    is_final: true,
                },
                cx,
            );
            s.handle_backend_event(
                BackendEvent::VoiceDictationEnded {
                    session_id: String::new(),
                    error: None,
                },
                cx,
            );
            assert!(s.voice_state.dictating_chat_id.is_none());
            assert!(!s.voice_state.stopping);
            assert!(s.voice_state.partial_text.is_empty());
            assert!(!s.composer_drafts.contains_key(&cid));
            let pending = s
                .pending_send_turns
                .get(&cid)
                .expect("Stop & Send must dispatch once Final + SessionEnded arrive");
            assert_eq!(pending.display_text, "Ship the waveform ASAP");

            // Synchronous fallback when no worker is active also dispatches cleanly, and empty fails.
            s.cancel_active_send_or_turn(&cid, cx);
            s.restored_drafts.clear();
            s.composer_drafts.remove(&cid);
            assert!(s.stop_voice_dictation_and_send(&cid, false, cx).is_err());
            assert!(s.pending_send_turns.is_empty());
        });
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn composer_ctrl_v_paste_handles_text_rich_clipboard_and_images_cleanly(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);

    // Table-driven clipboard classification contracts.
    let png = Image::from_bytes(ImageFormat::Png, TINY_PNG.to_vec());
    assert!(matches!(
        classify_clipboard_paste(&ClipboardItem::new_string("hello paste".into())),
        ClipboardPastePayload::Text(ref t) if t == "hello paste"
    ));
    let rich_text_and_img = ClipboardItem {
        entries: vec![
            ClipboardEntry::Image(png.clone()),
            ClipboardEntry::String(ClipboardString::new("spreadsheet cell".into())),
        ],
    };
    assert!(matches!(
        classify_clipboard_paste(&rich_text_and_img),
        ClipboardPastePayload::Text(ref t) if t == "spreadsheet cell"
    ));
    let empty_text_and_img = ClipboardItem {
        entries: vec![
            ClipboardEntry::String(ClipboardString::new(String::new())),
            ClipboardEntry::Image(png.clone()),
        ],
    };
    assert!(matches!(
        classify_clipboard_paste(&empty_text_and_img),
        ClipboardPastePayload::Image(_)
    ));
    let img_only = ClipboardItem {
        entries: vec![ClipboardEntry::Image(png.clone())],
    };
    assert!(matches!(
        classify_clipboard_paste(&img_only),
        ClipboardPastePayload::Image(_)
    ));
    assert!(matches!(
        classify_clipboard_paste(&ClipboardItem {
            entries: Vec::new()
        }),
        ClipboardPastePayload::Empty
    ));

    // Live ComposerView Paste action integration via focused textarea.
    let profile = temp_dir("paste-profile");
    let repo = temp_dir("paste-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let cid = runtime.create_chat(&pid).expect("create chat");

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, _| {
        s.window_mode = sage_domain::chat::WorkbenchWindowMode::Agent
    });
    state.update(cx, |s, cx| s.select_chat(cid.clone(), cx));
    let (window, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    vcx.run_until_parked();

    // 1. Plain text Paste registers in textarea and persists to composer_drafts immediately.
    vcx.update(|win, cx| {
        let ta = window.read(cx).primary_composer_textarea(cx);
        let fh = ta.read(cx).focus_handle(cx);
        win.focus(&fh, cx);
        cx.write_to_clipboard(ClipboardItem::new_string("pasted from clipboard".into()));
        win.dispatch_action(Box::new(gpui_component::input::Paste), cx);
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        let ta = window.read(cx).primary_composer_textarea(cx);
        assert_eq!(ta.read(cx).value().as_ref(), "pasted from clipboard");
        assert_eq!(
            state.read(cx).composer_drafts.get(&cid).map(String::as_str),
            Some("pasted from clipboard")
        );
        assert!(state.read(cx).attachments_for(&cid).is_empty());
    });

    // 2. Rich clipboard (text + image preview) pastes text and NEVER swallows it as an image.
    vcx.update(|win, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![
                ClipboardEntry::Image(png.clone()),
                ClipboardEntry::String(ClipboardString::new(" + rich text".into())),
            ],
        });
        win.dispatch_action(Box::new(gpui_component::input::Paste), cx);
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        let ta = window.read(cx).primary_composer_textarea(cx);
        assert_eq!(
            ta.read(cx).value().as_ref(),
            "pasted from clipboard + rich text"
        );
        assert!(state.read(cx).attachments_for(&cid).is_empty());
    });

    // 3. Image-only clipboard attaches thumbnail chip without binary garbage in textarea.
    vcx.update(|win, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::Image(png.clone())],
        });
        win.dispatch_action(Box::new(gpui_component::input::Paste), cx);
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        let ta = window.read(cx).primary_composer_textarea(cx);
        assert_eq!(
            ta.read(cx).value().as_ref(),
            "pasted from clipboard + rich text"
        );
        let atts = state.read(cx).attachments_for(&cid);
        assert_eq!(atts.len(), 1);
        assert_eq!(atts[0].label, "pasted-image.png");
        assert!(atts[0].image_preview.is_some());
    });
    let names = std::fs::read_to_string(profile.join("attachment-names.json")).unwrap();
    assert!(names.contains("pasted-image.png"));

    let notices = |cx: &gpui::App| state.read(cx).composer_notices(&cid, false).concat();
    for name in ["notes.txt", ".env"] {
        let file = repo.join(name);
        fs::write(&file, "TOKEN=1").unwrap();
        vcx.update(|win, cx| {
            assert_eq!(notices(cx), "");
            cx.write_to_clipboard(ClipboardItem {
                entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
                    vec![file].into(),
                ))],
            });
            win.dispatch_action(Box::new(gpui_component::input::Paste), cx);
        });
        vcx.run_until_parked();
    }
    vcx.update(|_, cx| {
        assert_eq!(state.read(cx).attachments_for(&cid).len(), 3);
        assert!(notices(cx).starts_with(".env may hold passwords or keys."));
    });

    // 4. Unsupported clipboard image format emits an explicit error toast (no silent failure).
    vcx.update(|win, cx| {
        let bad_gif = Image::from_bytes(ImageFormat::Gif, b"GIF89a".to_vec());
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::Image(bad_gif)],
        });
        win.dispatch_action(Box::new(gpui_component::input::Paste), cx);
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        assert!(
            state
                .read(cx)
                .toasts
                .last()
                .is_some_and(|t| t.is_error && t.message.contains("Unsupported clipboard image"))
        );
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn text_typed_in_a_new_chat_is_there_again_after_leaving_it(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = temp_dir("unsent-profile");
    let repo = temp_dir("unsent-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let other_chat = runtime.create_chat(&pid).expect("create chat");

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.active_chat_id = None;
        s.harnesses = vec![stub_available_harness()];
        s.set_window_mode(sage_domain::chat::WorkbenchWindowMode::Agent, cx);
    });
    let (window, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    let shown = |vcx: &mut gpui::VisualTestContext| {
        vcx.run_until_parked();
        window.read_with(vcx, |view, cx| view.composer_snapshot(false, cx).1)
    };
    let leave_and_open_a_new_chat = |vcx: &mut gpui::VisualTestContext| {
        state.update(vcx, |s, cx| {
            assert!(s.select_chat_in_project(&pid, other_chat.clone(), cx));
        });
        assert_eq!(shown(vcx), "");
        state.update(vcx, |s, cx| s.create_projectless_new_chat(cx));
    };

    vcx.update(|win, cx| {
        let composer = window.read(cx).primary_composer_textarea(cx);
        composer.focus_handle(cx).focus(win, cx);
    });
    vcx.simulate_input("first idea");
    assert_eq!(shown(vcx), "first idea");
    leave_and_open_a_new_chat(vcx);
    assert_eq!(shown(vcx), "first idea");

    vcx.simulate_input(" grows");
    let full = Some(SessionAccessMode::FullAccess);
    state.update(vcx, |s, cx| {
        s.select_access_mode_for_chat(&other_chat, full, cx);
        s.chat_selections.retain(|chat, _| *chat == other_chat);
    });
    leave_and_open_a_new_chat(vcx);
    assert_eq!(shown(vcx), "first idea grows");
    state.update(vcx, |s, cx| {
        assert_eq!(s.selected_access_mode, None);
        let unsent_chat = s.active_chat_key();
        s.select_access_mode_for_chat(&unsent_chat, full, cx);
        s.create_projectless_new_chat(cx);
        assert_eq!(s.selected_access_mode, full, "New chat keeps the choice");
        s.composer_drafts
            .insert(DRAFT_CHAT_KEY.into(), "Typed without a chat".into());
        s.select_chat_in_project(&pid, other_chat.clone(), cx);
        assert_eq!(s.selected_access_mode, full);
        s.create_chat_in_project(&pid, cx).expect("project chat");
        assert_eq!(s.selected_access_mode, None);
    });
    assert_eq!(shown(vcx), "", "a project's new chat starts blank");

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}
