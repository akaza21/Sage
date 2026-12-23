//! Black-box contract tests for Wave 3 Lane 4 (`annotate-voice`):
//!
//! Contracts locked in:
//! 1. `VoiceTarget::Annotation` routing vs `VoiceTarget::Composer` isolation: wire-key round-trip,
//!    Settings -> Voice deep-link when models are missing, live interim + multi-utterance final
//!    transcript streaming into `AnnotationComposerView` with zero leakage to `composer_drafts`,
//!    flush-on-stop fallback, and clean `Cancel` discard.
//! 2. Structured annotation Markdown feedback formatting (`compose_annotations_feedback`) with
//!    quoted anchors, resolved-item filtering, `Ask Sage` citation chip staging, and
//!    viewport-clamped floating popover placement.
//! 3. `AnnotationStore` state machine transitions (`Add`, `Resolve`, `Reopen`, `Toggle`, `Edit`,
//!    `Delete`) and bounded capacity enforcement.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, TestAppContext};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui::agent::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationStatus, AnnotationStore,
    MAX_ANNOTATIONS_PER_TARGET, NewAnnotation, SELECTION_POPOVER_HEIGHT, SELECTION_POPOVER_WIDTH,
    SelectionSource, TextSelectionAnchor, clamp_selection_popover, compose_annotations_feedback,
    format_citation_payload, stage_citation_chip_in_composer,
};
use sage_gpui::runtime::{BackendEvent, BackendRuntime};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    ActiveOverlay, CitationSource, ComposerCitationMeta, DRAFT_CHAT_KEY, SettingsSection,
    VoiceTarget, WorkbenchState,
};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-w3-ann-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[gpui::test]
fn voice_target_annotation_routing_is_isolated_from_composer(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = temp_dir("voice-iso-profile");
    let repo = temp_dir("voice-iso-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let pid = snap.project.expect("project").id;
    let cid = runtime.create_chat(&pid).expect("create chat");

    // 1. Typed VoiceTarget wire-key round-trip never collides with Composer keys.
    for target in [
        VoiceTarget::Composer {
            chat_key: cid.clone(),
        },
        VoiceTarget::Composer {
            chat_key: DRAFT_CHAT_KEY.into(),
        },
        VoiceTarget::Annotation {
            target_id: "art-1:ann-composer".into(),
        },
    ] {
        let decoded = VoiceTarget::from_wire_key(&target.to_wire_key());
        assert_eq!(decoded, target);
    }

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.select_chat(cid.clone(), cx);
        s.composer_drafts
            .insert(cid.clone(), "Existing composer draft".into());
    });

    // 2. Missing voice models deep-links directly to Settings -> Voice with helpful toast.
    state.update(cx, |s, cx| {
        s.start_annotation_voice_dictation("art-1".into(), cx);
        assert_eq!(s.requested_settings_section, Some(SettingsSection::Voice));
        assert_eq!(s.overlay, Some(ActiveOverlay::SettingsModal));
        assert!(
            s.toasts
                .last()
                .is_some_and(|t| !t.is_error && t.message.contains("Settings -> Voice"))
        );
        s.overlay = None;
        cx.notify();
    });

    // 3. Annotation dictation streams into AnnotationComposerView with zero Composer leakage.
    let saved: Rc<RefCell<Vec<(TextSelectionAnchor, String)>>> = Rc::new(RefCell::new(Vec::new()));
    let saved_clone = Rc::clone(&saved);
    let anchor = TextSelectionAnchor {
        source: SelectionSource::ArtifactPreview,
        target_id: "art-1".into(),
        quote: "Use a single worker process".into(),
        anchor_label: "Architecture".into(),
        anchor_x: 320.0,
        anchor_y: 180.0,
    };
    let (composer_view, vcx) = cx.add_window_view(|win, cx| {
        AnnotationComposerView::new(
            state.clone(),
            "art-1".into(),
            anchor.clone(),
            AnnotationComposerCallbacks {
                on_save: Rc::new(move |a, body, _, _| {
                    saved_clone.borrow_mut().push((a, body));
                    true
                }),
                on_cancel: Rc::new(|_, _| {}),
                on_delete: None,
            },
            win,
            cx,
        )
    });

    let ann_wire = VoiceTarget::Annotation {
        target_id: "art-1".into(),
    }
    .to_wire_key();
    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.annotation_voice.active_target_id = Some("art-1".into());
            assert_eq!(
                s.active_voice_target(),
                Some(VoiceTarget::Annotation {
                    target_id: "art-1".into()
                })
            );
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: ann_wire.clone(),
                    text: "clarify the retry".into(),
                    stable_text: "clarify the".into(),
                    unstable_tail: "retry".into(),
                    is_final: false,
                },
                cx,
            );
            let snap = s.annotation_voice_snapshot(Some("art-1"));
            assert!(snap.active);
            assert_eq!(snap.interim_text, "clarify the retry");
            assert_eq!(snap.stable_interim_text, "clarify the");
            assert_eq!(snap.unstable_tail_text, "retry");
            assert!(s.voice_state.partial_text.is_empty());
            assert!(s.voice_dictation_insert.is_none());

            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: ann_wire.clone(),
                    text: "Clarify the retry backoff".into(),
                    stable_text: String::new(),
                    unstable_tail: String::new(),
                    is_final: true,
                },
                cx,
            );
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: ann_wire.clone(),
                    text: "in section two".into(),
                    stable_text: "in section".into(),
                    unstable_tail: "two".into(),
                    is_final: false,
                },
                cx,
            );
            s.stop_annotation_voice_dictation(cx);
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

    vcx.update(|win, cx| {
        assert_eq!(
            composer_view.read(cx).draft_text(cx),
            "Clarify the retry backoff in section two"
        );
        // Composer draft and Composer voice queue remained 100% untouched.
        let s = state.read(cx);
        assert_eq!(
            s.composer_drafts.get(&cid).map(String::as_str),
            Some("Existing composer draft")
        );
        assert!(s.voice_dictation_insert.is_none());
        assert!(s.voice_state.partial_text.is_empty());

        composer_view.update(cx, |view, cx| view.submit(win, cx));
    });
    assert_eq!(saved.borrow().len(), 1);
    assert_eq!(
        saved.borrow()[0].1,
        "Clarify the retry backoff in section two"
    );

    // 4. Cancel discards interim annotation speech; Composer voice never leaks into Annotation.
    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.annotation_voice.active_target_id = Some("art-1".into());
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: ann_wire.clone(),
                    text: "discard this speech".into(),
                    stable_text: "discard this".into(),
                    unstable_tail: "speech".into(),
                    is_final: false,
                },
                cx,
            );
            s.cancel_annotation_voice_dictation(cx);
            s.handle_backend_event(
                BackendEvent::VoiceDictationEnded {
                    session_id: String::new(),
                    error: None,
                },
                cx,
            );
            assert!(s.take_annotation_voice_insert("art-1").is_none());

            // Composer event routes strictly to Composer, never to annotation snapshot.
            s.voice_state.dictating_chat_id = Some(cid.clone());
            s.handle_backend_event(
                BackendEvent::VoiceDictationEvent {
                    session_id: String::new(),
                    target_chat_id: cid.clone(),
                    text: "composer only".into(),
                    stable_text: String::new(),
                    unstable_tail: String::new(),
                    is_final: true,
                },
                cx,
            );
            assert!(!s.annotation_voice_snapshot(Some("art-1")).active);
            assert!(s.take_annotation_voice_insert("art-1").is_none());
            assert_eq!(
                s.voice_dictation_insert.as_ref().map(|(_, t)| t.as_str()),
                Some("composer only")
            );
        });
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn annotation_store_state_machine_and_markdown_formatter_contracts() {
    let mut store = AnnotationStore::new();

    // Validation rejects empty quotes or comments.
    assert!(
        store
            .add(NewAnnotation {
                target_id: "art-1".into(),
                source: SelectionSource::ArtifactPreview,
                version: Some(2),
                quote: "   ".into(),
                anchor: "L1".into(),
                comment: "fix".into(),
                now_ms: 100,
            })
            .is_err()
    );
    assert!(
        store
            .add(NewAnnotation {
                target_id: "art-1".into(),
                source: SelectionSource::ArtifactPreview,
                version: Some(2),
                quote: "quote".into(),
                anchor: "L1".into(),
                comment: "   ".into(),
                now_ms: 100,
            })
            .is_err()
    );

    let first = store
        .add(NewAnnotation {
            target_id: "art-1".into(),
            source: SelectionSource::ArtifactPreview,
            version: Some(2),
            quote: "First line\nSecond line".into(),
            anchor: "Section: API".into(),
            comment: "Split into two endpoints".into(),
            now_ms: 100,
        })
        .expect("add first");
    let second = store
        .add(NewAnnotation {
            target_id: "art-1".into(),
            source: SelectionSource::ArtifactPreview,
            version: Some(2),
            quote: "timeout = 30".into(),
            anchor: "L42".into(),
            comment: "Make timeout configurable".into(),
            now_ms: 200,
        })
        .expect("add second");
    assert_eq!(store.counts_for("art-1"), (2, 0));

    // Edit comment updates body and rejects blank input.
    assert!(store.edit_comment(&second.id, "  ".into()).is_err());
    assert_eq!(
        store.edit_comment(&second.id, "Use 15s default timeout".into()),
        Ok(true)
    );
    assert_eq!(
        store.get(&second.id).unwrap().comment,
        "Use 15s default timeout"
    );

    // Resolve -> Reopen -> Resolve transitions update timestamps, counts, and ordering.
    assert!(store.resolve(&first.id, 300));
    assert_eq!(
        store.get(&first.id).unwrap().status,
        AnnotationStatus::Resolved
    );
    assert_eq!(store.get(&first.id).unwrap().resolved_at_ms, Some(300));
    assert_eq!(store.counts_for("art-1"), (1, 1));
    let ordered: Vec<&str> = store
        .items_for("art-1")
        .into_iter()
        .map(|i| i.id.as_str())
        .collect();
    assert_eq!(ordered, vec![second.id.as_str(), first.id.as_str()]);

    // Feedback formatter excludes resolved annotations and formats multi-line quotes cleanly.
    let all_items: Vec<_> = store.items_for("art-1").into_iter().cloned().collect();
    let md_one = compose_annotations_feedback("Architecture Plan", &all_items);
    assert!(md_one.contains("Review feedback on \"Architecture Plan\" (1 open annotation):"));
    assert!(md_one.contains("[v2 · L42 · id=ann-2]"));
    assert!(md_one.contains("> timeout = 30"));
    assert!(md_one.contains("Comment: Use 15s default timeout"));
    assert!(!md_one.contains("Split into two endpoints"));
    let mut with_ver = all_items[0].clone();
    with_ver.anchor = "Selection · v2 · #2".into();
    let md_ver = compose_annotations_feedback("Architecture Plan", &[with_ver.clone()]);
    assert!(md_ver.contains("[Selection · v2 · #2 · id=ann-2]"));
    assert!(!md_ver.contains("[v2 · Selection · v2"));
    with_ver.version = Some(1);
    with_ver.anchor = "Selection · v12".into();
    let md_v12 = compose_annotations_feedback("Architecture Plan", &[with_ver]);
    assert!(md_v12.contains("[v1 · Selection · v12 · id=ann-2]"));

    // Reopen brings first back into open set & formatted output with multi-line blockquote.
    assert!(store.reopen(&first.id));
    assert_eq!(store.get(&first.id).unwrap().resolved_at_ms, None);
    assert_eq!(store.counts_for("art-1"), (2, 0));
    let both_items: Vec<_> = store.items_for("art-1").into_iter().cloned().collect();
    let md_two = compose_annotations_feedback("Architecture Plan", &both_items);
    assert!(md_two.contains("(2 open annotations)"));
    assert!(md_two.contains("> First line\n> Second line\n"));
    assert!(md_two.contains("Comment: Split into two endpoints"));

    // Delete removes item permanently; resolving remaining item yields empty feedback.
    assert!(store.delete(&first.id));
    assert!(store.get(&first.id).is_none());
    assert_eq!(
        store.toggle_resolved(&second.id, 400),
        Some(AnnotationStatus::Resolved)
    );
    let remaining: Vec<_> = store.items_for("art-1").into_iter().cloned().collect();
    assert!(compose_annotations_feedback("Architecture Plan", &remaining).is_empty());

    // Bounded capacity cap enforced per target.
    for idx in 0..MAX_ANNOTATIONS_PER_TARGET {
        store
            .add(NewAnnotation {
                target_id: "cap-target".into(),
                source: SelectionSource::ChatTranscript,
                version: None,
                quote: format!("q{idx}"),
                anchor: String::new(),
                comment: format!("c{idx}"),
                now_ms: idx as i64,
            })
            .expect("within cap");
    }
    assert!(
        store
            .add(NewAnnotation {
                target_id: "cap-target".into(),
                source: SelectionSource::ChatTranscript,
                version: None,
                quote: "overflow".into(),
                anchor: String::new(),
                comment: "overflow".into(),
                now_ms: 999,
            })
            .is_err()
    );
}

