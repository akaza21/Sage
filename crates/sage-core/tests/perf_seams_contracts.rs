//! Black-box contract tests for additive `sage_core` performance seams (`#1386`, `#1392`, `#1419`).
//!
//! Contracts locked in:
//! 1. `ArtifactOverviewSummary` retains at most 5 rows while preserving exact total & annotation
//!    counts across 128 summaries, and `normalize_diagram_hash` deduplicates trimmed bodies.
//! 2. `SharedPlotData` / `SharedTableData` share `Arc` backing across clones, align sparse/negative
//!    and single-point series, and invalidate on same-row-count table cell edits.
//! 3. `validate_media_byte_range` clamps valid ranges, admits `offset == total_bytes`, and fails
//!    closed on `max_bytes == 0`, `offset > total_bytes`, and `total_bytes > limit`.

use sage_core::artifacts::{
    ArtifactKind, ArtifactOverviewSummary, ArtifactSummary, MAX_ARTIFACT_BLOB_BYTES,
    OVERVIEW_MAX_ARTIFACT_ROWS, normalize_diagram_hash,
};
use sage_core::error::AppError;
use sage_core::limits::{MEDIA_PREVIEW_RANGE_MAX_BYTES, MediaByteRange, validate_media_byte_range};
use sage_core::widget_spec::{
    ChartPoint, ChartSeries, SharedPlotData, SharedTableData, table_content_fingerprint,
};

fn summary_fixture(idx: usize, unresolved: usize, resolved: usize) -> ArtifactSummary {
    ArtifactSummary {
        id: format!("art-{idx}"),
        project_id: "p1".into(),
        chat_id: "c1".into(),
        turn_id: None,
        title: format!("Doc {idx}"),
        kind: ArtifactKind::Markdown,
        language: None,
        summary: "summary".into(),
        actionable: false,
        version: 1,
        unresolved_annotation_count: unresolved,
        resolved_annotation_count: resolved,
        created_at: 100,
        updated_at: 200 + idx as i64,
        file_path: None,
    }
}

#[test]
fn overview_summary_caps_rows_and_diagram_hash_deduplicates_whitespace() {
    let summaries: Vec<ArtifactSummary> = (0..128)
        .map(|i| summary_fixture(i, usize::from(i % 4 == 0), 1))
        .collect();
    let overview = ArtifactOverviewSummary::from_summaries(&summaries, OVERVIEW_MAX_ARTIFACT_ROWS);
    assert_eq!(overview.total_count, 128);
    assert_eq!(overview.top_rows.len(), 5);
    assert!(overview.has_more);
    assert_eq!(overview.unresolved_annotation_total, 32);
    assert_eq!(overview.resolved_annotation_total, 128);
    assert_eq!(summaries[0].total_annotation_count(), 2);

    assert_eq!(
        normalize_diagram_hash("  graph TD\n  A-->B\n"),
        normalize_diagram_hash("graph TD\n  A-->B")
    );
    assert_ne!(
        normalize_diagram_hash("graph TD\n  A-->B"),
        normalize_diagram_hash("graph TD\n  A-->C")
    );
}

#[test]
fn shared_plot_and_table_seams_reuse_arcs_and_detect_same_row_count_edits() {
    let point = |label: &str, value: f64| ChartPoint {
        label: label.into(),
        value,
        open: None,
        high: None,
        low: None,
        close: None,
        target: None,
        group: None,
        optional: None,
        tone: None,
    };
    let series = vec![
        ChartSeries {
            name: "A".into(),
            data: vec![point("Q1", -12.5), point("Q3", 40.0)],
            tone: None,
            group: None,
            optional: None,
        },
        ChartSeries {
            name: "B".into(),
            data: vec![point("Q1", 5.0), point("Q2", 18.0)],
            tone: None,
            group: None,
            optional: None,
        },
    ];
    let plot = SharedPlotData::from_series(1, series);
    let hover_clone = plot.clone();
    assert_eq!(plot.series_strong_count(), 2);
    assert!(std::sync::Arc::ptr_eq(&plot.series, &hover_clone.series));
    assert_eq!(plot.value_bounds(), Some((-12.5, 40.0)));
    assert_eq!(
        plot.aligned_rows
            .iter()
            .map(|r| (r.label.as_str(), r.values.clone()))
            .collect::<Vec<_>>(),
        vec![
            ("Q1", vec![Some(-12.5), Some(5.0)]),
            ("Q2", vec![None, Some(18.0)]),
            ("Q3", vec![Some(40.0), None]),
        ]
    );
    drop(hover_clone);
    assert_eq!(plot.series_strong_count(), 1);

    let cols = vec!["Name".into(), "Val".into()];
    let rows_v1 = vec![vec!["x".into(), "1".into()], vec!["y".into(), "2".into()]];
    let rows_v2 = vec![vec!["x".into(), "1".into()], vec!["y".into(), "9".into()]];
    let table = SharedTableData::from_parts(1, cols.clone(), rows_v1);
    assert!(!table.matches(1, table_content_fingerprint(&cols, &rows_v2)));
}

#[test]
fn media_byte_range_validator_enforces_bounds_and_eof() {
    let ok = validate_media_byte_range(0, 64 * 1024, 4 * 1024 * 1024, MAX_ARTIFACT_BLOB_BYTES)
        .expect("valid initial slice");
    assert_eq!(
        ok,
        MediaByteRange {
            offset: 0,
            len: 64 * 1024,
            total_bytes: 4 * 1024 * 1024,
            eof: false,
        }
    );

    let clamped = validate_media_byte_range(
        0,
        MEDIA_PREVIEW_RANGE_MAX_BYTES * 2,
        MAX_ARTIFACT_BLOB_BYTES as u64,
        MAX_ARTIFACT_BLOB_BYTES,
    )
    .expect("clamped slice");
    assert_eq!(clamped.len, MEDIA_PREVIEW_RANGE_MAX_BYTES);
    assert!(!clamped.eof);

    let at_eof = validate_media_byte_range(1024, 512, 1024, MAX_ARTIFACT_BLOB_BYTES)
        .expect("offset == total_bytes yields eof");
    assert_eq!(at_eof.len, 0);
    assert!(at_eof.eof);

    assert!(matches!(
        validate_media_byte_range(0, 0, 1024, MAX_ARTIFACT_BLOB_BYTES),
        Err(AppError::InvalidRequest(_))
    ));
    assert!(matches!(
        validate_media_byte_range(1025, 64, 1024, MAX_ARTIFACT_BLOB_BYTES),
        Err(AppError::InvalidRequest(_))
    ));
    assert!(matches!(
        validate_media_byte_range(
            0,
            64,
            (MAX_ARTIFACT_BLOB_BYTES + 1) as u64,
            MAX_ARTIFACT_BLOB_BYTES
        ),
        Err(AppError::ResourceLimit(_))
    ));
}
