mod artifact_pane;
mod chat_turns;
mod project_with_chat;

use std::fs;
use std::sync::{Arc, Mutex, PoisonError};

use artifact_pane::*;
use chat_turns::{loaded, turn};
use gpui::{
    AppContext as _, Context, Entity, IntoElement, KeyUpEvent, Keystroke, Modifiers, MouseButton,
    ParentElement as _, Pixels, Point, Render, ScrollDelta, ScrollEvent, Styled as _,
    TestAppContext, VisualTestContext, Window, div, point, px,
};
use gpui_component::text::TextViewState;
use gpui_component::{Root, h_flex};
use project_with_chat::ProjectWithChat;
use sage_acp_core::UnsavedArtifact;
use sage_acp_protocol::contract::{BoundedVec, SafeText, SageRootId};
use sage_acp_protocol::intent::{SafeResourceLocation, SafeResourceRef};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_service::{ArtifactChange, ArtifactsNotice};
use sage_acp_store::{
    AcpChatPage, FileChangeProjection, FileOperation, FilePairState, ItemContent, TextRole,
    TurnProjection,
};
use sage_core::artifacts::ArtifactKind;
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_chat::agent::artifact_surface::{
    ArtifactGroup, ArtifactOrigin, ChatArtifact, SaveOutcome, artifact_group_for_path,
    artifact_voice_target_id, compose_revision_prompt, extract_older_turn_artifacts,
    merge_chat_artifacts, validate_relative_artifact_path, write_artifact_file,
};
use sage_gpui_chat::agent::selectable_md::{
    ActiveSelectionScope, AnnotationMark, AnnotationMarks, ChatScopeSlot, SelectableMarkdown,
    SelectionScope, format_selection_anchor, link_annotation_marks, mark_ranges, marks_in_parts,
    occurrence_index_for_range, scope_container,
};
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime};
use sage_gpui_core::state::{
    EditorTabKind, LoadedChat, RightPaneLens, VoiceTarget, WorkbenchState,
};
use sage_gpui_diagrams::mermaid::viewers::EphemeralHtmlServer;
use sage_gpui_diagrams::mermaid::{
    DiagramCanvasOptions, release_all_viewport_rasters, render_diagram_canvas_with_options,
};
use sage_test_support::TestTempDir;

const CHAT: SelectionScope = SelectionScope::ChatPane(ChatScopeSlot::Primary);
const ARTIFACT: SelectionScope = SelectionScope::ArtifactPane;
static HTML_SERVER_TESTS: Mutex<()> = Mutex::new(());

struct ChatBesideArtifact;

impl Render for ChatBesideArtifact {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pane = |id: &'static str, scope, text: &'static str| {
            scope_container(id, scope, None)
                .w(px(360.))
                .h_full()
                .p(px(12.))
                .child(SelectableMarkdown::new((id, 1usize), text, scope))
        };
        h_flex()
            .size_full()
            .child(pane("chat", CHAT, "Chat line one\n\nChat line two"))
            .child(pane("artifact", ARTIFACT, "Artifact line\n\nArtifact text"))
    }
}

#[gpui::test]
fn text_is_selected_in_the_chat_or_in_the_artifact_never_in_both(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let (_, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|_| ChatBesideArtifact);
        Root::new(view, window, cx)
    });
    settle(vcx);
    let press = |vcx: &mut VisualTestContext, at: Point<Pixels>| {
        vcx.simulate_mouse_move(at, None, Modifiers::none());
        settle(vcx);
        vcx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    };
    let drag = |vcx: &mut VisualTestContext, left: f32| {
        press(vcx, point(px(left), px(18.)));
        let end = point(px(left + 300.), px(70.));
        vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        settle(vcx);
        vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        settle(vcx);
    };
    let selected = |vcx: &VisualTestContext| {
        vcx.read(|cx| {
            [CHAT, ARTIFACT].map(|scope| ActiveSelectionScope::selected_text_in_scope(scope, cx).0)
        })
    };

    drag(vcx, 374.);
    let [chat, artifact] = selected(vcx);
    assert!(chat.is_empty() && artifact.contains("Artifact"), "{chat:?}");
    let captured = vcx.read(|cx| ActiveSelectionScope::last_capture(cx).unwrap());
    assert_eq!(captured.scope, ARTIFACT);
    assert!(captured.selected_text.contains("Artifact"));

    vcx.simulate_click(point(px(20.), px(20.)), Modifiers::none());
    settle(vcx);
    assert_eq!(selected(vcx), ["", ""], "a click in the other pane");
    drag(vcx, 14.);
    let [chat, artifact] = selected(vcx);
    assert!(chat.contains("Chat") && artifact.is_empty(), "{artifact:?}");
    press(vcx, point(px(400.), px(20.)));
    settle(vcx);
    assert_eq!(selected(vcx)[0], "", "a press in the other pane");
}

#[test]
fn a_revision_request_carries_the_edit_and_the_comments() {
    assert!(compose_revision_prompt(Some("doc-1"), "Doc", "Doc", 2, "same", "same").is_none());
    let prompt =
        compose_revision_prompt(Some("doc-1"), "Doc", "Doc", 2, "a\nold line\n", "a\nnew\n")
            .unwrap();
    for part in [
        "artifact_id=\"doc-1\"",
        "v2",
        "sage_patch_artifact",
        "Do NOT create a new artifact",
        "```diff",
    ] {
        assert!(prompt.contains(part), "{part} in {prompt}");
    }
    let unsaved = compose_revision_prompt(None, "Flowchart", "Diagram", 1, "a\n", "b\n").unwrap();
    assert!(!unsaved.contains("artifact_id="), "{unsaved}");
    assert!(!unsaved.contains("sage_patch_artifact"), "{unsaved}");
}

#[test]
fn an_artifact_is_saved_inside_the_project_and_never_over_a_file_unasked() {
    assert_eq!(
        validate_relative_artifact_path(r"docs\arch.md"),
        Ok("docs/arch.md".into())
    );
    for path in [
        "",
        "/etc/passwd",
        r"C:\a.md",
        "a.md:stream",
        "../x.md",
        ".git/config",
        "docs/",
    ] {
        assert!(validate_relative_artifact_path(path).is_err(), "{path}");
    }
    let folder = TestTempDir::new("sage-save-artifact");
    fs::create_dir(folder.join(".git")).unwrap();
    let save = |text, replace| write_artifact_file(&folder, "docs/plan.md", text, replace);
    let saved = || fs::read_to_string(folder.join("docs/plan.md")).unwrap();
    assert_eq!(save("first", false).unwrap(), SaveOutcome::Written);
    assert_eq!(save("second", false).unwrap(), SaveOutcome::AlreadyExists);
    assert_eq!(saved(), "first");
    assert_eq!(save("second", true).unwrap(), SaveOutcome::Written);
    assert_eq!(saved(), "second");
    assert!(write_artifact_file(&folder, ".git/config", "x", true).is_err());
}

fn changed_files(saved: &ProjectWithChat, paths: &[&str]) -> ItemContent {
    let root = SageRootId::parse(saved.project.roots[0].id.clone()).unwrap();
    let changes = paths.iter().map(|path| FileChangeProjection {
        resource: SafeResourceLocation::Resource {
            resource: SafeResourceRef::new(root.clone(), *path).unwrap(),
        },
        operation: FileOperation::Created,
        by_command: false,
        original_resource: None,
        summary: SafeText::new("summary", "").unwrap(),
        additions: Some(1),
        deletions: Some(0),
        pair_state: FilePairState::Unavailable,
        snapshot_revision: 0,
        old_bytes: None,
        new_bytes: None,
        content_digest: None,
    });
    ItemContent::FileChangeDiff {
        changes: BoundedVec::new("changes", changes.collect()).unwrap(),
        truncated: false,
    }
}

fn empty_page(saved: &ProjectWithChat) -> AcpChatPage {
    let page = saved.runtime.load_chat_page(&saved.project.id, &saved.chat);
    page.unwrap()
}

fn answer(text: &str) -> ItemContent {
    ItemContent::Text {
        role: TextRole::Assistant,
        text: SafeText::new("text", text).unwrap(),
        phase: None,
    }
}

fn finished_turn(page: &AcpChatPage, ordinal: u64, items: Vec<ItemContent>) -> TurnProjection {
    let items = items.into_iter().map(|item| (None, item)).collect();
    turn(page, ordinal, TurnState::Completed, items)
}

fn show_chat(
    vcx: &mut VisualTestContext,
    state: &gpui::Entity<WorkbenchState>,
    saved: &ProjectWithChat,
    loaded: LoadedChat,
) {
    state.update(vcx, |state, cx| {
        state.chat_pages.insert(saved.chat.clone(), loaded);
        state.artifacts_revision += 1;
        state.projection_revision += 1;
        cx.notify();
    });
    settle(vcx);
}

const FLOW: &str = "```mermaid\nflowchart TD\nA --> B\n```";

#[gpui::test]
fn a_referenced_artifact_is_attached_once_and_the_draft_goes_on(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    let load = |items| {
        let page = empty_page(&saved);
        let turns = vec![finished_turn(&page, 1, items)];
        loaded(page, turns)
    };
    show_chat(vcx, &state, &saved, load(vec![answer(FLOW)]));
    assert!(shown(vcx, "rp-art-title") && !shown(vcx, "rp-art-list"));

    let second = "```mermaid\nsequenceDiagram\nUser->>App: Ping\n```";
    let both = vec![answer(FLOW), answer(second)];
    show_chat(vcx, &state, &saved, load(both));
    assert!(shown(vcx, "rp-artifact-active-item-1-1-mmd-0"));
    for _ in 0..2 {
        click(vcx, "rp-art-pick-item-1-0-mmd-0");
        click(vcx, "rp-art-reference");
    }
    assert!(shown(vcx, "rp-artifact-active-item-1-0-mmd-0"));
    vcx.simulate_input("Use this");
    state.read_with(vcx, |state, _| {
        let draft = state.composer_drafts.get(&saved.chat);
        assert_eq!(draft.map(String::as_str), Some("Use this"));
        let [chip] = state.context_chips_for(&saved.chat) else {
            panic!("one reference, however often it is clicked");
        };
        assert_eq!(chip.payload.trim(), "flowchart TD\nA --> B");
    });
}