#[gpui::test]
fn selection_popover_clamping_and_ask_sage_quote_contracts(cx: &mut TestAppContext) {
    // Table-driven viewport clamp checks: top-edge flips below, corners stay within bounds.
    let cases = [
        (10.0, 12.0, 600.0, 400.0, true),
        (595.0, 200.0, 600.0, 400.0, false),
        (300.0, 395.0, 600.0, 400.0, false),
        (300.0, 120.0, 600.0, 400.0, false),
    ];
    for (ax, ay, vw, vh, expect_below) in cases {
        let pos = clamp_selection_popover(ax, ay, vw, vh);
        assert_eq!(pos.placed_below, expect_below);
        assert!(pos.left >= 8.0 && pos.left + SELECTION_POPOVER_WIDTH <= vw - 8.0 + 0.01);
        assert!(pos.top >= 8.0 && pos.top + SELECTION_POPOVER_HEIGHT <= vh - 8.0 + 0.01);
    }

    assert_eq!(
        format_citation_payload(&ComposerCitationMeta {
            source: CitationSource::Artifact,
            quote: "line a\nline b".into(),
            comment: None,
            source_label: Some("Spec.md".into()),
            message_id: None,
            artifact_id: Some("spec-1".into()),
            occurrence: 0,
            anchor_pos: None,
            anchor_scroll_y: None,
        }),
        "Regarding `Spec.md`:\n> line a\n> line b"
    );

    // Ask Sage stages a compact citation chip without dumping raw `> ` markdown into composer_drafts.
    let profile = temp_dir("ask-sage-profile");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    cx.update(|cx| {
        assert!(
            stage_citation_chip_in_composer(
                &state,
                None,
                ComposerCitationMeta {
                    source: CitationSource::Artifact,
                    quote: "bounded queue invariant".into(),
                    comment: None,
                    source_label: Some("AGENTS.md".into()),
                    message_id: None,
                    artifact_id: Some("art-agents".into()),
                    occurrence: 0,
                    anchor_pos: None,
                    anchor_scroll_y: None,
                },
                cx,
            )
            .is_some()
        );
        assert!(
            stage_citation_chip_in_composer(
                &state,
                None,
                ComposerCitationMeta {
                    source: CitationSource::Transcript,
                    quote: "bounded queue".into(),
                    comment: None,
                    source_label: None,
                    message_id: Some("item-1".into()),
                    artifact_id: None,
                    occurrence: 0,
                    anchor_pos: None,
                    anchor_scroll_y: None,
                },
                cx,
            )
            .is_some()
        );
        let s = state.read(cx);
        assert!(!s.composer_drafts.contains_key(DRAFT_CHAT_KEY));
        let chips = s.context_chips_for(DRAFT_CHAT_KEY);
        assert_eq!(chips.len(), 2);
        assert_eq!(
            chips[0].payload,
            "Regarding `AGENTS.md`:\n> bounded queue invariant"
        );
        assert_eq!(chips[1].payload, "> bounded queue");
    });
    let _ = fs::remove_dir_all(&profile);
}

