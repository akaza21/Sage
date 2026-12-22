//! Black-box contract tests for `COMPOSER-CITE-UX`:
//!
//! 1. Floating comment popover clamping (desktop + narrow `340px`), optional-comment boundary
//!    (`ChatTranscript` vs `ArtifactPreview`), 8-chip rejection keeping the typed draft intact,
//!    and edit/trash delete cancelling active `VoiceTarget::Annotation`.
//! 2. Message-scoped Blue mark isolation (`ScopedAnnotationMarks`), per-message citation dedupe
//!    (same quote across two messages produces 2 chips), `MAX_CONTEXT_CHIPS = 8` cap, cross-chat
//!    isolation, `compose_prompt`, and real `stop_voice_dictation_and_send` outgoing prompt check.
//! 3. Artifact `Ask Sage` citation staging and idempotent deduped fallback chip upsert without
//!    mutating `composer_drafts`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext as _, TestAppContext};
use sage_domain::harness::{HarnessDefinition, HarnessTransport};
use sage_gpui::agent::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationEditSeed,
    COMMENT_POPOVER_HEIGHT, ScopedAnnotationMarks, SelectionSource, TextSelectionAnchor,
    clamp_comment_popover, comment_popover_width, stage_annotations_feedback_in_composer,
    stage_citation_chip_in_composer,
};
use sage_gpui::agent::selectable_md::{
    AnnotationMark, AnnotationMarkKind, AnnotationMarks, transcript_block_key,
};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::{
    CitationSource, ComposerCitationMeta, DRAFT_CHAT_KEY, MAX_CONTEXT_CHIPS, WorkbenchState,
    compose_prompt,
};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-cite-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn tx_meta(msg: &str, quote: &str, comment: Option<&str>) -> ComposerCitationMeta {
    ComposerCitationMeta {
        source: CitationSource::Transcript,
        quote: quote.into(),
        comment: comment.map(str::to_owned),
        source_label: None,
        message_id: Some(msg.into()),
        artifact_id: None,
        occurrence: 0,
        anchor_pos: Some((120.0, 200.0)),
        anchor_scroll_y: Some(0.0),
    }
}

