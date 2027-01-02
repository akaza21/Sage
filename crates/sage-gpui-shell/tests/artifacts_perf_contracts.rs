//! Black-box performance & cache contract tests for Artifacts, Widgets, and Diagrams
//! (`#1386`, `#1388`, `#1389`, `#1392`, `#1385`).
//!
//! Contracts locked in:
//! 1. Zero-body `ArtifactSummary` (`ArtifactOrigin::DbSummary`) preserves unresolved annotation
//!    counts, deduplicates transcript diagrams via SHA-256 without loading bodies, skips empty
//!    body hashes/previews on inline `ArtifactCardMeta`, and `SharedArtifactCatalog` reuses the
//!    identical `Arc` slice across unchanged frames while invalidating on revision changes.
//! 2. `WidgetLocalState::cached_chart_snapshot` and `CachedSankeyData::layout_for_size` build
//!    once across 500 hover/render passes and rebuild only on state/resize change;
//!    `cached_table_view_shared` invalidates when cell contents change with identical row count;
//!    `build_chart_svg_shared` matches `build_chart_svg` byte-for-byte.
//! 3. `diagram_cache_memory_stat` and `HtmlThumbCache::memory_stat` report bounded `OwnerMemoryStat`
//!    entries under their expected owner keys and caps.

use std::cell::RefCell;
use std::sync::Arc;

use sage_core::artifacts::{ArtifactKind, ArtifactSummary};
use sage_core::widget_spec::{BarMode, ChartKind, ChartPoint, ChartSeries};
use sage_gpui_chat::agent::artifact_card::ArtifactCardMeta;
use sage_gpui_chat::agent::artifact_surface::{
    ArtifactCatalogKey, SharedArtifactCatalog, merge_chat_artifacts, summary_to_chat_artifact,
};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_diagrams::mermaid::diagram_cache_memory_stat;
use sage_gpui_diagrams::mermaid::viewers::html_thumb_cache::{
    HtmlThumbCache, HtmlThumbKey, MAX_HTML_THUMB_ENTRIES, MAX_HTML_THUMB_TOTAL_BYTES,
};
use sage_gpui_diagrams::widgets::{
    CachedSankeyData, ChartQuery, TableSort, WidgetLocalState, build_chart_svg,
    build_chart_svg_shared,
};
use sage_host_protocol::id::HostId;
use sage_workbench_store::content_sha256_hex;

fn sample_summary(id: &str, kind: ArtifactKind, unresolved: usize) -> ArtifactSummary {
    ArtifactSummary {
        id: id.to_owned(),
        project_id: "proj-1".to_owned(),
        chat_id: "chat-1".to_owned(),
        turn_id: None,
        title: format!("Artifact {id}"),
        kind,
        language: None,
        summary: format!("Summary for {id}"),
        actionable: false,
        version: 2,
        unresolved_annotation_count: unresolved,
        resolved_annotation_count: 1,
        created_at: 100,
        updated_at: 200,
        file_path: None,
    }
}

