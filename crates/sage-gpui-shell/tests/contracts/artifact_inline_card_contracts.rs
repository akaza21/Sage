use std::sync::Arc;

use crate::chat_turns::{loaded, turn};
use crate::project_with_chat::ProjectWithChat;
use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px, size};
use sage_acp_protocol::contract::SafeText;
use sage_acp_protocol::lifecycle::{ToolState, TurnState};
use sage_acp_store::{ItemContent, TextRole, ToolPresentation};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_domain::chat::{AgentChatSplit, WorkbenchWindowMode};
use sage_gpui_chat::agent::artifact_card::{
    ArtifactCardCache, ArtifactCardMeta, ArtifactCardPreview, ArtifactCardStatus,
    MAX_CACHED_CARD_MODELS, collect_turn_artifact_cards, extract_artifact_card_model,
    extract_artifact_preview,
};
use sage_gpui_core::browser::{MAX_SANDBOX_RETAINED_JPEG_BYTES, retain_sandbox_frame_jpeg};
use sage_gpui_core::state::{RightPaneLens, WorkbenchState};
use sage_gpui_diagrams::mermaid::viewers::{
    HtmlThumbCache, HtmlThumbKey, MAX_HTML_THUMB_ENTRIES, MAX_HTML_THUMB_ENTRY_BYTES,
    MAX_HTML_THUMB_TOTAL_BYTES,
};
use sage_gpui_shell::shell::WorkbenchView;
use sage_workbench_store::ToolTurnDisplay;

fn text<const N: usize>(text: &str) -> SafeText<N> {
    SafeText::new("text", text).unwrap()
}

fn mcp(tool: &str) -> ToolPresentation {
    ToolPresentation::Mcp {
        label: text(tool),
        server_label: text("sage-artifacts"),
        tool_label: text(tool),
        display_title: tool.starts_with("MCP ").then(|| text(tool)),
        progress: None,
        read_only: false,
    }
}

fn call(presentation: ToolPresentation, input: &str, output: &str) -> ItemContent {
    ItemContent::ToolCall {
        presentation,
        input_summary: (!input.is_empty()).then(|| text(input)),
        output_summary: (!output.is_empty()).then(|| text(output)),
    }
}

#[test]
fn every_agent_gets_one_card_for_each_artifact_it_wrote() {
    let saved = ProjectWithChat::new();
    let page = saved.runtime.load_chat_page(&saved.project.id, &saved.chat);
    let done = Some(ToolState::Completed);
    let other = ToolPresentation::Other {
        label: text("sage_create_artifact"),
        raw_kind: None,
    };
    let calls = vec![
        (
            done,
            call(
                mcp("mcp__sage-artifacts__sage_create_artifact"),
                r#"{"id":"dash","title":"Dash","kind":"html","content":"<h1>v1"#,
                r#"{"id":"dash","title":"Dash","kind":"html","version":1}"#,
            ),
        ),
        (
            done,
            call(
                mcp("sage-artifacts/sage_update_artifact"),
                r#"{"id":"dash","content":"<h1>v2</h1>"}"#,
                r#"{"artifact_id":"dash","title":"Dash","kind":"html","version":2}"#,
            ),
        ),
        (
            Some(ToolState::InProgress),
            call(
                mcp("MCP Tool sage_patch_artifact"),
                r#"{"id":"spec","title":"Spec","kind":"markdown"}"#,
                "",
            ),
        ),
        (
            done,
            call(
                other,
                r#"{"id":"grid","title":"Grid","kind":"widget"}"#,
                r#"{"id":"grid","title":"Grid","kind":"widget","version":1}"#,
            ),
        ),
        (
            Some(ToolState::Failed),
            call(
                mcp("sage_create_artifact"),
                r#"{"title":"Broken","kind":"code"}"#,
                "",
            ),
        ),
        (
            done,
            call(
                mcp("mcp__sage-artifacts__sage_list_artifacts"),
                "",
                r#"{"artifacts":[]}"#,
            ),
        ),
    ];
    let turn = turn(&page.unwrap(), 1, TurnState::Completed, calls);
    let items: Vec<_> = turn.items.as_slice().iter().collect();
    let catalog = Default::default();
    let cards = items.iter().map(|item| {
        let card = extract_artifact_card_model(item, &catalog)?;
        Some((card.artifact_id, card.version, card.status, card.clickable))
    });
    let id = |id: &str| Some(id.to_owned());
    let (completed, updating) = (ArtifactCardStatus::Completed, ArtifactCardStatus::Updating);
    assert_eq!(
        cards.collect::<Vec<_>>(),
        [
            Some((id("dash"), Some(1), completed, true)),
            Some((id("dash"), Some(2), completed, true)),
            Some((id("spec"), None, updating, true)),
            Some((id("grid"), Some(1), completed, true)),
            Some((None, None, ArtifactCardStatus::Failed, false)),
            None,
        ]
    );
    let finished = [items[0], items[3], items[1], items[4]];
    let shown = collect_turn_artifact_cards(&finished, &catalog);
    let shown: Vec<_> = shown
        .into_iter()
        .map(|(_, card)| (card.artifact_id, card.version))
        .collect();
    assert_eq!(shown, [(id("dash"), Some(2)), (id("grid"), Some(1))]);
}