fn test_harness() -> HarnessDefinition {
    HarnessDefinition {
        id: "test-h".into(),
        name: "Test".into(),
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

#[gpui::test]
fn floating_comment_popover_clamp_optional_comment_cap_and_delete_contracts(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    for (ax, ay, vw, vh, expect_below) in [
        (300.0, 220.0, 640.0, 480.0, false),
        (180.0, 14.0, 640.0, 480.0, true),
        (630.0, 200.0, 640.0, 480.0, false),
        (170.0, 200.0, 340.0, 420.0, false),
    ] {
        let w = comment_popover_width(vw);
        let pos = clamp_comment_popover(ax, ay, vw, vh);
        assert_eq!(pos.placed_below, expect_below);
        assert!(pos.left >= 8.0 && pos.left + w <= vw - 8.0 + 0.01);
        assert!(pos.top >= 8.0 && pos.top + COMMENT_POPOVER_HEIGHT <= vh - 8.0 + 0.01);
    }

    let profile = temp_dir("pop");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));

    let tx_saved: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let tx_saved_c = Rc::clone(&tx_saved);
    let allow_save = Rc::new(RefCell::new(true));
    let allow_save_c = Rc::clone(&allow_save);
    let deleted: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));
    let deleted_c = Rc::clone(&deleted);
    let tx_anchor = TextSelectionAnchor {
        source: SelectionSource::ChatTranscript,
        target_id: DRAFT_CHAT_KEY.into(),
        quote: "orchestrator".into(),
        anchor_label: "Transcript".into(),
        anchor_x: 200.0,
        anchor_y: 180.0,
    };
    let (tx_view, tx_cx) = cx.add_window_view(|win, cx| {
        AnnotationComposerView::new_for_edit(
            state.clone(),
            "chat-primary".into(),
            tx_anchor.clone(),
            AnnotationEditSeed {
                id: "chip-1".into(),
                initial_comment: Some("existing note".into()),
            },
            AnnotationComposerCallbacks {
                on_save: Rc::new(move |_, body, _, _| {
                    if !*allow_save_c.borrow() {
                        return false;
                    }
                    tx_saved_c.borrow_mut().push(body);
                    true
                }),
                on_cancel: Rc::new(|_, _| {}),
                on_delete: Some(Rc::new(move |_, _| *deleted_c.borrow_mut() += 1)),
            },
            win,
            cx,
        )
    });
    tx_cx.update(|win, cx| {
        assert!(tx_view.read(cx).allow_empty_comment());
        assert_eq!(tx_view.read(cx).editing_id(), Some("chip-1"));
        assert_eq!(tx_view.read(cx).draft_text(cx), "existing note");
        // Rejected save (e.g. 8-chip cap) preserves typed draft and surfaces inline error.
        *allow_save.borrow_mut() = false;
        tx_view.update(cx, |v, cx| v.submit(win, cx));
        assert_eq!(tx_view.read(cx).draft_text(cx), "existing note");
        assert_eq!(
            tx_view.read(cx).save_error(),
            Some("Maximum 8 citations reached")
        );
        // Accepting save commits text and clears error; empty Save on transcript succeeds.
        *allow_save.borrow_mut() = true;
        tx_view.update(cx, |v, cx| v.submit(win, cx));
        assert!(tx_view.read(cx).save_error().is_none());
        tx_view.update(cx, |v, cx| v.submit(win, cx));
        state.update(cx, |s, _| {
            s.annotation_voice.active_target_id = Some("chat-primary".into());
        });
        tx_view.update(cx, |v, cx| v.delete_or_discard(win, cx));
        assert!(state.read(cx).annotation_voice.active_target_id.is_none());
    });
    assert_eq!(*tx_saved.borrow(), vec!["existing note", ""]);
    assert_eq!(*deleted.borrow(), 1);

    // ArtifactPreview still requires non-empty comment to protect artifacts.db invariant.
    let art_saved: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let art_saved_c = Rc::clone(&art_saved);
    let art_anchor = TextSelectionAnchor {
        source: SelectionSource::ArtifactPreview,
        target_id: "art-1".into(),
        quote: "spec line".into(),
        anchor_label: "Selection · v1".into(),
        anchor_x: 200.0,
        anchor_y: 180.0,
    };
    let (art_view, art_cx) = cx.add_window_view(|win, cx| {
        AnnotationComposerView::new(
            state.clone(),
            "art-1".into(),
            art_anchor,
            AnnotationComposerCallbacks {
                on_save: Rc::new(move |_, body, _, _| {
                    art_saved_c.borrow_mut().push(body);
                    true
                }),
                on_cancel: Rc::new(|_, _| {}),
                on_delete: None,
            },
            win,
            cx,
        )
    });
    art_cx.update(|win, cx| {
        assert!(!art_view.read(cx).allow_empty_comment());
        art_view.update(cx, |v, cx| v.submit(win, cx));
    });
    assert!(art_saved.borrow().is_empty());
    let _ = fs::remove_dir_all(&profile);
}

