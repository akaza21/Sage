//! Black-box contract tests for `COMPOSER-CITE-UX`:
//!
//! 1. Floating comment popover clamping (desktop + narrow `340px`), optional-comment boundary
//!    (`ChatTranscript` allows empty Save vs `ArtifactPreview` requires non-empty comment),
//!    and edit/trash delete cancelling active `VoiceTarget::Annotation`.
//! 2. Citation chip lifecycle (`stage` / `update` / `remove` / `MAX_CONTEXT_CHIPS` cap /
//!    cross-chat isolation / `compose_prompt` & voice `Stop & Send` composition / Turn-2 clear).
//! 3. Artifact `Ask Sage` citation staging and idempotent deduped fallback chip upsert without
//!    mutating `composer_drafts`.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AppContext as _, TestAppContext};
use sage_gpui::agent::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, AnnotationEditSeed,
    COMMENT_POPOVER_HEIGHT, SelectionSource, TextSelectionAnchor, clamp_comment_popover,
    comment_popover_width, stage_annotations_feedback_in_composer, stage_citation_chip_in_composer,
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

#[gpui::test]
fn floating_comment_popover_clamp_optional_comment_and_delete_contracts(cx: &mut TestAppContext) {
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
                on_save: Rc::new(move |_, body, _, _| tx_saved_c.borrow_mut().push(body)),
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
        tx_view.update(cx, |v, cx| v.submit(win, cx));
        // Empty save on transcript succeeds cleanly (pure quote citation).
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
                on_save: Rc::new(move |_, body, _, _| art_saved_c.borrow_mut().push(body)),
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
fn citation_chip_lifecycle_serialization_voice_and_artifact_contracts(cx: &mut TestAppContext) {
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
        state.update(cx, |s, cx| s.select_chat(chat_a.clone(), cx));
        let id1 = stage_citation_chip_in_composer(
            &state,
            Some(&chat_a),
            ComposerCitationMeta {
                source: CitationSource::Transcript,
                quote: "line one\nline two".into(),
                comment: Some("clarify this".into()),
                source_label: None,
                occurrence: 0,
                anchor_pos: Some((120.0, 200.0)),
            },
            cx,
        )
        .expect("stage transcript citation");
        let id2 = stage_citation_chip_in_composer(
            &state,
            Some(&chat_a),
            ComposerCitationMeta {
                source: CitationSource::Artifact,
                quote: "retry budget = 3".into(),
                comment: None,
                source_label: Some("Plan.md".into()),
                occurrence: 0,
                anchor_pos: None,
            },
            cx,
        )
        .expect("stage artifact citation");

        // Never dumps raw `> ` markdown into composer_drafts; isolated from chat_b.
        {
            let s = state.read(cx);
            assert!(!s.composer_drafts.contains_key(&chat_a));
            assert_eq!(s.context_chips_for(&chat_a).len(), 2);
            assert!(s.context_chips_for(&chat_b).is_empty());
            let composed = compose_prompt("Please review", &[], s.context_chips_for(&chat_a));
            assert_eq!(
                composed,
                "> line one\n> line two\nComment: clarify this\n\nRegarding `Plan.md`:\n> retry budget = 3\n\nPlease review"
            );
            assert!(!composed.contains("[Context:"));
        }

        // In-place edit updates payload; removing single chip preserves others.
        state.update(cx, |s, cx| {
            assert!(s.update_citation_chip(&chat_a, &id1, Some("keep it brief".into()), cx));
            assert!(s.context_chips_for(&chat_a)[0].payload.contains("Comment: keep it brief"));
            s.remove_context_chip(&chat_a, &id2, cx);
            assert_eq!(s.context_chips_for(&chat_a).len(), 1);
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
        let fb_chips: Vec<_> = state
            .read(cx)
            .context_chips_for(&chat_a)
            .iter()
            .filter(|c| c.dedupe_key.as_deref() == Some("art-feedback:art-9"))
            .collect();
        assert_eq!(fb_chips.len(), 1);
        assert_eq!(fb_chips[0].payload, "Review feedback v2");

        // Voice Stop & Send composes staged citation chips (never drops them) and rejects only
        // when both voice/draft AND chips are empty.
        let voice_res = state.update(cx, |s, cx| {
            s.stop_voice_dictation_and_send(&chat_a, false, cx)
        });
        assert!(voice_res.is_err()); // no live harness binding in test runtime, but not "Prompt is empty."
        assert_ne!(voice_res.unwrap_err(), "Prompt is empty.");

        // Cap enforcement (MAX_CONTEXT_CHIPS = 8) & Turn-2 clear.
        state.update(cx, |s, cx| {
            s.clear_composer_extras(&chat_a, cx);
            assert!(s.context_chips_for(&chat_a).is_empty());
            for i in 0..MAX_CONTEXT_CHIPS {
                assert!(
                    s.upsert_citation_chip(
                        &chat_a,
                        ComposerCitationMeta {
                            source: CitationSource::Transcript,
                            quote: format!("quote-{i}"),
                            comment: None,
                            source_label: None,
                            occurrence: 0,
                            anchor_pos: None,
                        },
                        cx,
                    )
                    .is_some()
                );
            }
            assert!(
                s.upsert_citation_chip(
                    &chat_a,
                    ComposerCitationMeta {
                        source: CitationSource::Transcript,
                        quote: "overflow".into(),
                        comment: None,
                        source_label: None,
                        occurrence: 0,
                        anchor_pos: None,
                    },
                    cx,
                )
                .is_none()
            );
        });
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}
