use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, TestAppContext};
use sage_core::artifacts::CreateAnnotationInput;
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_chat::agent::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationStore, SelectionSource,
    TextSelectionAnchor, compose_annotations_feedback,
};
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime, RuntimeEvent};
use sage_gpui_core::state::{VoiceTarget, WorkbenchState};
use sage_gpui_shell::shell::WorkbenchView;
use sage_test_support::TestTempDir;

#[cfg(not(target_os = "macos"))]
use crate::voice_models;

fn dictated(session_id: &str, target: VoiceTarget, text: &str, is_final: bool) -> BackendEvent {
    BackendEvent::VoiceDictationEvent {
        session_id: session_id.into(),
        target_chat_id: target.to_wire_key(),
        text: text.into(),
        stable_text: String::new(),
        unstable_tail: String::new(),
        is_final,
    }
}

fn ended(session_id: &str) -> BackendEvent {
    BackendEvent::VoiceDictationEnded {
        session_id: session_id.into(),
        error: None,
    }
}

fn chat(id: &str) -> VoiceTarget {
    let chat_key = id.into();
    VoiceTarget::Composer { chat_key }
}

fn note(id: &str) -> VoiceTarget {
    let target_id = id.into();
    VoiceTarget::Annotation { target_id }
}

#[gpui::test]
fn words_spoken_for_a_comment_never_reach_the_message_box(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = TestTempDir::new("sage-dictation");
    let runtime = BackendRuntime::open_in(profile.to_owned()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, cx| {
        s.select_chat("chat".into(), cx);
        s.composer_drafts.insert("chat".into(), "A draft".into());
        s.annotation_voice.active_target_id = Some("plan".into());
    });
    let saved = Rc::new(RefCell::new(Vec::new()));
    let on_save = Rc::clone(&saved);
    let (comment, vcx) = cx.add_window_view(|window, cx| {
        let anchor = TextSelectionAnchor {
            source: SelectionSource::ArtifactPreview,
            target_id: "plan".into(),
            quote: "one worker".into(),
            anchor_label: "Selection".into(),
            anchor_x: 320.0,
            anchor_y: 180.0,
        };
        let callbacks = AnnotationComposerCallbacks {
            on_save: Rc::new(move |_, body, _, _| {
                on_save.borrow_mut().push(body);
                true
            }),
            on_cancel: Rc::new(|_, _| {}),
            on_delete: None,
        };
        AnnotationComposerView::new(
            state.clone(),
            "plan".into(),
            anchor,
            None,
            callbacks,
            window,
            cx,
        )
    });
    state.update(vcx, |s, cx| {
        for (text, is_final) in [("clarify", false), ("Clarify it", true), ("now", false)] {
            s.handle_backend_event(dictated("", note("plan"), text, is_final), cx);
        }
        s.stop_annotation_voice_dictation(cx);
        s.handle_backend_event(ended(""), cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| comment.update(cx, |view, cx| view.submit(window, cx)));
    assert_eq!(*saved.borrow(), ["Clarify it now"]);

    state.update(vcx, |s, cx| {
        s.annotation_voice.active_target_id = Some("plan".into());
        s.handle_backend_event(dictated("", note("plan"), "discard this", false), cx);
        s.cancel_annotation_voice_dictation(cx);
        s.handle_backend_event(ended(""), cx);
        assert_eq!(s.take_annotation_voice_insert("plan"), None);
        assert_eq!(s.composer_drafts["chat"], "A draft");
        assert!(s.voice_dictation_insert.is_none());

        s.voice_state.dictating_chat_id = Some("chat".into());
        s.handle_backend_event(dictated("", chat("chat"), "for the chat", true), cx);
        assert_eq!(s.take_annotation_voice_insert("plan"), None);
        let words = s.voice_dictation_insert.as_ref();
        assert_eq!(words.unwrap().1, "for the chat");
    });
}

#[test]
fn only_open_comments_go_to_the_agent_as_last_edited() {
    let mut comments = AnnotationStore::default();
    let mut add = |quote: &str, comment: &str| {
        comments.add(CreateAnnotationInput {
            id: String::new(),
            project_id: "project".into(),
            chat_id: "chat".into(),
            artifact_id: "plan".into(),
            version: Some(2),
            quote: quote.into(),
            anchor: "L42".into(),
            anchor_kind: None,
            anchor_json: None,
            comment: comment.into(),
            now_ms: 100,
        })
    };
    assert!(add("a quote", "  ").is_err());
    let resolved = add("a quote", "Already done").unwrap();
    let open = add("First line\nSecond line", "Split it").unwrap();
    assert!(comments.edit_comment(&open.id, " ").is_err());
    comments.edit_comment(&open.id, "Join them").unwrap();
    assert_eq!(comments.toggle_resolved(&resolved.id), Some(true));
    let feedback = |comments: &AnnotationStore, id: Option<&str>| {
        compose_annotations_feedback("Plan", id, &comments.notes_for("plan")).unwrap()
    };
    let sent = feedback(&comments, Some("plan"));
    assert!(sent.contains("artifact_id=\"plan\""), "{sent}");
    assert!(sent.contains("sage_patch_artifact"), "{sent}");
    assert!(sent.contains("resolved_annotation_ids=["), "{sent}");
    assert!(sent.contains("> First line\n> Second line\n"), "{sent}");
    assert!(sent.contains("Comment: Join them"), "{sent}");
    assert!(!sent.contains("Already done"), "{sent}");
    let unsaved = feedback(&comments, None);
    assert!(!unsaved.contains("artifact_id="), "{unsaved}");
    assert!(!unsaved.contains("sage_patch_artifact"), "{unsaved}");
    assert_eq!(comments.toggle_resolved(&resolved.id), Some(false));
    assert!(feedback(&comments, Some("plan")).contains("Already done"));
}

/// The stand-in voice models are big, so every check that needs them is in this one test.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn a_dictation_ends_once_and_never_touches_the_next_one(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = voice_models::ProfileWithVoiceModels::new();
    let runtime = BackendRuntime::open_in(profile.path().to_owned()).unwrap();

    let mut events = runtime.subscribe_runtime_events();
    let mut next_end = |limit: Duration| {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            match events.try_recv() {
                Ok(RuntimeEvent::Local(BackendEvent::VoiceDictationEnded {
                    session_id,
                    error,
                })) => {
                    return Some((session_id, error));
                }
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        None
    };
    let session = runtime.start_voice_dictation("chat".into()).unwrap();
    runtime.stop_voice_dictation(true);
    assert!(!runtime.has_active_voice_worker());
    assert_eq!(next_end(Duration::from_secs(10)), Some((session, None)));
    assert_eq!(next_end(Duration::from_millis(300)), None);

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.start_or_toggle_voice_dictation("chat".into(), cx);
        let first = s.voice_state.session_id.clone();
        s.start_annotation_voice_dictation("note".into(), cx);
        let second = s.annotation_voice.session_id.clone();
        assert!(!first.is_empty() && !second.is_empty() && first != second);
        s.handle_backend_event(dictated(&first, chat("chat"), "too late", true), cx);
        s.handle_backend_event(ended(&first), cx);
        assert_eq!(s.active_voice_target(), Some(note("note")));
        assert!(s.is_recording());
        assert!(s.voice_dictation_insert.is_none());

        s.cancel_annotation_voice_dictation(cx);
        s.start_annotation_voice_dictation("note".into(), cx);
        s.handle_backend_event(dictated(&second, note("note"), "too late", true), cx);
        s.handle_backend_event(ended(&second), cx);
        assert_eq!(s.active_voice_target(), Some(note("note")));
        assert!(s.take_annotation_voice_insert("note").is_none());

        let third = s.annotation_voice.session_id.clone();
        s.stop_annotation_voice_dictation(cx);
        s.start_or_toggle_voice_dictation("chat".into(), cx);
        s.handle_backend_event(dictated(&third, note("note"), "last words", true), cx);
        s.handle_backend_event(ended(&third), cx);
        assert_eq!(s.active_voice_target(), Some(chat("chat")));
        let words = s.take_annotation_voice_insert("note");
        assert_eq!(words.as_deref(), Some("last words"));
        s.stop_voice_dictation_with_mode(false, cx);

        for in_a_note in [false, true] {
            s.composer_drafts.insert("deleted".into(), "typed".into());
            if in_a_note {
                s.start_annotation_voice_dictation("chat-primary-deleted".into(), cx);
            } else {
                s.start_or_toggle_voice_dictation("deleted".into(), cx);
            }
            s.purge_chat_ephemeral_state("other", cx);
            assert!(s.is_recording(), "in a note: {in_a_note}");
            s.purge_chat_ephemeral_state("deleted", cx);
            assert!(!s.is_recording(), "in a note: {in_a_note}");
            assert!(!runtime.has_active_voice_worker());
            assert!(!s.composer_drafts.contains_key("deleted"));
        }
    });
    runtime.shutdown_background_workers();
}