#[gpui::test]
fn every_artifact_of_a_long_chat_can_be_found_and_opened(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    let document = "docs/arch.md";
    let pdf = "docs/spec.pdf";
    let docs = saved.folder.join("repo/docs");
    fs::create_dir(&docs).unwrap();
    fs::write(docs.join("arch.md"), "# Architecture\n").unwrap();
    fs::write(docs.join("spec.pdf"), b"%PDF-1.4\n\xFF\xFE\x00").unwrap();
    for n in 1..=28 {
        let id = format!("note-{n:02}");
        save_artifact(&saved, &id, ArtifactKind::Markdown, &id);
    }
    let buried = format!("{}{FLOW}", "A line before the diagram.\n\n".repeat(22));
    let page = empty_page(&saved);
    let mut turns = vec![finished_turn(&page, 1, vec![answer(&buried)])];
    for n in 2..=8 {
        let text = "A line to scroll over.\n\n".repeat(12);
        let mut items = vec![answer(&text)];
        if n == 8 {
            items.push(changed_files(&saved, &[document, pdf]));
        }
        turns.insert(0, finished_turn(&page, n, items));
    }
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    show_chat(vcx, &state, &saved, loaded(page, turns));

    click(vcx, "rp-art-export-toggle");
    click(vcx, "rp-art-export-catalog");
    let list = vcx.debug_bounds("rp-art-explorer").unwrap();
    for _ in 0..16 {
        let more = vcx.debug_bounds("rp-art-load-more").unwrap();
        if more.center().y < list.bottom() - px(10.) {
            break;
        }
        vcx.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-180.))),
            ..Default::default()
        });
        settle(vcx);
    }
    click(vcx, "rp-art-load-more");
    assert!(!shown(vcx, "rp-art-load-more"), "all of them are listed");
    click(vcx, "rp-art-search");
    vcx.simulate_keystrokes("n");
    settle(vcx);
    let filters = vcx.debug_bounds("rp-art-chip-all").unwrap();
    let first = vcx.debug_bounds("rp-art-group-documents").unwrap();
    assert!(
        first.top() >= filters.bottom(),
        "a search starts at the top"
    );
    vcx.simulate_keystrokes("backspace");

    click(vcx, "rp-art-chip-diagrams");
    assert!(!shown(vcx, "rp-art-group-documents"));
    click(vcx, "rp-art-jump-item-1-0-mmd-0");
    let diagram = vcx.debug_bounds("diag-anchor-item-1-0-mmd-0").unwrap();
    assert!(diagram.top() >= px(0.) && diagram.top() < px(680.));

    click(vcx, "rp-art-chip-all");
    click(vcx, "rp-art-search");
    vcx.simulate_keystrokes("s p e c");
    settle(vcx);
    click(vcx, "rp-art-row-file-docs/spec.pdf");
    state.read_with(vcx, |state, _| {
        assert_eq!(state.window_mode, WorkbenchWindowMode::Editor);
        assert!(state.editor_tabs.iter().any(|tab| matches!(
            &tab.kind,
            EditorTabKind::File { resource, .. } if resource.relative_path == pdf
        )));
    });
    state.update(vcx, |state, cx| {
        state.set_window_mode(WorkbenchWindowMode::Agent, cx);
    });
    settle(vcx);
    click(vcx, "rp-art-search-clear");
    click(vcx, "rp-art-search");
    vcx.simulate_keystrokes("a r c h");
    settle(vcx);
    for key in ["tab", "tab", "tab", "tab", "enter"] {
        vcx.simulate_keystrokes(key);
        settle(vcx);
    }
    let keystroke = Keystroke::parse("enter").unwrap();
    vcx.simulate_event(KeyUpEvent { keystroke });
    settle(vcx);
    assert!(shown(vcx, "rp-art-open-in-editor"));
    click(vcx, "rp-art-open-in-editor");
    state.read_with(vcx, |state, _| {
        assert_eq!(state.window_mode, WorkbenchWindowMode::Editor);
        assert!(state.editor_origin.is_some());
        assert!(state.editor_tabs.iter().any(|tab| matches!(
            &tab.kind,
            EditorTabKind::File { resource, .. } if resource.relative_path == document
        )));
    });

    let overview = cx.new(|_| {
        let mut state = WorkbenchState::new(saved.runtime.clone());
        state.active_project = Some(saved.project.clone());
        state.active_chat_id = Some(saved.chat.clone());
        state
    });
    overview.update(cx, |state, cx| state.sync_overview_db_artifacts_async(cx));
    cx.run_until_parked();
    let listed = overview.read_with(cx, |state, _| state.active_chat_artifact_catalog());
    assert!(listed.iter().any(|artifact| artifact.from_db));
}

#[gpui::test]
fn a_file_picked_in_overview_opens_while_the_list_is_shown(cx: &mut TestAppContext) {
    let _guard = HTML_SERVER_TESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let saved = ProjectWithChat::new();
    fs::write(saved.folder.join("repo/page.html"), "<p>Page</p>").unwrap();
    let page = empty_page(&saved);
    let files = changed_files(&saved, &["page.html"]);
    let turn = finished_turn(&page, 1, vec![files]);
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    show_chat(vcx, &state, &saved, loaded(page, vec![turn]));
    let listed = state.read_with(vcx, |state, _| state.active_chat_artifact_catalog());
    open_artifact(vcx, &state, &listed[0].id);
    assert!(shown(vcx, "rp-art-open-in-editor"));
    click(vcx, "rp-art-open-in-editor");
    state.read_with(vcx, |state, _| {
        let (_, file) = state.active_editor_file().unwrap();
        assert_eq!(file.relative_path, "page.html");
        assert_eq!(state.window_mode, WorkbenchWindowMode::Editor);
        assert!(state.editor_origin.is_some());
    });
    assert_eq!(EphemeralHtmlServer::live_count(), 0);
    wait_until_chromium_is_gone(vcx);
}

#[test]
fn the_catalog_lists_documents_once_in_order_and_no_source_code() {
    for (path, group) in [
        ("README.md", Some(ArtifactGroup::Documents)),
        ("spec.pdf", Some(ArtifactGroup::Documents)),
        ("arch.mmd", Some(ArtifactGroup::Diagrams)),
        ("logo.svg", Some(ArtifactGroup::Diagrams)),
        ("index.html", Some(ArtifactGroup::PagesHtml)),
        ("metrics.csv", Some(ArtifactGroup::Data)),
        ("shot.png", Some(ArtifactGroup::Images)),
        ("demo.mp4", Some(ArtifactGroup::Images)),
        ("clip.webm", Some(ArtifactGroup::Images)),
        ("voice.wav", Some(ArtifactGroup::Images)),
        ("track.flac", Some(ArtifactGroup::Images)),
        ("src/main.rs", None),
        ("package.json", None),
        ("Dockerfile", None),
    ] {
        assert_eq!(artifact_group_for_path(path), group, "{path}");
    }

    let saved = ProjectWithChat::new();
    let page = empty_page(&saved);
    let older = finished_turn(&page, 1, vec![answer(FLOW)]);
    let files = changed_files(&saved, &["README.md", "src/lib.rs"]);
    let newest = finished_turn(&page, 2, vec![files]);
    let loaded = loaded(page, vec![newest]);
    let promoted = ChatArtifact {
        id: "promoted".into(),
        title: "Flow".into(),
        kind: "Mermaid",
        lang: "mermaid".into(),
        markdown: "flowchart TD\nA --> B".into(),
        version: 1,
        version_count: 1,
        summary: None,
        from_db: true,
        origin: ArtifactOrigin::Db,
        origin_turn: None,
        origin_anchor: None,
        has_explicit_title: true,
        history: Vec::new(),
    };
    let older = extract_older_turn_artifacts(&[older], &[], 256);
    let merged = merge_chat_artifacts(&[promoted], Some(&loaded), &[], &older);
    let [diagram, readme] = &merged[..] else {
        panic!("a diagram and a document, not {}", merged.len());
    };
    assert_eq!(diagram.origin_turn, Some(("turn-1".into(), 2)));
    assert_eq!(diagram.origin_anchor.as_deref(), Some("item-1-0-mmd-0"));
    assert_eq!(readme.title, "README.md");
    assert_eq!(readme.origin_turn, Some(("turn-2".into(), 3)));

    let page2 = empty_page(&saved);
    let t1 = finished_turn(
        &page2,
        1,
        vec![answer(
            "## Auth Flow\n```mermaid\nflowchart LR\nA --> B\n```",
        )],
    );
    let t2 = finished_turn(
        &page2,
        2,
        vec![answer(
            "## Auth Flow\n```mermaid\nflowchart LR\nA --> B --> C\n```",
        )],
    );
    let coalesced = merge_chat_artifacts(
        &[],
        Some(&chat_turns::loaded(page2, vec![t2, t1])),
        &[],
        &[],
    );
    assert_eq!(coalesced.len(), 1);
    assert_eq!(coalesced[0].title, "Auth Flow");
    assert!(!coalesced[0].title.contains("Turn "));
    assert_eq!((coalesced[0].version, coalesced[0].version_count), (2, 2));
    assert_eq!(coalesced[0].history.len(), 2);

    let page3 = empty_page(&saved);
    let u1 = finished_turn(
        &page3,
        1,
        vec![answer("```mermaid\nflowchart LR\nLogin --> Session\n```")],
    );
    let u2 = finished_turn(
        &page3,
        2,
        vec![answer("```mermaid\nflowchart LR\nCart --> Invoice\n```")],
    );
    let saved_flow = ChatArtifact {
        id: "saved-flow".into(),
        title: "Flowchart".into(),
        kind: "Mermaid",
        lang: "mermaid".into(),
        markdown: "flowchart LR\nSaved --> Only".into(),
        version: 1,
        version_count: 1,
        summary: None,
        from_db: true,
        origin: ArtifactOrigin::Db,
        origin_turn: None,
        origin_anchor: None,
        has_explicit_title: true,
        history: Vec::new(),
    };
    let unheaded = merge_chat_artifacts(
        &[saved_flow],
        Some(&chat_turns::loaded(page3, vec![u2, u1])),
        &[],
        &[],
    );
    assert_eq!(
        unheaded.len(),
        3,
        "saved + 2 unrelated unnamed flowcharts must all remain"
    );

    let page4 = empty_page(&saved);
    let sg1 = finished_turn(
        &page4,
        1,
        vec![answer(
            "```mermaid\nflowchart LR\nsubgraph Backend\nLogin --> Token\nend\n```",
        )],
    );
    let sg2 = finished_turn(
        &page4,
        2,
        vec![answer(
            "```mermaid\nflowchart LR\nsubgraph Backend\nInvoice --> Ledger\nend\n```",
        )],
    );
    let ext = |body: &str| ItemContent::ExtensionMessage {
        label: SafeText::new("label", "review").unwrap(),
        text: SafeText::new("text", body).unwrap(),
        details: None,
    };
    let ex1 = finished_turn(&page4, 3, vec![ext("First review note")]);
    let ex2 = finished_turn(&page4, 4, vec![ext("Second review note")]);
    let non_explicit = merge_chat_artifacts(
        &[],
        Some(&chat_turns::loaded(page4, vec![ex2, ex1, sg2, sg1])),
        &[],
        &[],
    );
    assert_eq!(
        non_explicit.len(),
        4,
        "shared subgraph names and extension labels must not coalesce"
    );
}