#[test]
fn zero_body_summary_and_shared_catalog_cache_contracts() {
    let diagram_src = "flowchart LR\n  A --> B\n  B --> C";
    let digest = content_sha256_hex(diagram_src.trim().as_bytes());
    let db_diagram = summary_to_chat_artifact(
        &sample_summary("art-mmd", ArtifactKind::Mermaid, 3),
        Some(digest),
    );
    assert!(db_diagram.is_metadata_only());
    assert!(db_diagram.markdown.is_empty());
    assert_eq!(db_diagram.summary_unresolved_annotations(), 3);

    // Inline ArtifactCardMeta must not hash empty markdown when digest is absent, and must derive
    // the exact HtmlThumbKey content hash from content_sha256 when digest is present (#1386).
    let html_body = "<!doctype html><html><body><h1>Live Report</h1></body></html>";
    let html_digest = content_sha256_hex(html_body.as_bytes());
    let db_html_no_digest =
        summary_to_chat_artifact(&sample_summary("art-html", ArtifactKind::Html, 1), None);
    let card_meta = ArtifactCardMeta::from_chat_artifact(&db_html_no_digest);
    assert_eq!(card_meta.kind, "HTML");
    assert_eq!(card_meta.version, Some(2));
    assert_eq!(card_meta.html_content_hash, None);
    assert!(card_meta.preview.is_none());

    let db_html = summary_to_chat_artifact(
        &sample_summary("art-html-dig", ArtifactKind::Html, 0),
        Some(html_digest),
    );
    let card_meta_dig = ArtifactCardMeta::from_chat_artifact(&db_html);
    assert_eq!(
        card_meta_dig.html_content_hash,
        Some(sage_gpui_chat::agent::artifact_surface::hash_artifact_text(
            html_body
        )),
        "metadata-only HTML summary with SHA-256 digest must match full-body HtmlThumbKey hash"
    );

    // Zero-body DB Mermaid diagram deduplicates against identical older transcript Mermaid source.
    let transcript_dup = sage_gpui_chat::agent::artifact_surface::ChatArtifact {
        id: "mmd-turn-1".into(),
        title: "Flow".into(),
        kind: "Mermaid",
        lang: "mermaid".into(),
        markdown: diagram_src.into(),
        version: 1,
        version_count: 1,
        summary: None,
        from_db: false,
        origin: sage_gpui_chat::agent::artifact_surface::ArtifactOrigin::Transcript {
            turn_id: "turn-1".into(),
            turn_num: 1,
        },
        origin_turn: Some(("turn-1".into(), 1)),
        origin_anchor: Some("anchor-1".into()),
        has_explicit_title: true,
        history: Vec::new(),
    };
    let merged = merge_chat_artifacts(
        std::slice::from_ref(&db_diagram),
        None,
        &[],
        &[transcript_dup],
    );
    assert_eq!(
        merged.len(),
        1,
        "zero-body SHA-256 must deduplicate diagram"
    );
    assert_eq!(merged[0].id, "art-mmd");
    assert_eq!(merged[0].origin_anchor.as_deref(), Some("anchor-1"));

    // SharedArtifactCatalog reuses the exact Arc slice across unchanged frames and rebuilds on rev/sig changes.
    let slot = RefCell::new(None);
    let db_arc = vec![Arc::new(db_diagram), Arc::new(db_html)];
    let key1 = ArtifactCatalogKey {
        host_id: HostId::Local,
        project_id: Some("proj-1".into()),
        chat_id: Some("chat-1".into()),
        artifacts_revision: 1,
        git_revision: 1,
        older_revision: 0,
        unsaved_revision: 0,
        repo_changes_sig: 0,
        db_items_ptr: db_arc.as_ptr() as usize,
        db_items_len: db_arc.len(),
        page_turns_len: 0,
        page_projection_revision: 0,
    };
    let first = SharedArtifactCatalog::get_or_build(&slot, key1.clone(), &db_arc, None, &[], &[]);
    for _ in 0..50 {
        let again =
            SharedArtifactCatalog::get_or_build(&slot, key1.clone(), &db_arc, None, &[], &[]);
        assert!(Arc::ptr_eq(&first, &again));
    }
    assert_eq!(slot.borrow().as_ref().unwrap().build_count(), 1);

    let key2 = ArtifactCatalogKey {
        unsaved_revision: 42,
        ..key1.clone()
    };
    let rebuilt = SharedArtifactCatalog::get_or_build(&slot, key2, &db_arc, None, &[], &[]);
    assert!(!Arc::ptr_eq(&first, &rebuilt));
    assert_eq!(slot.borrow().as_ref().unwrap().build_count(), 2);

    // #1387: initial older-artifact discovery must be capped to <= 1 page.
    assert!(
        sage_gpui_core::state::WorkbenchState::initial_older_artifact_page_limit() <= 1,
        "initial older-artifact scan must never fetch > 1 page eagerly"
    );
}

