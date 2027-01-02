use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{AppContext as _, TestAppContext};
use sage_gpui_chat::agent::annotations::{
    AnnotationComposerCallbacks, AnnotationComposerView, SelectionSource, TextSelectionAnchor,
    stage_annotations_feedback_in_composer,
};
use sage_gpui_chat::agent::transcript_format::clamp_prompt_preview;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{
    CitationSource, ComposerCitationMeta, MAX_CONTEXT_CHIPS, WorkbenchState, compose_prompt,
    format_citation_payload,
};
use sage_test_support::TestTempDir;

fn citation(message: &str, quote: &str, comment: Option<&str>) -> ComposerCitationMeta {
    ComposerCitationMeta {
        source: CitationSource::Transcript,
        quote: quote.into(),
        comment: comment.map(str::to_owned),
        source_label: None,
        message_id: Some(message.into()),
        artifact_id: None,
        occurrence: 0,
        anchor_pos: None,
        anchor_scroll_y: None,
    }
}

fn selection(source: SelectionSource) -> TextSelectionAnchor {
    TextSelectionAnchor {
        source,
        target_id: "target".into(),
        quote: "a quote".into(),
        anchor_label: "Selection".into(),
        anchor_x: 200.0,
        anchor_y: 180.0,
    }
}

#[test]
fn a_folded_message_shows_every_quote_and_what_you_wrote() {
    let chips = ["one", "two", "three"].map(|name| {
        let quote = format!("{name} {}\nmore", "long ".repeat(60));
        citation(name, &quote, Some(&format!("About {name}")))
    });
    let quotes = chips.each_ref().map(format_citation_payload).join("\n\n");
    let own = "Fix all three.\nThen\nrun\nthe\ntests.";
    let (shown, is_cut) = clamp_prompt_preview(&format!("{quotes}\n\n{own}"));
    let lines: Vec<&str> = shown.lines().collect();
    assert!(is_cut && lines.len() == 9, "{shown}");
    for (nth, name) in ["one", "two", "three"].into_iter().enumerate() {
        assert!(lines[2 * nth].starts_with(&format!("> {name} long")));
        assert_eq!(lines[2 * nth + 1], format!("Comment: About {name}"));
    }
    assert_eq!(lines[6..], ["Fix all three.", "Then", "…"]);
}

#[gpui::test]
fn a_comment_that_cannot_be_saved_stays_typed_and_deleting_it_stops_dictation(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let profile = TestTempDir::new("sage-cite");
    let runtime = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let saved = Rc::new(RefCell::new(Vec::new()));
    let (accepts, deleted) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let callbacks = || {
        let (saved, accepts, deleted) = (saved.clone(), accepts.clone(), deleted.clone());
        AnnotationComposerCallbacks {
            on_save: Rc::new(move |_, body, _, _| {
                if accepts.get() {
                    saved.borrow_mut().push(body);
                }
                accepts.get()
            }),
            on_cancel: Rc::new(|_, _| {}),
            on_delete: Some(Rc::new(move |_, _| deleted.set(true))),
        }
    };
    let (view, vcx) = cx.add_window_view(|window, cx| {
        AnnotationComposerView::new(
            state.clone(),
            "chat-primary".into(),
            selection(SelectionSource::ChatTranscript),
            Some("a note".into()),
            callbacks(),
            window,
            cx,
        )
    });
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| v.submit(window, cx));
        assert_eq!(view.read(cx).draft_text(cx), "a note");
        assert!(view.read(cx).save_error().is_some());
        accepts.set(true);
        view.update(cx, |v, cx| v.submit(window, cx));
        assert!(view.read(cx).save_error().is_none());
        state.update(cx, |s, _| {
            s.annotation_voice.active_target_id = Some("chat-primary".into());
        });
        view.update(cx, |v, cx| v.delete_or_discard(window, cx));
        assert!(state.read(cx).annotation_voice.active_target_id.is_none());
    });
    assert!(deleted.get());

    let (artifact, vcx) = cx.add_window_view(|window, cx| {
        let anchor = selection(SelectionSource::ArtifactPreview);
        AnnotationComposerView::new(
            state.clone(),
            "art-1".into(),
            anchor,
            None,
            callbacks(),
            window,
            cx,
        )
    });
    vcx.update(|window, cx| artifact.update(cx, |v, cx| v.submit(window, cx)));
    assert_eq!(
        *saved.borrow(),
        ["a note"],
        "an artifact needs a comment text"
    );
}

#[gpui::test]
fn cited_text_goes_out_with_its_chat_only_and_once(cx: &mut TestAppContext) {
    let (profile, repo) = (TestTempDir::new("sage-cite"), TestTempDir::new("sage-repo"));
    let runtime = BackendRuntime::open_in(profile.to_path_buf()).unwrap();
    let project = runtime.create_project(&repo).unwrap().project.unwrap().id;
    let [chat, other] = [(); 2].map(|()| runtime.create_chat(&project).unwrap());
    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, cx| {
        s.harnesses = s.runtime.harness_definitions();
        for harness in &mut s.harnesses {
            harness.install_state = "available".into();
        }
        s.select_chat(chat.clone(), cx);
        s.select_harness_for_chat(&chat, "codex".into(), cx);
    });
    let mut cite = |meta| {
        state
            .update(cx, |s, cx| s.upsert_citation_chip(&chat, meta, cx))
            .unwrap()
    };
    let first = cite(citation("msg-3", "Yes", Some("Comment A")));
    let second = cite(citation("msg-7", "Yes", Some("Comment B")));
    let artifact = cite(ComposerCitationMeta {
        source: CitationSource::Artifact,
        source_label: Some("Plan.md".into()),
        message_id: None,
        artifact_id: Some("art-plan".into()),
        ..citation("", "retry budget = 3", None)
    });
    state.update(cx, |s, cx| {
        assert!(s.context_chips_for(&other).is_empty());
        assert!(!s.composer_drafts.contains_key(&chat));
        let prompt = compose_prompt("Review", &[], s.context_chips_for(&chat));
        for part in [
            "> Yes\nComment: Comment A",
            "> Yes\nComment: Comment B",
            "Regarding `Plan.md`:\n> retry budget = 3",
        ] {
            assert!(prompt.contains(part), "{prompt}");
        }

        assert!(s.update_citation_chip(&chat, &first, Some("keep it brief".into()), cx));
        s.remove_context_chip(&chat, &second, cx);
        s.remove_context_chip(&chat, &artifact, cx);
        s.voice_dictation_insert = Some((chat.clone(), "please fix".into()));
        s.stop_voice_dictation_and_send(&chat, false, cx).unwrap();
        assert_eq!(
            s.pending_send_turns[&chat].prompt_text,
            "> Yes\nComment: keep it brief\n\nplease fix"
        );
        assert!(s.context_chips_for(&chat).is_empty());
    });

    for (version, is_new) in [(1, true), (1, false), (2, true)] {
        let feedback = format!("Review feedback v{version}");
        let is_staged = cx.update(|cx| {
            stage_annotations_feedback_in_composer(
                &state, "art-9", "Design", version, &feedback, cx,
            )
        });
        assert_eq!(is_staged, is_new, "version {version}");
    }
    state.update(cx, |s, cx| {
        s.clear_composer_extras(&chat, cx);
        for message in 0..=MAX_CONTEXT_CHIPS {
            let meta = citation(&message.to_string(), "q", None);
            let is_added = s.upsert_citation_chip(&chat, meta, cx).is_some();
            assert_eq!(is_added, message < MAX_CONTEXT_CHIPS);
        }
    });
}