#[gpui::test]
fn an_html_page_runs_only_while_it_is_in_view(cx: &mut TestAppContext) {
    let _guard = HTML_SERVER_TESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let saved = ProjectWithChat::new();
    for id in ["html-a", "html-b"] {
        save_artifact(&saved, id, ArtifactKind::Html, "<html><p>Page</p></html>");
    }
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    open_artifact(vcx, &state, "html-a");
    assert!(shown(vcx, "rp-art-v-html-a-html-live"));
    type Step<'a> = (&'a str, &'a dyn Fn(&mut VisualTestContext), usize);
    let show_tab = |vcx: &mut VisualTestContext, tab| {
        state.update(vcx, |state, cx| state.open_right_pane_lens(tab, cx));
    };
    let edit = |vcx: &mut VisualTestContext| {
        state.update(vcx, |state, cx| {
            state.set_window_mode(WorkbenchWindowMode::Editor, cx);
        });
    };
    let steps: [Step; 6] = [
        ("other", &|vcx| open_artifact(vcx, &state, "html-b"), 1),
        ("code", &|vcx| click(vcx, "rp-art-mode-code"), 0),
        ("preview", &|vcx| click(vcx, "rp-art-mode-preview"), 1),
        ("changes", &|vcx| show_tab(vcx, RightPaneLens::Changes), 0),
        ("back", &|vcx| show_tab(vcx, RightPaneLens::Artifacts), 1),
        ("editor", &edit, 0),
    ];
    for (name, step, live) in steps {
        step(vcx);
        settle(vcx);
        assert_eq!(EphemeralHtmlServer::live_count(), live, "{name}");
        assert_eq!(shown(vcx, "rp-art-v-html-b-html-live"), live == 1, "{name}");
        assert!(!shown(vcx, "rp-art-v-html-a-html-live"), "{name}");
    }
    wait_until_chromium_is_gone(vcx);
}

fn mark(id: &str, quote: &str, occurrence: usize) -> AnnotationMark {
    AnnotationMark {
        id: id.into(),
        quote: Arc::new(quote.into()),
        comment: "comment".into(),
        footer: "You".into(),
        occurrence,
        spans_parts: false,
    }
}

#[gpui::test]
fn a_comment_marks_the_same_words_that_were_selected(cx: &mut TestAppContext) {
    for (source, quote, linked) in [
        (
            "Ship it Friday.",
            "it Friday",
            "Ship [it Friday](sage-annotation:0).",
        ),
        (
            "`it Friday` then it Friday",
            "it Friday",
            "`it Friday` then [it Friday](sage-annotation:0)",
        ),
        ("```\nit Friday\n```", "it Friday", "```\nit Friday\n```"),
        (
            "See [it Friday](https://x.dev).",
            "it Friday",
            "See [it Friday](https://x.dev).",
        ),
        (
            "- **Ship it** Friday, \\*it* _Friday_",
            "it Friday",
            "- **Ship [it](sage-annotation:0)**[ Friday](sage-annotation:0), \\*it* _Friday_",
        ),
        ("one\ntwo", "one\ntwo", "one\ntwo"),
    ] {
        let (out, _) = link_annotation_marks(source, &[mark("a", quote, 0)]);
        assert_eq!(out, linked, "{source:?}");
    }

    cx.update(gpui_component::init);
    let quote = "Review session";
    for (source, starts) in [
        (
            "Use `Review session` here.\n\nReview session one.\n\nReview session two.",
            &["Review session one", "Review session two"][..],
        ),
        (
            "**Review** session a.\n\nReview session b.\n\n- A **Review session** c.",
            &[
                "Review session b",
                "Review session** c",
                "Review** session a",
            ][..],
        ),
    ] {
        let mut marks = Vec::new();
        for (n, start) in starts.iter().enumerate() {
            let (linked, _) = link_annotation_marks(source, &marks);
            let selected = linked.find(start).unwrap();
            let occurrence = occurrence_index_for_range(&linked, quote, selected);
            assert_eq!(occurrence, n, "{start}");
            marks.push(mark(start, quote, occurrence));
        }
        let (linked, spans) = link_annotation_marks(source, &marks);
        let view = cx.new(|cx| TextViewState::markdown(&linked, cx));
        cx.run_until_parked();
        let text = view.read_with(cx, |view, _| view.rendered_text());
        for (span, start) in spans.into_iter().zip(starts) {
            let range = text.range_for_source(span.unwrap()).unwrap();
            let shown = &text.as_str()[range.start..];
            assert!(shown.starts_with(&start.replace("**", "")), "{start}");
        }
    }

    let marks = AnnotationMarks {
        marks: Arc::new((0..4).map(|n| mark(&n.to_string(), quote, n)).collect()),
        on_click: Arc::new(|_, _, _| {}),
    };
    let around_a_diagram = [
        "Review **session** one, Review session two.",
        "Then Review session three, `Review session` four.",
    ];
    let shown = marks_in_parts(&marks, &around_a_diagram).into_iter();
    let shown = shown.map(|part| {
        let marks = part.marks.iter();
        marks
            .map(|m| (m.id.clone(), m.occurrence))
            .collect::<Vec<_>>()
    });
    let expected = [[("0", 0), ("2", 1)], [("1", 0), ("3", 1)]];
    let expected = expected.map(|part| part.map(|(id, n)| (id.to_owned(), n)).to_vec());
    assert_eq!(shown.collect::<Vec<_>>(), expected);
    let overlapping = ["it Friday", "Friday and", "launch", "absent"].map(|q| mark("a", q, 0));
    let ranges = mark_ranges("Ship it Friday and launch", None, &overlapping, &[]);
    assert_eq!(ranges, [5..14, 19..25]);
}

#[gpui::test]
fn comments_are_edited_sent_once_and_kept_after_a_restart(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    let quote = "Ship the Friday launch checklist";
    let plan = format!("{quote} today.\n\n{quote} tomorrow.");
    save_artifact(&saved, "plan", ArtifactKind::Markdown, &plan);
    save_note(&saved, "note-1", "plan", quote, "Selection · v1");
    save_note(&saved, "note-2", "plan", quote, "Selection · v1 · #2");
    save_artifact(&saved, "other", ArtifactKind::Markdown, "Keep it short.");
    save_note(&saved, "note-3", "other", "short", "Selection · v1");
    let click_line = |vcx: &mut VisualTestContext, y: f32| {
        let preview = vcx.debug_bounds("rp-artifact-preview").unwrap();
        let line = preview.origin + point(px(54.), px(y));
        vcx.simulate_mouse_move(line, None, Modifiers::none());
        settle(vcx);
        let comment_shown = shown(vcx, "annotation-mark-tooltip");
        vcx.simulate_click(line, Modifiers::none());
        settle(vcx);
        comment_shown
    };

    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    open_artifact(vcx, &state, "plan");
    assert!(click_line(vcx, 64.));
    assert!(shown(vcx, "ann-focused-card-note-1"));
    assert!(click_line(vcx, 95.));
    assert!(shown(vcx, "ann-focused-card-note-2"));
    assert!(!shown(vcx, "ann-focused-card-note-1"));
    click(vcx, "rp-art-ann-edit-note-2");
    vcx.simulate_input(" updated");
    settle(vcx);
    click(vcx, "ann-edit-save");

    for artifact in ["plan", "plan", "other"] {
        open_artifact(vcx, &state, artifact);
        send_feedback(vcx);
        state.update(vcx, |state, cx| {
            state.toasts.clear();
            cx.notify();
        });
        settle(vcx);
    }
    state.read_with(vcx, |state, _| {
        let chips = state.context_chips_for(&saved.chat);
        for artifact in ["plan", "other"] {
            let feedback = format!("Review feedback on \"{artifact}\"");
            let sent = chips.iter().filter(|c| c.payload.contains(&feedback));
            assert_eq!(sent.count(), 1, "{artifact}");
        }
        assert!(!state.composer_drafts.contains_key(&saved.chat));
    });

    let read = |runtime: &BackendRuntime| {
        let (project, chat) = (&saved.project.id, &saved.chat);
        let artifact = runtime.read_artifact_with_versions(project, chat, "plan", None);
        artifact.unwrap()
    };
    wait_for(vcx, "the edit is stored", |_| {
        let notes = read(&saved.runtime).annotations;
        let second = notes.iter().find(|note| note.id == "note-2").unwrap();
        second.comment == "Comment note-2 updated" && second.anchor.ends_with("#2")
    });
    let restarted = BackendRuntime::open_in(saved.folder.join("profile")).unwrap();
    assert_eq!(read(&restarted).unresolved_annotations.len(), 2);
    let (state, vcx) = open_artifacts_pane(cx, restarted, &saved);
    open_artifact(vcx, &state, "plan");
    click_line(vcx, 95.);
    assert!(shown(vcx, "ann-focused-card-note-2"));
}