#[cfg(not(target_os = "macos"))]
fn profile_with_stub_voice_models(tag: &str) -> PathBuf {
    let profile = temp_dir(tag);
    let voice = sage_voice::VoicePaths::new(profile.join("voice"));
    let ort = sage_voice::current_ort_runtime_spec().expect("voice runs on this platform");
    let sized_file = |path: PathBuf, bytes: u64| {
        fs::create_dir_all(path.parent().expect("parent")).expect("create voice dir");
        let file = fs::File::create(path).expect("create voice file");
        file.set_len(bytes).expect("size voice file");
    };
    sized_file(voice.ort_library_path(ort), ort.expected_bytes);
    for spec in sage_voice::PARAKEET_V3_FILES {
        sized_file(voice.model_file(spec.filename), spec.expected_bytes);
    }
    profile
}

#[test]
fn stopping_dictation_while_its_worker_starts_ends_the_session_once() {
    let profile = profile_with_stub_voice_models("voice-start-stop");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let mut events = runtime.subscribe();
    let mut next_end = |limit: Duration| {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            match events.try_recv() {
                Ok(BackendEvent::VoiceDictationEnded { session_id, error }) => {
                    return Some((session_id, error));
                }
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        None
    };

    let session = runtime
        .start_voice_dictation("chat".into())
        .expect("start dictation");
    runtime.stop_voice_dictation(true);
    assert!(!runtime.has_active_voice_worker());
    assert_eq!(next_end(Duration::from_secs(10)), Some((session, None)));
    assert_eq!(next_end(Duration::from_millis(300)), None);
    let _ = fs::remove_dir_all(&profile);
}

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

#[gpui::test]
fn the_end_of_an_old_dictation_leaves_the_new_one_alone(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = profile_with_stub_voice_models("voice-old-end");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let chat = || VoiceTarget::Composer {
        chat_key: "chat".into(),
    };
    let note = |id: &str| VoiceTarget::Annotation {
        target_id: id.into(),
    };
    state.update(cx, |s, cx| {
        s.start_or_toggle_voice_dictation("chat".into(), cx);
        let first = s.voice_state.session_id.clone();
        s.start_annotation_voice_dictation("note".into(), cx);
        let second = s.annotation_voice.session_id.clone();
        assert!(!first.is_empty() && !second.is_empty() && first != second);
        s.handle_backend_event(dictated(&first, chat(), "too late", true), cx);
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
        assert_eq!(s.active_voice_target(), Some(chat()));
        assert_eq!(
            s.take_annotation_voice_insert("note").as_deref(),
            Some("last words")
        );
        s.stop_voice_dictation_with_mode(false, cx);
    });
    let _ = fs::remove_dir_all(&profile);
}

#[gpui::test]
fn a_removed_chat_stops_its_dictation(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = profile_with_stub_voice_models("voice-archive");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    let (chat, other) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    state.update(cx, |s, cx| {
        for in_a_note in [false, true] {
            s.composer_drafts.insert(chat.clone(), "typed".into());
            if in_a_note {
                s.start_annotation_voice_dictation(format!("chat-primary-{chat}"), cx);
            } else {
                s.start_or_toggle_voice_dictation(chat.clone(), cx);
            }
            s.purge_chat_ephemeral_state(&other, cx);
            assert!(s.is_recording());
            s.purge_chat_ephemeral_state(&chat, cx);
            assert!(!s.is_recording());
            assert!(!runtime.has_active_voice_worker());
            assert!(!s.composer_drafts.contains_key(&chat));
        }
    });
    let _ = fs::remove_dir_all(&profile);
}

#[gpui::test]
fn a_recording_sign_stops_dictation_from_another_chat(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let profile = temp_dir("voice-sign");
    let repo = temp_dir("voice-sign-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let project = runtime.create_project(&repo).expect("create project");
    let pid = project.project.expect("project").id;
    let spoken_in = runtime.create_chat(&pid).expect("create chat");
    let open_now = runtime.create_chat(&pid).expect("create chat");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let (_, vcx) = cx.add_window_view(|win, cx| WorkbenchView::new(state.clone(), win, cx));
    vcx.simulate_resize(gpui::size(gpui::px(720.0), gpui::px(700.0)));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("titlebar-recording").is_none());

    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.select_chat(open_now, cx);
            s.voice_state.dictating_chat_id = Some(spoken_in.clone());
            s.voice_state.session_id = "one".into();
            let target = VoiceTarget::Composer {
                chat_key: spoken_in.clone(),
            };
            s.handle_backend_event(dictated("one", target, "kept words", true), cx);
            cx.notify();
        });
    });
    for mode in [WorkbenchWindowMode::Editor, WorkbenchWindowMode::Agent] {
        vcx.update(|_, cx| state.update(cx, |s, cx| s.set_window_mode(mode, cx)));
        vcx.run_until_parked();
        let sign = vcx.debug_bounds("titlebar-recording").expect("sign");
        assert!(sign.right() <= gpui::px(720.0) && sign.left() > gpui::px(0.0));
    }
    let stop = vcx.debug_bounds("titlebar-recording-stop").expect("stop");
    vcx.simulate_click(stop.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("titlebar-recording").is_none());

    vcx.update(|_, cx| {
        state.update(cx, |s, cx| {
            s.handle_backend_event(ended("one"), cx);
            assert!(s.active_voice_target().is_none());
            s.select_chat(spoken_in.clone(), cx);
        });
    });
    vcx.run_until_parked();
    let draft = state.read_with(vcx, |s, _| s.composer_drafts.get(&spoken_in).cloned());
    assert_eq!(draft.as_deref(), Some("kept words"));
    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}