#[gpui::test]
fn citation_chip_scoping_dedupe_voice_send_and_artifact_contracts(cx: &mut TestAppContext) {
    // Message-scoped Blue marks only match their originating item/segment, never sibling messages.
    let mut map = HashMap::new();
    map.insert(
        transcript_block_key("msg-2", 0),
        AnnotationMarks {
            marks: Arc::new(vec![AnnotationMark {
                id: "chip-1".into(),
                quote: "the agent".into(),
                comment: "check".into(),
                meta: "Citation".into(),
                occurrence: 0,
                kind: AnnotationMarkKind::TranscriptCitation,
            }]),
            on_click: Arc::new(|_, _, _| {}),
        },
    );
    let scoped = ScopedAnnotationMarks::from_map(map);
    assert!(scoped.for_block("msg-1", 0).is_none());
    assert!(scoped.for_block("msg-2", 0).is_some());
    assert!(scoped.for_block("msg-2", 1).is_none());
    // Scroll-aware edit anchor tracks in-viewport scroll delta and falls back near composer once off-screen.
    assert_eq!(
        ScopedAnnotationMarks::resolve_edit_anchor(
            Some((120.0, 200.0)),
            Some(0.0),
            -40.0,
            640.0,
            480.0
        ),
        ((120.0, 160.0), Some(-40.0))
    );
    assert_eq!(
        ScopedAnnotationMarks::resolve_edit_anchor(
            Some((120.0, 200.0)),
            Some(0.0),
            -300.0,
            640.0,
            480.0
        ),
        ((320.0, 464.0), None)
    );

    let profile = temp_dir("lifecycle");
    let repo = temp_dir("repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let pid = runtime
        .create_project(&repo)
        .expect("project")
        .project
        .expect("summary")
        .id;
    let chat_a = runtime.create_chat(&pid).expect("chat a");
    let chat_b = runtime.create_chat(&pid).expect("chat b");
    let state = cx.new(|_| WorkbenchState::new(runtime));

    cx.update(|cx| {
        state.update(cx, |s, cx| {
            s.harnesses = vec![test_harness()];
            s.selected_harness_id = Some("test-h".into());
            s.select_chat(chat_a.clone(), cx);
            s.select_harness_for_chat(&chat_a, "test-h".into(), cx);
        });
        // Same quote in two different messages produces 2 distinct chips (never overwrites comment A).
        let id_m3 = stage_citation_chip_in_composer(
            &state,
            Some(&chat_a),
            tx_meta("msg-3", "Yes", Some("Comment A")),
            cx,
        )
        .expect("msg-3");
        let id_m7 = stage_citation_chip_in_composer(
            &state,
            Some(&chat_a),
            tx_meta("msg-7", "Yes", Some("Comment B")),
            cx,
        )
        .expect("msg-7");
        assert_ne!(id_m3, id_m7);
        assert_eq!(state.read(cx).context_chips_for(&chat_a).len(), 2);

        let id_art = stage_citation_chip_in_composer(
            &state,
            Some(&chat_a),
            ComposerCitationMeta {
                source: CitationSource::Artifact,
                quote: "retry budget = 3".into(),
                comment: None,
                source_label: Some("Plan.md".into()),
                message_id: None,
                artifact_id: Some("art-plan".into()),
                occurrence: 0,
                anchor_pos: None,
                anchor_scroll_y: None,
            },
            cx,
        )
        .expect("artifact chip");

        {
            let s = state.read(cx);
            assert!(!s.composer_drafts.contains_key(&chat_a));
            assert!(s.context_chips_for(&chat_b).is_empty());
            let composed = compose_prompt("Review", &[], s.context_chips_for(&chat_a));
            assert!(composed.contains("> Yes\nComment: Comment A"));
            assert!(composed.contains("> Yes\nComment: Comment B"));
            assert!(composed.contains("Regarding `Plan.md`:\n> retry budget = 3"));
            assert!(!composed.contains("[Context:"));
        }

        // In-place edit updates payload; removing single chip preserves others.
        state.update(cx, |s, cx| {
            assert!(s.update_citation_chip(&chat_a, &id_m3, Some("keep it brief".into()), cx));
            s.remove_context_chip(&chat_a, &id_m7, cx);
            s.remove_context_chip(&chat_a, &id_art, cx);
            assert_eq!(s.context_chips_for(&chat_a).len(), 1);
        });

        // Voice Stop & Send actually dispatches the composed citation prompt and clears chips.
        state.update(cx, |s, cx| {
            s.voice_dictation_insert = Some((chat_a.clone(), "please fix".into()));
            let ok = s.stop_voice_dictation_and_send(&chat_a, false, cx);
            assert!(ok.is_ok(), "voice dispatch failed: {ok:?}");
            let sent = s
                .pending_send_turns
                .get(&chat_a)
                .expect("pending send turn");
            assert_eq!(
                sent.prompt_text,
                "> Yes\nComment: keep it brief\n\nplease fix"
            );
            assert!(s.context_chips_for(&chat_a).is_empty());
            s.pending_sends.remove(&chat_a);
            s.pending_send_turns.remove(&chat_a);
        });

        // Artifact fallback staging upserts idempotently without mutating composer_drafts.
        assert!(stage_annotations_feedback_in_composer(
            &state,
            "art-9",
            "Design Doc",
            1,
            "Review feedback v1".into(),
            cx,
        ));
        assert!(!stage_annotations_feedback_in_composer(
            &state,
            "art-9",
            "Design Doc",
            1,
            "Review feedback v1".into(),
            cx,
        ));
        assert!(stage_annotations_feedback_in_composer(
            &state,
            "art-9",
            "Design Doc",
            2,
            "Review feedback v2".into(),
            cx,
        ));
        assert!(!state.read(cx).composer_drafts.contains_key(&chat_a));

        // 8-chip cap enforced cleanly.
        state.update(cx, |s, cx| {
            s.clear_composer_extras(&chat_a, cx);
            for i in 0..MAX_CONTEXT_CHIPS {
                assert!(
                    s.upsert_citation_chip(&chat_a, tx_meta(&format!("m-{i}"), "q", None), cx)
                        .is_some()
                );
            }
            assert!(
                s.upsert_citation_chip(&chat_a, tx_meta("m-over", "q", None), cx)
                    .is_none()
            );
        });
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}