fn write_comment_at(vcx: &mut VisualTestContext, y: f32, text: &str) -> String {
    let line = vcx.debug_bounds("rp-artifact-preview").unwrap().origin;
    let [start, end] = [18., 90.].map(|x| line + point(px(x), px(y)));
    vcx.simulate_mouse_move(start, None, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    settle(vcx);
    let captured = vcx.read(|cx| ActiveSelectionScope::last_capture(cx).unwrap());
    let anchor = format_selection_anchor(1, captured.occurrence.unwrap_or(0));
    let place_key = format!("{anchor}\0{}", captured.selected_text);
    click(vcx, "rp-art-sel-comment");
    vcx.simulate_input(text);
    settle(vcx);
    place_key
}

fn write_comment(vcx: &mut VisualTestContext, text: &str) {
    write_comment_at(vcx, 64., text);
}

#[gpui::test]
fn a_comment_being_typed_stays_with_its_artifact(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    for id in ["plan", "other"] {
        save_artifact(&saved, id, ArtifactKind::Markdown, "Ship it on Friday.");
    }
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    open_artifact(vcx, &state, "plan");
    write_comment(vcx, "first");
    open_artifact(vcx, &state, "other");
    assert!(!shown(vcx, "ann-comment-popover"), "picked in Overview");
    write_comment(vcx, "second");
    click(vcx, "rp-art-pick-plan");
    click(vcx, "ann-comp-save");
    assert!(!shown(vcx, "ann-comment-popover"));
    open_artifact(vcx, &state, "other");
    click(vcx, "ann-comp-save");
    wait_for(vcx, "both comments are stored", |_| {
        comments(&saved, "plan") == ["first"] && comments(&saved, "other") == ["second"]
    });
}

#[gpui::test]
fn an_unsaved_comment_outlives_feedback_and_a_look_at_another_chat(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    save_artifact(&saved, "plan", ArtifactKind::Markdown, "Ship it on Friday.");
    save_note(&saved, "note-1", "plan", "Friday", "Selection · v1");
    let other = saved.runtime.create_chat(&saved.project.id).unwrap();
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    open_artifact(vcx, &state, "plan");
    write_comment(vcx, "typed");
    send_feedback(vcx);
    assert!(shown(vcx, "ann-comment-popover"), "after the feedback");

    state.update(vcx, |state, cx| state.select_chat(other, cx));
    settle(vcx);
    assert!(!shown(vcx, "ann-comment-popover"));
    state.update(vcx, |state, cx| state.select_chat(saved.chat.clone(), cx));
    open_artifact(vcx, &state, "plan");
    click(vcx, "ann-comp-save");
    wait_for(vcx, "it is stored", |_| {
        comments(&saved, "plan").contains(&"typed".to_owned())
    });

    write_comment(vcx, "of a deleted chat");
    state.update(vcx, |state, cx| {
        state.purge_chat_ephemeral_state(&saved.chat, cx);
    });
    open_artifact(vcx, &state, "plan");
    assert!(!shown(vcx, "ann-comment-popover"), "its box is gone");
}

#[gpui::test]
fn a_spoken_comment_is_kept_and_the_microphone_stops_out_of_view(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    for id in ["plan", "other"] {
        save_artifact(&saved, id, ArtifactKind::Markdown, "Ship it on Friday.");
    }
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    let dictate = |vcx: &mut VisualTestContext, target: &str| {
        state.update(vcx, |state, cx| {
            state.annotation_voice.active_target_id = Some(target.to_owned());
            cx.notify();
        });
        settle(vcx);
    };
    let is_recording =
        |vcx: &VisualTestContext| state.read_with(vcx, |state, _| state.is_recording());
    open_artifact(vcx, &state, "plan");
    let place = write_comment_at(vcx, 64., "");
    let target = artifact_voice_target_id(&saved.chat, "plan", &place);
    let other_place_target = artifact_voice_target_id(&saved.chat, "plan", "node:other");
    assert_ne!(other_place_target, target);
    dictate(vcx, &target);
    assert!(is_recording(vcx));
    open_artifact(vcx, &state, "other");
    assert!(!is_recording(vcx), "another artifact is shown");
    write_comment(vcx, "typed");
    let spoken = BackendEvent::VoiceDictationEvent {
        session_id: String::new(),
        target_chat_id: VoiceTarget::Annotation {
            target_id: target.clone(),
        }
        .to_wire_key(),
        text: "spoken".into(),
        stable_text: String::new(),
        unstable_tail: String::new(),
        is_final: true,
    };
    state.update(vcx, |state, cx| state.handle_backend_event(spoken, cx));
    open_artifact(vcx, &state, "plan");
    dictate(vcx, &target);
    state.update(vcx, |state, cx| state.set_right_pane(false, false, cx));
    settle(vcx);
    assert!(!is_recording(vcx), "the pane is closed");
    open_artifact(vcx, &state, "plan");
    dictate(vcx, &target);
    state.update(vcx, |state, cx| {
        state.right_pane_lens = RightPaneLens::Changes;
        cx.notify();
    });
    settle(vcx);
    assert!(!is_recording(vcx), "another tab is shown");
    open_artifact(vcx, &state, "plan");
    click(vcx, "ann-comp-save");
    wait_for(vcx, "the spoken words are stored", |_| {
        comments(&saved, "plan") == ["spoken"]
    });
}

fn send_feedback(vcx: &mut VisualTestContext) {
    let in_header = shown(vcx, "rp-art-send");
    click(
        vcx,
        ["rp-art-ann-send", "rp-art-send"][usize::from(in_header)],
    );
}

#[gpui::test]
fn words_for_a_line_stay_with_their_artifact(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    for id in ["plan", "other"] {
        save_artifact(&saved, id, ArtifactKind::Markdown, "One\nTwo\nThree");
    }
    let elsewhere = saved.runtime.create_chat(&saved.project.id).unwrap();
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    open_artifact(vcx, &state, "plan");
    click(vcx, "rp-art-mode-code");
    click(vcx, "rp-art-code-gutter-toggle");
    click(vcx, "rp-art-code-ln-1");
    vcx.simulate_input("first");
    open_artifact(vcx, &state, "other");
    assert!(!shown(vcx, "rp-art-note-submit"));
    click(vcx, "rp-art-code-ln-2");
    vcx.simulate_input("second");
    state.update(vcx, |state, cx| state.select_chat(elsewhere, cx));
    settle(vcx);
    state.update(vcx, |state, cx| state.select_chat(saved.chat.clone(), cx));
    for artifact in ["plan", "other"] {
        open_artifact(vcx, &state, artifact);
        click(vcx, "rp-art-note-submit");
        send_feedback(vcx);
        state.update(vcx, |state, cx| {
            state.toasts.clear();
            cx.notify();
        });
        settle(vcx);
    }
    state.read_with(vcx, |state, _| {
        let chips = state.context_chips_for(&saved.chat);
        for (artifact, line, quote, words) in [
            ("plan", "L1", "One", "first"),
            ("other", "L2", "Two", "second"),
        ] {
            let title = format!("\"{artifact}\"");
            let mut sent = chips.iter().map(|chip| &chip.payload);
            let sent = sent.find(|sent| sent.contains(&title)).unwrap();
            assert!(
                sent.contains(line) && sent.contains(quote) && sent.contains(words),
                "{sent}"
            );
            assert_eq!(sent.contains("first"), words == "first", "{sent}");
        }
    });
}

fn comments(saved: &ProjectWithChat, artifact: &str) -> Vec<String> {
    let (project, chat) = (&saved.project.id, &saved.chat);
    let artifact = saved
        .runtime
        .read_artifact_with_versions(project, chat, artifact, None);
    let notes = artifact.unwrap().annotations.into_iter();
    notes.map(|note| note.comment).collect()
}

fn artifacts_changed(saved: &ProjectWithChat) -> BackendEvent {
    BackendEvent::ArtifactsChanged {
        project_id: saved.project.id.clone(),
        chat_id: saved.chat.clone(),
        artifact_id: None,
    }
}

fn artifact_notice(saved: &ProjectWithChat, chat: &str, change: ArtifactChange) -> BackendEvent {
    BackendEvent::ArtifactsNotice(ArtifactsNotice {
        project_id: saved.project.id.clone(),
        chat_id: chat.to_owned(),
        change,
    })
}

fn unsaved(call: &str, id: Option<&str>, kind: ArtifactKind, content: &str) -> UnsavedArtifact {
    UnsavedArtifact {
        tool_call_id: call.to_owned(),
        artifact_id: id.map(str::to_owned),
        title: Some("Page".to_owned()),
        kind: Some(kind),
        language: None,
        content: content.to_owned(),
        open: true,
        is_patch: false,
    }
}

#[gpui::test]
fn an_artifact_shows_while_the_agent_writes_it_until_it_is_saved_or_refused(
    cx: &mut TestAppContext,
) {
    let saved = ProjectWithChat::new();
    save_artifact(&saved, "plan", ArtifactKind::Markdown, "The plan");
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    open_artifact(vcx, &state, "plan");
    let notice = |chat: &str, change| artifact_notice(&saved, chat, change);
    let writing = |call: &str, id: Option<&str>, content: &str| {
        ArtifactChange::Writing(unsaved(call, id, ArtifactKind::Html, content))
    };
    let send = |vcx: &mut VisualTestContext, events: Vec<BackendEvent>| {
        state.update(vcx, |state, cx| state.handle_backend_events(events, cx));
        settle(vcx);
    };
    const WRITING: &str = "rp-artifact-writing";

    send(vcx, vec![notice("other", writing("call-0", None, "<p>"))]);
    assert!(!shown(vcx, WRITING), "another chat");

    state.update(vcx, |state, cx| {
        state.open_right_pane_lens(RightPaneLens::Changes, cx);
    });
    for lines in [1, 90, 180] {
        let page = "<p>line</p>\n".repeat(lines);
        send(
            vcx,
            vec![notice(&saved.chat, writing("call-1", None, &page))],
        );
        assert!(shown(vcx, WRITING), "{lines}");
        assert!(!shown(vcx, "rp-art-mode-preview"), "nothing to edit yet");
    }
    assert!(
        !shown(vcx, "rp-art-v-unsaved-call-1-html-live"),
        "unfinished page"
    );

    save_artifact(&saved, "page", ArtifactKind::Markdown, "The page");
    let change = ArtifactChange::Saved {
        artifact_id: "page".to_owned(),
        version: 1,
    };
    send(
        vcx,
        vec![artifacts_changed(&saved), notice(&saved.chat, change)],
    );
    wait_for(vcx, "the saved artifact", |vcx| {
        shown(vcx, "rp-artifact-active-page")
    });
    send(
        vcx,
        vec![notice(&saved.chat, writing("call-1", None, "late"))],
    );
    assert!(!shown(vcx, WRITING), "the call is over");

    send(
        vcx,
        vec![notice(&saved.chat, writing("call-2", Some("page"), "new"))],
    );
    assert!(shown(vcx, WRITING), "a new version of the open artifact");
    state.read_with(vcx, |state, _| {
        let live = state
            .active_chat_artifact_catalog()
            .into_iter()
            .find(|a| a.id == "page")
            .unwrap();
        assert_eq!((live.version, live.version_count), (2, 2));
        assert!(matches!(live.origin, ArtifactOrigin::Writing { .. }));
    });
    send(vcx, vec![notice(&saved.chat, ArtifactChange::Refused)]);
    assert!(shown(vcx, "rp-artifact-active-page") && !shown(vcx, WRITING));

    let beside = saved.runtime.create_chat(&saved.project.id).unwrap();
    let focus = |vcx: &mut VisualTestContext, chat: &str, tab| {
        state.update(vcx, |state, cx| {
            state.focus_visible_chat(chat.to_owned(), cx);
            state.open_right_pane_lens(tab, cx);
        });
        settle(vcx);
    };
    state.update(vcx, |state, cx| state.open_chat_to_side(beside.clone(), cx));
    focus(vcx, &saved.chat, RightPaneLens::Changes);
    send(
        vcx,
        vec![notice(
            &saved.chat,
            writing("call-3", Some("page"), "newer"),
        )],
    );
    assert!(shown(vcx, WRITING));
    focus(vcx, &saved.chat, RightPaneLens::Changes);
    focus(vcx, &beside, RightPaneLens::Changes);
    send(vcx, vec![notice(&saved.chat, ArtifactChange::Refused)]);
    focus(vcx, &saved.chat, RightPaneLens::Artifacts);
    assert!(
        !shown(vcx, WRITING),
        "it ended while the other chat was open"
    );
}

#[gpui::test]
fn the_reader_keeps_the_place_when_the_artifact_is_saved(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    save_artifact(&saved, "plan", ArtifactKind::Markdown, "The plan");
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    let send = |vcx: &mut VisualTestContext, events: Vec<BackendEvent>| {
        state.update(vcx, |state, cx| state.handle_backend_events(events, cx));
        settle(vcx);
    };
    let writes = |artifact| artifact_notice(&saved, &saved.chat, ArtifactChange::Writing(artifact));
    let save = |vcx: &mut VisualTestContext, version, text: &str| {
        save_artifact(&saved, "guide", ArtifactKind::Markdown, text);
        let change = ArtifactChange::Saved {
            artifact_id: "guide".to_owned(),
            version,
        };
        let reload = BackendEvent::ArtifactsChanged {
            project_id: saved.project.id.clone(),
            chat_id: saved.chat.clone(),
            artifact_id: Some("guide".to_owned()),
        };
        send(
            vcx,
            vec![reload, artifact_notice(&saved, &saved.chat, change)],
        );
        wait_for(vcx, "the saved artifact", |vcx| {
            shown(vcx, "rp-artifact-active-guide")
        });
    };
    let below_end = |vcx: &mut VisualTestContext| {
        let view = vcx.debug_bounds("rp-artifact-preview").unwrap();
        vcx.debug_bounds("rp-art-reference").unwrap().bottom() - view.bottom()
    };

    let guide = "One more line of the guide.\n\n".repeat(400);
    for end in [40, 4_000, guide.len()] {
        let new = unsaved("call-1", None, ArtifactKind::Markdown, &guide[..end]);
        send(vcx, vec![writes(new)]);
    }
    save(vcx, 1, &guide);
    let at_end = below_end(vcx);
    assert!(at_end < px(40.), "still at the end, {at_end:?} above it");

    let view = vcx.debug_bounds("rp-artifact-preview").unwrap();
    vcx.simulate_event(gpui::ScrollEvent {
        position: view.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(900.))),
        ..Default::default()
    });
    settle(vcx);
    let scrolled = below_end(vcx);
    assert!(scrolled > px(800.), "{scrolled:?}");

    let edited = guide.replacen("One more", "Another", 1);
    let mut patch = unsaved("call-2", Some("guide"), ArtifactKind::Markdown, &edited);
    patch.is_patch = true;
    send(vcx, vec![writes(patch)]);
    save(vcx, 2, &edited);
    assert_eq!(below_end(vcx), scrolled);

    open_artifact(vcx, &state, "plan");
    open_artifact(vcx, &state, "guide");
    assert!(below_end(vcx) > scrolled, "opened again from its start");
}