#[gpui::test]
fn a_click_on_a_card_opens_that_artifact_of_that_chat(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let ProjectWithChat {
        folder: _folder,
        runtime,
        project,
        chat: left,
    } = ProjectWithChat::new();
    let right = runtime.create_chat(&project.id).unwrap();
    for (chat, id, now_ms) in [
        (&left, "old", 1000),
        (&left, "new", 2000),
        (&right, "plan", 3000),
    ] {
        let artifact = CreateArtifactInput {
            id: id.into(),
            project_id: project.id.clone(),
            chat_id: chat.clone(),
            turn_id: None,
            title: id.into(),
            kind: ArtifactKind::Markdown,
            language: None,
            summary: String::new(),
            content: format!("# {id}"),
            actionable: false,
            now_ms,
        };
        runtime.upsert_chat_artifact(&artifact).unwrap();
    }
    let load = |chat: &str, artifact: &str, versions: std::ops::RangeInclusive<u32>| {
        let page = runtime.load_chat_page(&project.id, chat).unwrap();
        let mut items: Vec<_> = versions
            .map(|version| {
                let input = format!(r#"{{"id":"{artifact}","kind":"markdown"}}"#);
                let output = format!(r#"{{"id":"{artifact}","version":{version}}}"#);
                let write = call(mcp("sage_update_artifact"), &input, &output);
                (Some(ToolState::Completed), write)
            })
            .collect();
        let list = call(mcp("sage_list_artifacts"), "", r#"{"artifacts":[]}"#);
        items.insert(0, (Some(ToolState::Completed), list));
        let answer = ItemContent::Text {
            role: TextRole::Assistant,
            text: text("Done."),
            phase: None,
        };
        items.push((None, answer));
        let turn = turn(&page, 1, TurnState::Completed, items);
        loaded(page, vec![turn])
    };
    let (left_page, right_page) = (load(&left, "old", 1..=2), load(&right, "plan", 1..=1));
    let state = cx.new(|_| {
        let mut state = WorkbenchState::new(runtime.clone());
        state.window_mode = WorkbenchWindowMode::Agent;
        state.active_project = Some(project.clone());
        state.active_chat_id = Some(left.clone());
        state.split_chats = Some(AgentChatSplit {
            project_id: project.id.clone(),
            primary_chat_id: left.clone(),
            secondary_chat_id: right.clone(),
            split_percent: 50,
        });
        state.sidebar_collapsed = true;
        state.overview_open = false;
        state.right_pane_open = false;
        state.transcript_display.tool_turn_display = ToolTurnDisplay::Collapsed;
        state.chat_pages.insert(left.clone(), left_page);
        state.chat_pages.insert(right.clone(), right_page);
        state
    });
    let shown_state = state.clone();
    let (_, vcx) =
        cx.add_window_view(move |window, cx| WorkbenchView::new(shown_state, window, cx));
    let window = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(window, size(px(1440.), px(800.)));
    let settle = |vcx: &mut VisualTestContext| {
        for _ in 0..4 {
            vcx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
            vcx.run_until_parked();
        }
    };
    let click = |vcx: &mut VisualTestContext, selector: &'static str| {
        let bounds = vcx.debug_bounds(selector).expect(selector);
        vcx.simulate_click(bounds.center(), Modifiers::none());
        settle(vcx);
    };
    settle(vcx);

    for step in ["collapsed", "opened"] {
        let first = vcx.debug_bounds("artifact-card-item-primary-item-1-1");
        let last = vcx.debug_bounds("artifact-card-item-primary-item-1-2");
        assert!(first.is_none() && last.is_some(), "{step}");
        if step == "collapsed" {
            click(vcx, "turn-work-hdr:closed:Worked for 3s · 1 action");
        }
    }
    click(vcx, "artifact-card-primary-old");
    assert!(vcx.debug_bounds("rp-artifact-active-old").is_some());
    click(vcx, "artifact-card-secondary-plan");
    assert!(vcx.debug_bounds("rp-artifact-active-plan").is_some());
    state.read_with(vcx, |state, _| {
        assert_eq!(state.active_chat_id.as_ref(), Some(&right));
        assert_eq!(state.right_pane_lens, RightPaneLens::Artifacts);
    });
}

#[test]
fn page_thumbnails_stay_small_and_leave_with_their_chat() {
    let jpeg = b"jpeg".as_slice();
    let too_big = vec![1; MAX_SANDBOX_RETAINED_JPEG_BYTES + 1];
    for (case, sandbox, failed, bytes, kept) in [
        ("a web page", false, false, jpeg, false),
        ("an error", true, true, jpeg, false),
        ("too big", true, false, too_big.as_slice(), false),
        ("an artifact", true, false, jpeg, true),
    ] {
        let retained = retain_sandbox_frame_jpeg(sandbox, failed, bytes);
        assert_eq!(retained.is_some(), kept, "{case}");
    }

    let mut cache = HtmlThumbCache::default();
    let key = |chat: &str, artifact: usize| HtmlThumbKey {
        chat_id: chat.into(),
        artifact_id: artifact.to_string(),
        content_hash: 1,
        is_dark: true,
    };
    let insert = |cache: &mut HtmlThumbCache, chat, artifact, bytes| {
        let jpeg = Arc::from(vec![1; bytes]);
        cache.insert_bytes(key(chat, artifact), jpeg, (800, 600)).0
    };
    assert!(!insert(&mut cache, "a", 0, MAX_HTML_THUMB_ENTRY_BYTES + 1));
    for artifact in 0..MAX_HTML_THUMB_ENTRIES {
        assert!(insert(&mut cache, "a", artifact, 1024));
    }
    assert!(cache.get_jpeg(&key("a", 0)).is_some());
    insert(&mut cache, "a", MAX_HTML_THUMB_ENTRIES, 1024);
    assert_eq!(cache.stats().0, MAX_HTML_THUMB_ENTRIES);
    assert!(cache.contains_key(&key("a", 0)), "used last");
    assert!(!cache.contains_key(&key("a", 1)), "used first");

    for artifact in 0..7 {
        let chat = if artifact < 4 { "a" } else { "b" };
        insert(&mut cache, chat, artifact, 250 * 1024);
        assert!(cache.stats().1 <= MAX_HTML_THUMB_TOTAL_BYTES);
    }
    cache.purge_chat_raw("a");
    assert_eq!(cache.stats(), (3, 3 * 250 * 1024));
}

#[test]
fn inline_cards_extract_bounded_visual_previews_across_artifact_kinds() {
    let widget_json = r#"{"title":"SaaS","root":{"type":"stack","children":[{"type":"select","bind_key":"region","options":["All","NA","EU"],"default":"EU"},{"type":"kpi","label":"ARR","value":"$0","compute":{"op":"sum","filter_key":"region","prefix":"$","decimals":2,"values":[{"value":1200.0,"group":"NA"},{"value":800.0,"group":"EU"}]}},{"type":"chart","chart_type":"pie","inner_radius":0.6,"series":[{"name":"Plan","data":[{"label":"Ent","value":300},{"label":"Pro","value":210}]}]}]}}"#;
    match extract_artifact_preview("Widget", None, widget_json) {
        Some(ArtifactCardPreview::Widget { kpis, bars, tags }) => {
            assert_eq!(kpis.len(), 1);
            assert_eq!(kpis[0].1, "$800.00");
            assert_eq!(bars.len(), 2);
            assert!(tags.iter().any(|t| t == "Donut"));
            assert!(tags.iter().any(|t| t == "1 filter"));
        }
        other => panic!("expected widget preview, got {other:?}"),
    }
    let mut big_csv = String::from("quarter,arr,region\n");
    for i in 0..1_500 {
        big_csv.push_str(&format!("Q{i},1680000,NorthAmericaRegionLabel\n"));
    }
    assert!(big_csv.len() > 16 * 1024);
    match extract_artifact_preview("CSV", None, &big_csv) {
        Some(ArtifactCardPreview::Csv {
            rows,
            cols,
            headers,
            sample_rows,
        }) => {
            assert_eq!((rows, cols), (Some(1_500), 3));
            assert_eq!(headers, ["quarter", "arr", "region"]);
            assert_eq!(sample_rows.len(), 2);
        }
        other => panic!("expected csv preview, got {other:?}"),
    }
    match extract_artifact_preview(
        "Code",
        Some("rust"),
        "fn main() {\n    println!(\"ok\");\n}\n",
    ) {
        Some(ArtifactCardPreview::Snippet {
            lines,
            meta,
            is_code,
        }) => {
            assert!(is_code && lines.len() == 3);
            assert_eq!(meta.as_deref(), Some("rust · 3 lines"));
        }
        other => panic!("expected code snippet preview, got {other:?}"),
    }
    assert!(matches!(
        extract_artifact_preview("Mermaid", None, "flowchart LR\nA[Data] --> B[Chart]"),
        Some(ArtifactCardPreview::Diagram { is_svg: false, .. })
    ));
    let media_manifest = r#"{"sageMedia":1,"source":"blob","sha256":"abc","mime":"audio/wav"}"#;
    assert_eq!(
        extract_artifact_preview("Audio", None, media_manifest),
        None
    );
    assert_eq!(
        extract_artifact_preview("Video", None, media_manifest),
        None
    );

    let v1_json = r#"{"title":"Rev","root":{"type":"kpi","label":"ARR","value":"$1.0M"}}"#;
    let v5_json = r#"{"title":"Rev","root":{"type":"kpi","label":"ARR","value":"$5.0M"}}"#;
    let saved = ProjectWithChat::new();
    let page = saved
        .runtime
        .load_chat_page(&saved.project.id, &saved.chat)
        .unwrap();
    let input = serde_json::json!({"id":"rev","title":"Rev","kind":"widget","content":v1_json});
    let output = r#"{"id":"rev","title":"Rev","kind":"widget","version":1}"#;
    let item = call(mcp("sage_create_artifact"), &input.to_string(), output);
    let old_html = call(
        mcp("sage_patch_artifact"),
        r#"{"id":"page","edits":[]}"#,
        r#"{"id":"page","title":"Page","kind":"html","version":1}"#,
    );
    let t = turn(
        &page,
        1,
        TurnState::Completed,
        vec![
            (Some(ToolState::Completed), item),
            (Some(ToolState::Completed), old_html),
        ],
    );
    let mut catalog = std::collections::HashMap::new();
    catalog.insert(
        "rev".to_owned(),
        ArtifactCardMeta {
            id: "rev".into(),
            title: "Rev".into(),
            kind: "Widget",
            language: None,
            version: Some(5),
            html_content_hash: None,
            preview: extract_artifact_preview("Widget", None, v5_json).map(Arc::new),
        },
    );
    catalog.insert(
        "page".to_owned(),
        ArtifactCardMeta {
            id: "page".into(),
            title: "Page".into(),
            kind: "HTML",
            language: None,
            version: Some(5),
            html_content_hash: Some(99),
            preview: None,
        },
    );
    assert_eq!(
        extract_artifact_card_model(&t.items.as_slice()[1], &catalog).and_then(|c| c.content_hash),
        None
    );
    let card = extract_artifact_card_model(&t.items.as_slice()[0], &catalog).unwrap();
    match card.preview.as_deref() {
        Some(ArtifactCardPreview::Widget { kpis, .. }) => assert_eq!(kpis[0].1, "$1.0M"),
        other => panic!("v1 card must use v1 call content, got {other:?}"),
    }

    let full_widget = r#"{"title":"Rev","root":{"type":"kpi","label":"Total","value":"0","compute":{"op":"sum","values":[{"value":1180},{"value":20}]}}}"#;
    let cut_input = r#"{"id":"cut","title":"Rev","kind":"widget","content":"{\"title\":\"Rev\",\"root\":{\"type\":\"kpi\",\"label\":\"Total\",\"value\":\"0\",\"compute\":{\"op\":\"sum\",\"values\":[{\"value\":1180},{\"value\":2"#;
    let cut_item = call(
        mcp("sage_create_artifact"),
        cut_input,
        r#"{"id":"cut","title":"Rev","kind":"widget","version":1}"#,
    );
    let cut_turn = turn(
        &saved
            .runtime
            .load_chat_page(&saved.project.id, &saved.chat)
            .unwrap(),
        2,
        TurnState::Completed,
        vec![(Some(ToolState::Completed), cut_item)],
    );
    let cut_proj = &cut_turn.items.as_slice()[0];
    assert_eq!(
        extract_artifact_card_model(cut_proj, &Default::default()).and_then(|c| c.preview),
        None
    );
    catalog.insert(
        "cut".to_owned(),
        ArtifactCardMeta {
            id: "cut".into(),
            title: "Rev".into(),
            kind: "Widget",
            language: None,
            version: Some(5),
            html_content_hash: None,
            preview: extract_artifact_preview("Widget", None, full_widget).map(Arc::new),
        },
    );
    assert_eq!(
        extract_artifact_card_model(cut_proj, &catalog).and_then(|c| c.preview),
        None
    );
    catalog.get_mut("cut").unwrap().version = Some(1);
    let mut cache = ArtifactCardCache::default();
    let first = cache.get_or_extract(cut_proj, &catalog).unwrap();
    let second = cache.get_or_extract(cut_proj, &catalog).unwrap();
    match first.preview.as_deref() {
        Some(ArtifactCardPreview::Widget { kpis, .. }) => assert_eq!(kpis[0].1, "1,200"),
        other => panic!("cut widget must use saved preview, got {other:?}"),
    }
    let cut_md_item = call(
        mcp("sage_create_artifact"),
        r##"{"id":"md","title":"Report","kind":"markdown","content":"# Intro\nBody"##,
        r#"{"id":"md","title":"Report","kind":"markdown","version":1}"#,
    );
    let cut_md_turn = turn(
        &saved
            .runtime
            .load_chat_page(&saved.project.id, &saved.chat)
            .unwrap(),
        4,
        TurnState::Completed,
        vec![(Some(ToolState::Completed), cut_md_item)],
    );
    let cut_md_preview =
        extract_artifact_card_model(&cut_md_turn.items.as_slice()[0], &Default::default())
            .and_then(|c| c.preview);
    match cut_md_preview.as_deref() {
        Some(ArtifactCardPreview::Snippet {
            lines,
            meta,
            is_code,
        }) => assert!(!is_code && !lines.is_empty() && meta.is_none()),
        other => panic!("cut markdown must omit section count, got {other:?}"),
    }
    assert!(Arc::ptr_eq(
        first.preview.as_ref().unwrap(),
        second.preview.as_ref().unwrap()
    ));
    let mut changed = cut_proj.clone();
    changed.tool_state = Some(ToolState::Failed);
    assert_eq!(
        cache.get_or_extract(&changed, &catalog).unwrap().status,
        ArtifactCardStatus::Failed
    );
    let page = saved
        .runtime
        .load_chat_page(&saved.project.id, &saved.chat)
        .unwrap();
    let many: Vec<_> = (0..=MAX_CACHED_CARD_MODELS)
        .map(|i| {
            let inp =
                format!(r##"{{"id":"m{i}","title":"M{i}","kind":"markdown","content":"# H"}}"##);
            (
                Some(ToolState::Completed),
                call(mcp("sage_create_artifact"), &inp, ""),
            )
        })
        .collect();
    let many_turn = turn(&page, 3, TurnState::Completed, many);
    for it in many_turn.items.as_slice() {
        let _ = cache.get_or_extract(it, &catalog);
    }
    assert_eq!(cache.len(), MAX_CACHED_CARD_MODELS);
    cache.clear();
    assert!(cache.is_empty());
}