#[test]
fn widget_chart_sankey_and_table_cache_contracts() {
    let palette = SagePalette::dark();
    let local = WidgetLocalState::default();
    let series = vec![
        ChartSeries {
            name: "Actual".into(),
            tone: None,
            group: None,
            optional: None,
            data: vec![
                ChartPoint {
                    label: "Q1".into(),
                    value: 120.0,
                    tone: None,
                    group: None,
                    optional: None,
                    open: None,
                    high: None,
                    low: None,
                    close: None,
                    target: None,
                },
                ChartPoint {
                    label: "Q2".into(),
                    value: 185.0,
                    tone: None,
                    group: None,
                    optional: None,
                    open: None,
                    high: None,
                    low: None,
                    close: None,
                    target: None,
                },
            ],
        },
        ChartSeries {
            name: "Target".into(),
            tone: None,
            group: None,
            optional: None,
            data: vec![
                ChartPoint {
                    label: "Q1".into(),
                    value: 100.0,
                    tone: None,
                    group: None,
                    optional: None,
                    open: None,
                    high: None,
                    low: None,
                    close: None,
                    target: None,
                },
                ChartPoint {
                    label: "Q2".into(),
                    value: 160.0,
                    tone: None,
                    group: None,
                    optional: None,
                    open: None,
                    high: None,
                    low: None,
                    close: None,
                    target: None,
                },
            ],
        },
    ];
    let query = ChartQuery {
        path: "root.0",
        kind: ChartKind::Bar,
        series: &series,
        filter_key: None,
        toggle_key: None,
        scale_key: None,
        min_value_key: None,
    };
    let snap0 = local.cached_chart_snapshot(&query, &palette);
    for _ in 0..500 {
        let hit = local.cached_chart_snapshot(&query, &palette);
        assert!(Arc::ptr_eq(&snap0, &hit));
    }
    assert_eq!(local.chart_build_count(), 1);

    // SharedPlotData SVG export must match legacy build_chart_svg byte-for-byte.
    for kind in [
        ChartKind::Bar,
        ChartKind::Line,
        ChartKind::Area,
        ChartKind::Pie,
    ] {
        let q = ChartQuery { kind, ..query };
        let snap = local.cached_chart_snapshot(&q, &palette);
        let pairs: Vec<_> = snap
            .plot_data
            .series
            .iter()
            .cloned()
            .zip(snap.series_colors.iter().copied())
            .collect();
        let legacy = build_chart_svg(kind, BarMode::Grouped, 0.52, "Sales", &pairs, &[], palette);
        let shared = build_chart_svg_shared(
            kind,
            BarMode::Grouped,
            0.52,
            "Sales",
            &snap.plot_data,
            &snap.series_colors,
            palette,
        );
        assert_eq!(shared, legacy, "SVG parity failed for {kind:?}");
    }

    // Sankey layout computes once across 500 same-size hover frames and recomputes on resize.
    let sankey_series = ChartSeries {
        name: "Flow".into(),
        tone: None,
        group: None,
        optional: None,
        data: vec![
            ChartPoint {
                label: "Source".into(),
                value: 60.0,
                target: Some("Mid".into()),
                tone: None,
                group: None,
                optional: None,
                open: None,
                high: None,
                low: None,
                close: None,
            },
            ChartPoint {
                label: "Mid".into(),
                value: 60.0,
                target: Some("Sink".into()),
                tone: None,
                group: None,
                optional: None,
                open: None,
                high: None,
                low: None,
                close: None,
            },
        ],
    };
    let sankey = CachedSankeyData::from_series(&sankey_series, &palette).unwrap();
    let (_, g0) = sankey.layout_for_size(480.0, 260.0).unwrap();
    for _ in 0..500 {
        let (_, g) = sankey.layout_for_size(480.0, 260.0).unwrap();
        assert!(Arc::ptr_eq(&g0, &g));
    }
    assert_eq!(sankey.layout_build_count(), 1);
    let (_, g_resized) = sankey.layout_for_size(640.0, 320.0).unwrap();
    assert!(!Arc::ptr_eq(&g0, &g_resized));
    assert_eq!(sankey.layout_build_count(), 2);

    // Table cache invalidates when cell contents change with identical row count.
    let cols = vec!["Name".to_owned(), "Score".to_owned()];
    let rows_a = vec![
        vec!["Alpha".into(), "10".into()],
        vec!["Beta".into(), "20".into()],
    ];
    let rows_b = vec![
        vec!["Alpha".into(), "99".into()],
        vec!["Beta".into(), "20".into()],
    ];
    let sort = Some(TableSort {
        column: 1,
        ascending: false,
    });
    let (d1, s1) = local.cached_table_view_shared("tbl.0", &cols, &rows_a, &[], None, sort);
    let (d1_hit, _) = local.cached_table_view_shared("tbl.0", &cols, &rows_a, &[], None, sort);
    assert!(Arc::ptr_eq(&d1, &d1_hit));
    assert_eq!(s1.as_ref(), &[1, 0]);
    let (d2, s2) = local.cached_table_view_shared("tbl.0", &cols, &rows_b, &[], None, sort);
    assert!(!Arc::ptr_eq(&d1, &d2));
    assert_eq!(s2.as_ref(), &[0, 1]);
}

#[gpui::test]
fn diagram_and_html_thumb_owner_memory_stats_contracts(cx: &mut gpui::TestAppContext) {
    let diag_stat = diagram_cache_memory_stat();
    assert_eq!(diag_stat.owner_key, "mermaid.diagram_cache");
    assert_eq!(
        diag_stat.cap_bytes,
        Some(sage_gpui_diagrams::mermaid::MAX_CACHE_BYTES as u64)
    );
    assert!(diag_stat.live_bytes <= diag_stat.cap_bytes.unwrap());
    assert_eq!(diag_stat.active_subscriptions, 0);

    cx.update(|cx| {
        let vp_stat = sage_gpui_diagrams::mermaid::viewport_raster_memory_stat(cx);
        assert_eq!(vp_stat.owner_key, "mermaid.viewport_pool");
        assert_eq!(vp_stat.active_subscriptions, 0);
        assert!(vp_stat.live_bytes <= vp_stat.cap_bytes.unwrap());
    });

    let mut thumbs = HtmlThumbCache::default();
    let key = HtmlThumbKey {
        chat_id: "c1".into(),
        artifact_id: "a1".into(),
        content_hash: 42,
        is_dark: true,
    };
    let (ok, evicted) = thumbs.insert_bytes(key, Arc::from(vec![1u8; 2048]), (320, 200));
    assert!(ok && evicted.is_empty());
    let stat = thumbs.memory_stat();
    assert_eq!(stat.owner_key, "mermaid.html_thumb_cache");
    assert_eq!(stat.live_count, 1);
    assert_eq!(stat.live_bytes, 2048);
    assert_eq!(stat.cap_bytes, Some(MAX_HTML_THUMB_TOTAL_BYTES as u64));
    assert_eq!(stat.cap_count, Some(MAX_HTML_THUMB_ENTRIES));
}