struct RightPaneArtifactDiagram(Entity<WorkbenchState>, String);

impl Render for RightPaneArtifactDiagram {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.0.read(cx).palette();
        let opts = DiagramCanvasOptions::artifact_pane("rp-art-v-wide", &self.1, false, "Wide")
            .with_fill_pane_height();
        div()
            .w(px(620.))
            .h(px(900.))
            .child(render_diagram_canvas_with_options(
                opts,
                self.0.clone(),
                &palette,
            ))
    }
}

#[gpui::test]
fn right_pane_wide_diagram_fills_stage_at_readable_scale(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-rp-diagram-autofit");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let small = "flowchart LR\nN0[Service 0] --> N1[Service 1]\n".to_owned();
    let wide = (0..10).fold("flowchart LR\n".to_owned(), |s, n| {
        format!("{s}N{n}[Service {n}] --> N{}[Service {}]\n", n + 1, n + 1)
    });
    let (view, vcx) =
        cx.add_window_view(move |_, _| RightPaneArtifactDiagram(state, small.clone()));
    let pump = |vcx: &mut VisualTestContext, count: usize| {
        for _ in 0..count {
            vcx.run_until_parked();
            vcx.update(|window, cx| {
                window.refresh();
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
        }
    };
    pump(vcx, 6);
    view.update(vcx, |v, cx| {
        v.1 = wide;
        cx.notify();
    });
    pump(vcx, 8);
    let stage = vcx.debug_bounds("rp-art-v-wide-stage").unwrap();
    let img = vcx.debug_bounds("rp-art-v-wide-stage-img").unwrap();
    assert!(
        f32::from(stage.size.height) >= 180.0,
        "stage squashed: {stage:?}"
    );
    assert!(
        f32::from(img.size.width) >= f32::from(stage.size.width) * 0.9,
        "grew squashed instead of recomputing open view: {img:?}"
    );
    let fit = vcx.debug_bounds("rp-art-v-wide-zfit").unwrap().center();
    vcx.simulate_click(fit, Modifiers::none());
    pump(vcx, 3);
    let fitted_w = f32::from(
        vcx.debug_bounds("rp-art-v-wide-stage-img")
            .unwrap()
            .size
            .width,
    );
    view.update(vcx, |v, cx| {
        v.1.push_str("N10 --> N11[Audit]\n");
        cx.notify();
    });
    pump(vcx, 6);
    let after_w = f32::from(
        vcx.debug_bounds("rp-art-v-wide-stage-img")
            .unwrap()
            .size
            .width,
    );
    assert!(
        (after_w - fitted_w).abs() < 40.0,
        "zoom reset after version update: {fitted_w} -> {after_w}"
    );
    let center = vcx.debug_bounds("rp-art-v-wide-stage").unwrap().center();
    vcx.simulate_event(ScrollEvent {
        position: center,
        delta: ScrollDelta::Lines(point(0., -3.)),
        modifiers: Modifiers::control(),
        ..Default::default()
    });
    pump(vcx, 3);
    assert!(f32::from(vcx.debug_bounds("rp-art-v-wide-stage").unwrap().size.height) >= 180.0);
    vcx.update(|window, cx| {
        release_all_viewport_rasters(cx);
        window.remove_window();
    });
}

#[gpui::test]
fn artifact_tab_strip_keeps_order_and_scrolls_selected_tab_into_view(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    const TABS: [(&str, &str); 6] = [
        (
            "alpha-architecture-guide",
            "rp-art-pick-alpha-architecture-guide",
        ),
        (
            "beta-rollout-checklist",
            "rp-art-pick-beta-rollout-checklist",
        ),
        ("gamma-latency-metrics", "rp-art-pick-gamma-latency-metrics"),
        ("delta-security-review", "rp-art-pick-delta-security-review"),
        ("epsilon-release-spec", "rp-art-pick-epsilon-release-spec"),
        ("zeta-migration-plan", "rp-art-pick-zeta-migration-plan"),
    ];
    for (id, _) in TABS {
        save_artifact(&saved, id, ArtifactKind::Markdown, &format!("# {id}\n"));
    }
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    let order = |vcx: &mut VisualTestContext| {
        let mut xs: Vec<_> = TABS
            .iter()
            .map(|&(id, sel)| (id, sel, vcx.debug_bounds(sel).unwrap().left()))
            .collect();
        xs.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap());
        xs.into_iter()
            .map(|(id, sel, _)| (id, sel))
            .collect::<Vec<_>>()
    };
    open_artifact(vcx, &state, TABS[0].0);
    let initial = order(vcx);
    open_artifact(vcx, &state, initial[0].0);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let strip = vcx.debug_bounds("rp-art-tabs-scroll").unwrap();
    let last_bounds = vcx.debug_bounds(initial[5].1).unwrap();
    assert!(
        last_bounds.right() > strip.right(),
        "strip must overflow to test reveal: last={last_bounds:?} strip={strip:?}"
    );
    for (pick, sel) in [initial[5], initial[3], initial[0]] {
        open_artifact(vcx, &state, pick);
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(
            order(vcx),
            initial,
            "tab order changed after selecting {pick}"
        );
        let strip = vcx.debug_bounds("rp-art-tabs-scroll").unwrap();
        let tab = vcx.debug_bounds(sel).unwrap();
        assert!(
            tab.left() >= strip.left() - px(1.) && tab.right() <= strip.right() + px(1.),
            "selected tab {pick} clipped outside strip: tab={tab:?} strip={strip:?}"
        );
    }
    click(vcx, initial[1].1);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(order(vcx), initial, "tab order changed after clicking tab");

    let assert_in_view = |vcx: &mut VisualTestContext, selector, when: &str| {
        let strip = vcx.debug_bounds("rp-art-tabs-scroll").unwrap();
        let tab = vcx.debug_bounds(selector).unwrap();
        assert!(
            tab.left() >= strip.left() - px(1.) && tab.right() <= strip.right() + px(1.),
            "{when}: tab={tab:?} strip={strip:?}"
        );
    };
    let (picked, selector) = initial[5];
    open_artifact(vcx, &state, picked);
    let width = |vcx: &mut VisualTestContext| vcx.debug_bounds(selector).unwrap().size.width;
    let plain = width(vcx);
    click(vcx, "rp-art-mode-code");
    vcx.simulate_input("draft ");
    settle(vcx);
    assert!(width(vcx) > plain, "the unsent edit has a dot");
    assert_in_view(vcx, selector, "with an unsent edit");
    save_artifact_at(&saved, picked, ArtifactKind::Markdown, "# Edited", 2000);
    let edited = artifacts_changed(&saved);
    state.update(vcx, |state, cx| {
        state.handle_backend_events(vec![edited], cx)
    });
    wait_for(vcx, "the edited one is first", |vcx| {
        order(vcx)[0].0 == picked
    });
    assert_in_view(vcx, selector, "after an edit");

    let last = order(vcx)[5].1;
    let is_in_view = |vcx: &mut VisualTestContext| {
        let strip = vcx.debug_bounds("rp-art-tabs-scroll").unwrap();
        vcx.debug_bounds(last).unwrap().right() <= strip.right() + px(1.)
    };
    assert!(!is_in_view(vcx));
    vcx.update(|window, cx| window.blur(cx));
    let reached = (0..80).any(|_| {
        vcx.update(|window, cx| window.focus_next(cx));
        settle(vcx);
        is_in_view(vcx)
    });
    assert!(reached, "the keyboard never brought {last} into view");
}

#[gpui::test]
fn a_short_diagram_stays_in_place_while_it_is_zoomed(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-short-diagram");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let row = "flowchart LR\nA --> B\nB --> C\n".to_owned();
    let (_, vcx) = cx.add_window_view(move |_, _| RightPaneArtifactDiagram(state, row));
    settle(vcx);
    wait_for(vcx, "the diagram", |vcx| {
        shown(vcx, "rp-art-v-wide-stage-img")
    });
    let middle = |vcx: &mut VisualTestContext| {
        let picture = vcx.debug_bounds("rp-art-v-wide-stage-img").unwrap();
        picture.center().y - vcx.debug_bounds("rp-art-v-wide-stage").unwrap().top()
    };
    let (start, stage) = (
        middle(vcx),
        vcx.debug_bounds("rp-art-v-wide-stage").unwrap(),
    );
    for notch in [1., 1., 1., -1., -1., -1.] {
        for _ in 0..2 {
            vcx.simulate_event(ScrollEvent {
                position: stage.center(),
                delta: ScrollDelta::Lines(point(0., notch)),
                modifiers: Modifiers::control(),
                ..Default::default()
            });
        }
        settle(vcx);
        let moved = (middle(vcx) - start).abs();
        assert!(moved < px(4.), "the row moved by {moved:?}");
    }
    vcx.update(|_, cx| release_all_viewport_rasters(cx));
}

#[gpui::test]
fn a_chosen_zoom_is_kept_after_an_edit_and_a_look_elsewhere(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    let flow = "flowchart LR\nA --> B\n";
    save_artifact(&saved, "flow", ArtifactKind::Mermaid, flow);
    save_artifact(&saved, "plan", ArtifactKind::Markdown, "The plan");
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    let picture = |vcx: &mut VisualTestContext| {
        wait_for(vcx, "the diagram", |vcx| {
            shown(vcx, "rp-art-v-flow-stage-img")
        });
        settle(vcx);
        vcx.debug_bounds("rp-art-v-flow-stage-img").unwrap().size
    };
    open_artifact(vcx, &state, "flow");
    let natural = picture(vcx);
    click(vcx, "rp-art-v-flow-zin");
    let chosen = picture(vcx);
    assert!(chosen.height > natural.height * 1.2);
    open_artifact(vcx, &state, "plan");
    assert!(!shown(vcx, "rp-art-v-flow-stage-img"));
    open_artifact(vcx, &state, "flow");
    assert_eq!(picture(vcx), chosen, "after a look at another artifact");

    let send = |vcx: &mut VisualTestContext, events| {
        state.update(vcx, |state, cx| state.handle_backend_events(events, cx));
        settle(vcx);
    };
    let longer = format!("{flow}B --> C\n");
    let writing = unsaved("patch", Some("flow"), ArtifactKind::Mermaid, &longer);
    let writing = ArtifactChange::Writing(writing);
    send(vcx, vec![artifact_notice(&saved, &saved.chat, writing)]);
    assert!(!shown(vcx, "rp-art-v-flow-stage-img"));
    save_artifact(&saved, "flow", ArtifactKind::Mermaid, &longer);
    let change = ArtifactChange::Saved {
        artifact_id: "flow".to_owned(),
        version: 2,
    };
    let saving = artifact_notice(&saved, &saved.chat, change);
    send(vcx, vec![artifacts_changed(&saved), saving]);
    wait_for(vcx, "the longer diagram", |vcx| {
        picture(vcx).width > chosen.width
    });
    assert_eq!(picture(vcx).height, chosen.height, "after an edit");
}

#[gpui::test]
fn markdown_toc_scrolls_and_code_line_comments_persist_in_artifacts_db(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    let filler: String = (0..45)
        .map(|i| format!("Paragraph {i} describing architecture details and telemetry.\n\n"))
        .collect();
    let md = format!(
        "# Linux\n\nInstall\n\n## Install\n\n{filler}# Windows\n\n## Install\n\nWindows install details.\n"
    );
    save_artifact(&saved, "long-doc", ArtifactKind::Markdown, &md);
    let many_md: String = (0..31)
        .map(|i| format!("# Heading {i}\n\nText.\n\n"))
        .collect();
    save_artifact(&saved, "many-headings", ArtifactKind::Markdown, &many_md);
    save_artifact(
        &saved,
        "code-note",
        ArtifactKind::Code,
        "fn alpha() {}\nfn beta() {}\nfn gamma() {}\n",
    );

    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    open_artifact(vcx, &state, "long-doc");
    let before_y = vcx.debug_bounds("rp-art-reference").unwrap().top();
    click(vcx, "rp-art-export-toggle");
    click(vcx, "rp-art-export-toc");
    assert!(
        shown(vcx, "rp-art-toc-item-3"),
        "TOC must list duplicate second Install heading"
    );
    click(vcx, "rp-art-toc-item-3");
    settle(vcx);
    let after_y = vcx.debug_bounds("rp-art-reference").unwrap().top();
    assert!(
        after_y < before_y - px(400.),
        "TOC click on second duplicate heading must jump past first: before={before_y:?} after={after_y:?}"
    );

    open_artifact(vcx, &state, "many-headings");
    click(vcx, "rp-art-export-toggle");
    click(vcx, "rp-art-export-toc");
    let toc_box = vcx.debug_bounds("rp-art-toc-menu").unwrap();
    let item_0_before = vcx.debug_bounds("rp-art-toc-item-0").unwrap().top();
    let item_last_before = vcx.debug_bounds("rp-art-toc-item-30");
    assert!(
        item_last_before.is_none_or(|b| b.top() >= toc_box.bottom()),
        "31st heading should start below the visible TOC viewport"
    );
    vcx.simulate_event(ScrollEvent {
        position: toc_box.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-2400.))),
        ..Default::default()
    });
    settle(vcx);
    let item_last = vcx.debug_bounds("rp-art-toc-item-30").unwrap();
    let item_0_after = vcx.debug_bounds("rp-art-toc-item-0").map(|b| b.top());
    assert!(
        item_0_after.is_none_or(|y| y < item_0_before),
        "wheel scroll must move heading 0 upward"
    );
    assert!(
        item_last.bottom() <= toc_box.bottom() + px(4.),
        "wheel scroll must reach 31st heading: item={item_last:?} menu={toc_box:?}"
    );
    click(vcx, "rp-art-toc-item-30");
    settle(vcx);
    assert!(!shown(vcx, "rp-art-toc-menu"));

    open_artifact(vcx, &state, "code-note");
    click(vcx, "rp-art-mode-code");
    click(vcx, "rp-art-code-gutter-toggle");
    click(vcx, "rp-art-code-ln-2");
    vcx.simulate_input("Check beta error path");
    settle(vcx);
    click(vcx, "rp-art-note-submit");
    let expected_anchor = sage_core::artifacts::format_line_anchor(2, false);
    wait_for(vcx, "line comment persisted in artifacts.db", |_| {
        saved
            .runtime
            .read_artifact_with_versions(&saved.project.id, &saved.chat, "code-note", None)
            .ok()
            .is_some_and(|r| {
                r.annotations
                    .iter()
                    .any(|n| n.anchor == expected_anchor && n.comment == "Check beta error path")
            })
    });
    let other_chat = saved.runtime.create_chat(&saved.project.id).unwrap();
    state.update(vcx, |s, cx| {
        s.active_chat_id = Some(other_chat.clone());
        cx.notify();
    });
    settle(vcx);
    state.update(vcx, |s, cx| {
        s.active_chat_id = Some(saved.chat.clone());
        cx.notify();
    });
    settle(vcx);
    open_artifact(vcx, &state, "code-note");
    let persisted = saved
        .runtime
        .read_artifact_with_versions(&saved.project.id, &saved.chat, "code-note", None)
        .unwrap();
    assert_eq!(persisted.annotations.len(), 1);
    assert_eq!(persisted.annotations[0].anchor, expected_anchor);
    let note_sel: &'static str = format!("rp-art-line-note-{}", persisted.annotations[0].id).leak();

    save_artifact(
        &saved,
        "code-note",
        ArtifactKind::Code,
        "fn intro() {}\nfn setup() {}\nfn alpha() {}\nfn beta() {}\nfn gamma() {}\n",
    );
    state.update(vcx, |s, cx| {
        s.handle_backend_events(vec![artifacts_changed(&saved)], cx);
    });
    settle(vcx);
    open_artifact(vcx, &state, "code-note");
    assert!(shown(vcx, note_sel));

    save_artifact(
        &saved,
        "code-note",
        ArtifactKind::Code,
        "fn alpha() {}\nfn gamma() {}\n",
    );
    state.update(vcx, |s, cx| {
        s.handle_backend_events(vec![artifacts_changed(&saved)], cx);
    });
    settle(vcx);
    open_artifact(vcx, &state, "code-note");
    assert!(!shown(vcx, note_sel));

    save_artifact(
        &saved,
        "flow-note",
        ArtifactKind::Mermaid,
        "flowchart LR\nLeftNode[Left] --> RightNode[Right]\n",
    );
    state.update(vcx, |s, cx| {
        s.handle_backend_events(vec![artifacts_changed(&saved)], cx);
    });
    settle(vcx);
    open_artifact(vcx, &state, "flow-note");
    click(vcx, "rp-art-mode-preview");
    wait_for(vcx, "mermaid stage image", |vcx| {
        shown(vcx, "rp-art-v-flow-note-stage-img")
    });
    let img = vcx.debug_bounds("rp-art-v-flow-note-stage-img").unwrap();
    let left_pt = point(img.left() + img.size.width * 0.16, img.center().y);
    let right_pt = point(img.right() - img.size.width * 0.16, img.center().y);
    let right_click = |vcx: &mut VisualTestContext, at: Point<Pixels>| {
        vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        settle(vcx);
    };
    right_click(vcx, left_pt);
    vcx.simulate_input("Keep left words");
    settle(vcx);
    right_click(vcx, right_pt);
    vcx.simulate_input("Keep right words");
    settle(vcx);
    right_click(vcx, left_pt);
    vcx.simulate_keystrokes("enter");
    settle(vcx);
    let left_anchor = sage_core::artifacts::format_node_anchor("LeftNode");
    wait_for(vcx, "left node comment preserved and saved", |_| {
        saved
            .runtime
            .read_artifact_with_versions(&saved.project.id, &saved.chat, "flow-note", None)
            .ok()
            .is_some_and(|r| {
                r.annotations
                    .iter()
                    .any(|n| n.anchor == left_anchor && n.comment == "Keep left words")
            })
    });
    vcx.update(|_, cx| release_all_viewport_rasters(cx));
}