#[gpui::test]
fn a_recording_sign_stops_dictation_from_another_chat(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = TestTempDir::new("sage-dictation");
    let runtime = BackendRuntime::open_in(profile.to_owned()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let (_, vcx) = cx.add_window_view(|win, cx| {
        WorkbenchView::new_with_titlebar(
            state.clone(),
            std::rc::Rc::new(sage_gpui_titlebar::render_titlebar),
            win,
            cx,
        )
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("titlebar-recording").is_none());

    state.update(vcx, |s, cx| {
        s.select_chat("other".into(), cx);
        s.voice_state.dictating_chat_id = Some("chat".into());
        s.voice_state.session_id = "one".into();
        s.handle_backend_event(dictated("one", chat("chat"), "kept words", true), cx);
        cx.notify();
    });
    for mode in [WorkbenchWindowMode::Editor, WorkbenchWindowMode::Agent] {
        state.update(vcx, |s, cx| s.set_window_mode(mode, cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("titlebar-recording").is_some(), "{mode:?}");
    }
    let stop = vcx.debug_bounds("titlebar-recording-stop").unwrap();
    vcx.simulate_click(stop.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("titlebar-recording").is_none());

    state.update(vcx, |s, cx| {
        s.handle_backend_event(ended("one"), cx);
        assert!(s.active_voice_target().is_none());
        s.select_chat("chat".into(), cx);
    });
    vcx.run_until_parked();
    let draft = state.read_with(vcx, |s, _| s.composer_drafts.get("chat").cloned());
    assert_eq!(draft.as_deref(), Some("kept words"));
}

#[test]
fn cancelled_voice_download_arrives_through_runtime_events() {
    if sage_voice::current_ort_runtime_spec().is_none() {
        return;
    }
    let dir = TestTempDir::new("sage-voice-cancel-runtime-event");
    let runtime = BackendRuntime::open_in(dir.to_path_buf()).unwrap();
    let mut events = runtime.subscribe_runtime_events();
    runtime
        .start_voice_download(sage_voice::RECOMMENDED_VOICE_MODEL)
        .unwrap();
    runtime.cancel_voice_download();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(RuntimeEvent::Local(BackendEvent::VoiceDownloadFinished(res))) => {
                assert!(
                    res.is_err(),
                    "cancelled download must report error: {res:?}"
                );
                runtime.shutdown_background_workers();
                return;
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    panic!("VoiceDownloadFinished did not arrive through subscribe_runtime_events");
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn an_unreachable_model_folder_ends_the_dictation_in_voice_settings(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = TestTempDir::new("sage-voice-folder-gone");
    let runtime = BackendRuntime::open_in(profile.to_owned()).unwrap();
    let mut preferences = runtime.settings().voice_preferences().unwrap();
    preferences.model_folder = Some(profile.join("gone").display().to_string());
    runtime
        .settings()
        .set_voice_preferences(preferences)
        .unwrap();
    let mut events = runtime.subscribe_runtime_events();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));

    state.update(cx, |s, cx| {
        s.start_or_toggle_voice_dictation("chat".into(), cx);
        assert!(s.is_recording(), "the folder is read later");
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let missing = loop {
        match events.try_recv() {
            Ok(RuntimeEvent::Local(event @ BackendEvent::VoiceModelMissing { .. })) => break event,
            _ => assert!(Instant::now() < deadline, "the missing model was not told"),
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    state.update(cx, |s, cx| {
        s.handle_backend_event(missing, cx);
        assert!(!s.is_recording());
        let voice = sage_gpui_core::state::SettingsSection::Voice;
        assert_eq!(s.requested_settings_section, Some(voice));
    });
    runtime.shutdown_background_workers();
}