fn solid_png(width: u32, height: u32) -> Vec<u8> {
    let bgra = vec![180u8; (width * height * 4) as usize];
    sage_workbench_store::encode_bgra_png(width, height, &bgra).unwrap()
}

fn drag_between(vcx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    vcx.simulate_mouse_move(from, None, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_move(
        from + point(px(14.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    settle(vcx);
    vcx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    settle(vcx);
}

#[gpui::test]
fn image_viewer_handles_menus_spatial_comments_workspace_reload_and_drop(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    let logo_png = solid_png(240, 160);
    let manifest =
        sage_db::artifacts::ArtifactStore::open_in_directory(&saved.folder.join("profile"))
            .unwrap()
            .store_media_blob(&logo_png, Some("png"))
            .unwrap();
    save_artifact(
        &saved,
        "logo",
        ArtifactKind::Image,
        &manifest.to_json_string().unwrap(),
    );
    let huge_body = "Big document body line.\n".repeat(400);
    save_artifact(&saved, "big-doc", ArtifactKind::Markdown, &huge_body);

    let shot_path = saved.folder.join("repo/shot.png");
    fs::write(&shot_path, solid_png(400, 400)).unwrap();
    let page = empty_page(&saved);
    let turn = finished_turn(
        &page,
        1,
        vec![changed_files(&saved, &["shot.png", "missing.png"])],
    );

    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    vcx.update(|_, cx| sage_gpui_shell::shell::register_keybindings(cx));
    show_chat(vcx, &state, &saved, loaded(page, vec![turn]));
    open_artifact(vcx, &state, "logo");
    wait_for(vcx, "logo image decoded", |vcx| {
        shown(vcx, "rp-art-v-logo-img")
    });

    for (trigger, menu) in [
        ("rp-art-v-logo-zoom-trigger", "rp-art-v-logo-zoom-menu"),
        ("rp-art-v-logo-img-more", "rp-art-v-logo-overflow-menu"),
    ] {
        click(vcx, trigger);
        assert!(shown(vcx, menu), "{menu} must open");
        vcx.simulate_keystrokes("escape");
        settle(vcx);
        assert!(!shown(vcx, menu), "escape must close {menu}");
    }

    click(vcx, "rp-art-v-logo-annotate-toggle");
    let cap = vcx.debug_bounds("rp-art-v-logo-spatial-capture").unwrap();
    let pin_pt = cap.origin + point(cap.size.width * 0.25, cap.size.height * 0.35);
    vcx.simulate_click(pin_pt, Modifiers::none());
    settle(vcx);
    vcx.simulate_input("Pin badge");
    settle(vcx);
    let pin_pt2 = cap.origin + point(cap.size.width * 0.70, cap.size.height * 0.25);
    vcx.simulate_click(pin_pt2, Modifiers::none());
    settle(vcx);
    vcx.simulate_input("Second pin");
    settle(vcx);
    click(vcx, "ann-comp-save");
    wait_for(vcx, "second pin marker rendered", |vcx| {
        shown(vcx, "rp-art-v-logo-spatial-pin-1")
    });
    click(vcx, "ann-comp-save");
    wait_for(vcx, "first pin marker rendered", |vcx| {
        shown(vcx, "rp-art-v-logo-spatial-pin-2")
    });

    let rect_a = cap.origin + point(cap.size.width * 0.45, cap.size.height * 0.40);
    let rect_b = cap.origin + point(cap.size.width * 0.80, cap.size.height * 0.75);
    drag_between(vcx, rect_a, rect_b);
    vcx.simulate_input("Rect region");
    settle(vcx);
    click(vcx, "ann-comp-save");
    wait_for(vcx, "rect marker rendered", |vcx| {
        shown(vcx, "rp-art-v-logo-spatial-rect-3")
    });
    let notes = saved
        .runtime
        .read_artifact_with_versions(&saved.project.id, &saved.chat, "logo", None)
        .unwrap()
        .annotations;
    assert_eq!(notes.len(), 3);
    assert_eq!(
        notes.iter().map(|n| n.comment.as_str()).collect::<Vec<_>>(),
        ["Second pin", "Pin badge", "Rect region"]
    );
    assert_eq!(
        notes
            .iter()
            .map(|n| n.anchor_kind.as_str())
            .collect::<Vec<_>>(),
        ["pin", "pin", "rect"]
    );

    click(vcx, "rp-art-v-logo-zoom-trigger");
    let zoom_menu = vcx.debug_bounds("rp-art-v-logo-zoom-menu").unwrap();
    let row_150 = zoom_menu.origin + point(zoom_menu.size.width * 0.5, px(109.));
    vcx.simulate_click(row_150, Modifiers::none());
    settle(vcx);
    click(vcx, "rp-art-v-logo-bg-checker");
    assert!(shown(vcx, "rp-art-v-logo-bg-checker-active"));
    let zoomed_w = vcx.debug_bounds("rp-art-v-logo-img").unwrap().size.width;
    assert!(
        zoomed_w > px(300.),
        "expected 150% zoom width, got {zoomed_w:?}"
    );
    open_artifact(vcx, &state, "big-doc");
    assert!(!shown(vcx, "rp-art-v-logo-img"));
    open_artifact(vcx, &state, "logo");
    wait_for(vcx, "logo restored after switch", |vcx| {
        shown(vcx, "rp-art-v-logo-img")
    });
    assert!(shown(vcx, "rp-art-v-logo-bg-checker-active"));
    assert_eq!(
        vcx.debug_bounds("rp-art-v-logo-img").unwrap().size.width,
        zoomed_w
    );

    let root_id = &saved.project.roots[0].id;
    let ws_id = format!("ws-file-{root_id}:shot.png");
    let ws_img: &'static str = format!("rp-art-v-{ws_id}-img").leak();
    let ws_pick: &'static str = format!("rp-art-pick-{ws_id}").leak();
    let missing_id = format!("ws-file-{root_id}:missing.png");
    let missing_pick: &'static str = format!("rp-art-pick-{missing_id}").leak();
    let drop_target = vcx.debug_bounds("comp-pill-drop-primary").unwrap().center();
    let drag_img = vcx
        .debug_bounds("rp-art-v-logo-drag-chat")
        .unwrap()
        .center();
    drag_between(vcx, drag_img, drop_target);
    let drag_doc = vcx.debug_bounds("rp-art-pick-big-doc").unwrap().center();
    drag_between(vcx, drag_doc, drop_target);
    let drag_ws = vcx.debug_bounds(ws_pick).unwrap().center();
    drag_between(vcx, drag_ws, drop_target);
    let drag_missing = vcx.debug_bounds(missing_pick).unwrap().center();
    drag_between(vcx, drag_missing, drop_target);
    wait_for(
        vcx,
        "dropped image attachments and failure toast arrive",
        |vcx| {
            state.read_with(vcx, |s, _| {
                s.attachments_for(&saved.chat).len() == 2
                    && s.message_list
                        .messages
                        .iter()
                        .any(|t| t.is_error && !t.message.contains("Attached"))
            })
        },
    );
    state.read_with(vcx, |s, _| {
        let chips = s.context_chips_for(&saved.chat);
        let img_chip = chips
            .iter()
            .find(|c| c.payload.contains("id=\"logo\""))
            .unwrap();
        assert!(img_chip.payload.len() < 160 && !img_chip.payload.contains("base64"));
        let ws_chip = chips
            .iter()
            .find(|c| c.payload.contains(&format!("id=\"{ws_id}\"")))
            .expect("workspace picture chip must be attached");
        assert!(ws_chip.payload.len() < 160 && !ws_chip.payload.contains("base64"));
        assert!(
            !chips
                .iter()
                .any(|c| c.payload.contains(&format!("id=\"{missing_id}\""))),
            "unreadable workspace picture must not attach a chip"
        );
        let doc_chip = chips
            .iter()
            .find(|c| c.payload.contains("id=\"big-doc\""))
            .unwrap();
        assert!(
            doc_chip.payload.len() < 160 && !doc_chip.payload.contains("Big document body"),
            "drop must not inline full text: {}",
            doc_chip.payload
        );
    });

    open_artifact(vcx, &state, &ws_id);
    wait_for(vcx, "initial square workspace image", |vcx| {
        vcx.debug_bounds(ws_img).is_some_and(|b| {
            let ratio = f32::from(b.size.width) / f32::from(b.size.height).max(1.0);
            (ratio - 1.0).abs() < 0.15
        })
    });
    fs::write(&shot_path, solid_png(400, 100)).unwrap();
    state.update(vcx, |s, cx| {
        s.git_revision += 1;
        cx.notify();
    });
    vcx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    assert!(
        vcx.debug_bounds(ws_img).is_some(),
        "workspace image must stay visible while reloading"
    );
    wait_for(vcx, "reloaded wide workspace image", |vcx| {
        vcx.debug_bounds(ws_img).is_some_and(|b| {
            let ratio = f32::from(b.size.width) / f32::from(b.size.height).max(1.0);
            ratio > 3.0
        })
    });
}

#[gpui::test]
fn projectless_chat_drags_saved_image_from_list_and_canvas(cx: &mut TestAppContext) {
    let saved = ProjectWithChat::new();
    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    state.update(vcx, |s, cx| s.create_private_chat(cx));
    settle(vcx);
    let (priv_pid, priv_chat) = state.read_with(vcx, |s, _| {
        assert!(s.is_active_project_private());
        (
            s.active_project.as_ref().unwrap().id.clone(),
            s.active_chat_id.clone().unwrap(),
        )
    });
    let store = sage_db::artifacts::ArtifactStore::open_in_directory(&saved.folder.join("profile"))
        .unwrap();
    for (id, w, h, now_ms) in [("priv-a", 160, 120, 1000), ("priv-b", 120, 160, 1001)] {
        let png = solid_png(w, h);
        let manifest = store.store_media_blob(&png, Some("png")).unwrap();
        saved
            .runtime
            .upsert_chat_artifact(&sage_core::artifacts::CreateArtifactInput {
                id: id.into(),
                project_id: priv_pid.clone(),
                chat_id: priv_chat.clone(),
                turn_id: None,
                title: id.into(),
                kind: ArtifactKind::Image,
                language: None,
                summary: id.into(),
                content: manifest.to_json_string().unwrap(),
                actionable: false,
                now_ms,
            })
            .unwrap();
    }
    state.update(vcx, |s, cx| {
        s.artifacts_revision += 1;
        s.right_pane_open = true;
        s.right_pane_lens = RightPaneLens::Artifacts;
        s.sync_overview_db_artifacts_async(cx);
        cx.notify();
    });
    settle(vcx);
    wait_for(vcx, "private artifact tabs shown", |vcx| {
        shown(vcx, "rp-art-pick-priv-a") && shown(vcx, "rp-art-pick-priv-b")
    });
    let drop_target = vcx.debug_bounds("comp-pill-drop-primary").unwrap().center();
    let pick_a = vcx.debug_bounds("rp-art-pick-priv-a").unwrap().center();
    drag_between(vcx, pick_a, drop_target);
    wait_for(vcx, "projectless list drag attaches image", |vcx| {
        state.read_with(vcx, |s, _| s.attachments_for(&priv_chat).len() == 1)
    });

    open_artifact(vcx, &state, "priv-a");
    wait_for(vcx, "private image decoded", |vcx| {
        shown(vcx, "rp-art-v-priv-a-img")
    });
    click(vcx, "rp-art-v-priv-a-view-canvas");
    wait_for(vcx, "canvas tile shown", |vcx| {
        shown(vcx, "rp-art-v-priv-a-canvas-tile-0")
    });
    let tile_b = vcx
        .debug_bounds("rp-art-v-priv-a-canvas-tile-0")
        .unwrap()
        .center();
    drag_between(vcx, tile_b, drop_target);
    wait_for(vcx, "canvas drag attaches second image", |vcx| {
        state.read_with(vcx, |s, _| s.attachments_for(&priv_chat).len() == 2)
    });
    state.read_with(vcx, |s, _| {
        let chips = s.context_chips_for(&priv_chat);
        assert!(chips.iter().any(|c| c.payload.contains("id=\"priv-a\"")));
        assert!(chips.iter().any(|c| c.payload.contains("id=\"priv-b\"")));
    });
}

#[test]
fn split_markdown_blocks_tracks_exact_line_ranges_and_caps_at_256() {
    use sage_gpui_chat::agent::artifact_surface::{
        MAX_MARKDOWN_GUTTER_BLOCKS, split_markdown_blocks,
    };

    assert!(split_markdown_blocks("   \n\n").is_empty());
    let sample = [
        "# Title",
        "",
        "First line",
        "Second line",
        "",
        "```rust",
        "fn demo() {}",
        "```",
        "",
        "| A | B |",
        "| - | - |",
        "| 1 | 2 |",
        "",
        "> Quoted note",
        "",
        "- item one",
        "- item two",
    ]
    .join("\n");
    let blocks = split_markdown_blocks(&sample);
    let summary: Vec<(usize, usize, &str)> = blocks
        .iter()
        .map(|b| (b.start_line, b.end_line, b.excerpt.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (1, 1, "Title"),
            (3, 4, "First line"),
            (6, 8, "fn demo() {}"),
            (10, 12, "A | B"),
            (14, 14, "Quoted note"),
            (16, 17, "item one"),
        ]
    );

    let many = (1..=300)
        .map(|n| format!("Paragraph {n}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let capped = split_markdown_blocks(&many);
    assert_eq!(capped.len(), MAX_MARKDOWN_GUTTER_BLOCKS);
    let last = capped.last().unwrap();
    assert_eq!(last.start_line, 511);
    assert_eq!(last.end_line, 599);
    assert!(last.raw.contains("Paragraph 256") && last.raw.contains("Paragraph 300"));
}

#[gpui::test]
fn markdown_and_widget_preview_hover_annotations_and_writing_banner_work_end_to_end(
    cx: &mut TestAppContext,
) {
    let saved = ProjectWithChat::new();
    let md = "# Heading\n\nFirst block body.\n\nSecond block body.\n";
    let widget = r#"{"title":"Health","root":{"type":"card","title":"Panel","children":[{"type":"kpi","label":"Pass","value":"99%"}]}}"#;
    save_artifact(&saved, "md-doc", ArtifactKind::Markdown, md);
    save_artifact(&saved, "dash", ArtifactKind::Widget, widget);

    let (state, vcx) = open_artifacts_pane(cx, saved.runtime.clone(), &saved);
    open_artifact(vcx, &state, "md-doc");
    assert!(shown(vcx, "rp-artifact-summary"));

    let add_bounds = vcx
        .debug_bounds("rp-md-gutter-add-3")
        .expect("markdown gutter + for line 3");
    vcx.simulate_mouse_move(add_bounds.center(), None, Modifiers::none());
    settle(vcx);
    click(vcx, "rp-md-gutter-add-3");
    vcx.simulate_input("Clarify first block");
    settle(vcx);
    click(vcx, "ann-comp-save");
    let expected_line_anchor = sage_core::artifacts::format_line_anchor(3, false);
    wait_for(vcx, "markdown gutter line note persisted", |_| {
        saved
            .runtime
            .read_artifact_with_versions(&saved.project.id, &saved.chat, "md-doc", None)
            .ok()
            .is_some_and(|r| {
                r.annotations.iter().any(|n| {
                    n.anchor == expected_line_anchor
                        && n.anchor_kind == "line"
                        && n.comment == "Clarify first block"
                })
            })
    });
    let line_note_id = saved
        .runtime
        .read_artifact_with_versions(&saved.project.id, &saved.chat, "md-doc", None)
        .unwrap()
        .annotations[0]
        .id
        .clone();
    assert!(shown(vcx, "rp-md-gutter-note-3"));
    click(vcx, "rp-md-gutter-note-3");
    let focused_sel: &'static str = format!("ann-focused-card-{line_note_id}").leak();
    assert!(shown(vcx, focused_sel));

    click(vcx, "rp-art-mode-code");
    click(vcx, "rp-art-code-gutter-toggle");
    let code_note_sel: &'static str = format!("rp-art-line-note-{line_note_id}").leak();
    assert!(
        shown(vcx, code_note_sel),
        "Preview gutter comment must show in Code -> Line comments"
    );

    click(vcx, "rp-art-mode-preview");
    let row = vcx.debug_bounds("rp-md-gutter-add-3").unwrap();
    let start = point(row.right() + px(6.), row.center().y);
    let end = point(row.right() + px(95.), row.center().y);
    vcx.simulate_mouse_move(start, None, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    settle(vcx);
    click(vcx, "rp-art-sel-comment");
    vcx.simulate_input("Inline text comment");
    settle(vcx);
    click(vcx, "ann-comp-save");
    wait_for(vcx, "text and line comments coexist", |_| {
        saved
            .runtime
            .read_artifact_with_versions(&saved.project.id, &saved.chat, "md-doc", None)
            .ok()
            .is_some_and(|r| r.annotations.len() == 2)
    });

    open_artifact(vcx, &state, "dash");
    let kpi = vcx.debug_bounds("widget-blk-0.0").expect("widget kpi");
    vcx.simulate_mouse_down(kpi.center(), MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(kpi.center(), MouseButton::Right, Modifiers::none());
    settle(vcx);
    vcx.simulate_input("Verify metric");
    settle(vcx);
    click(vcx, "ann-comp-save");
    let expected_widget_anchor =
        sage_core::artifacts::format_widget_anchor("Metric", "0.0", Some("Pass"));
    wait_for(vcx, "widget block comment persisted", |_| {
        saved
            .runtime
            .read_artifact_with_versions(&saved.project.id, &saved.chat, "dash", None)
            .ok()
            .is_some_and(|r| {
                r.annotations.iter().any(|n| {
                    n.anchor == expected_widget_anchor
                        && n.anchor_kind == "widget"
                        && n.comment == "Verify metric"
                })
            })
    });
    assert!(shown(vcx, "widget-comment-count-0.0"));

    let send = |vcx: &mut VisualTestContext, events: Vec<BackendEvent>| {
        state.update(vcx, |state, cx| state.handle_backend_events(events, cx));
        settle(vcx);
    };
    send(
        vcx,
        vec![artifact_notice(
            &saved,
            &saved.chat,
            ArtifactChange::Writing(unsaved("call-empty", None, ArtifactKind::Markdown, "")),
        )],
    );
    assert!(shown(vcx, "rp-artifact-writing-banner"));
    assert!(shown(vcx, "rp-artifact-writing-empty"));
    save_artifact(&saved, "fresh-md", ArtifactKind::Markdown, "Done.");
    send(
        vcx,
        vec![
            artifacts_changed(&saved),
            artifact_notice(
                &saved,
                &saved.chat,
                ArtifactChange::Saved {
                    artifact_id: "fresh-md".into(),
                    version: 1,
                },
            ),
        ],
    );
    wait_for(vcx, "saved artifact clears writing banner", |vcx| {
        shown(vcx, "rp-artifact-active-fresh-md") && !shown(vcx, "rp-artifact-writing-banner")
    });
}
