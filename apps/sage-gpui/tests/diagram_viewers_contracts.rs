//! Black-box contract tests for Wave 3 Lane 2 (`diagram-viewers`):
//! 1. Mermaid/SVG sanitization fail-closed on `<script>`, `on*`, `<foreignObject>`, `javascript:`, `file://`, and UNC paths; ASCII diagrams are never treated as Mermaid while raw `<svg>` splits cleanly.
//! 2. Interactive `ZoomPanState` zoom clamping (`25%..=400%`), drag-to-pan bounds, and Fit/100% reset math.
//! 3. Pure-Rust PNG encoder (`encode_bgra_png`) produces valid PNGs and rejects malformed buffers.
//! 4. RFC 4180 CSV/TSV parsing (quotes, commas, escaped quotes, multiline, TSV auto-detect) + sorting/filtering.
//! 5. Markdown TOC heading extraction (code-fence immunity, inline formatting strip, slug dedupe) & HTML/media viewer security contracts.

use sage_gpui::mermaid::viewers::{
    ArtifactViewerKind, CsvSort, SortDirection, build_sandboxed_html_data_url,
    extract_markdown_toc, format_media_duration, parse_csv, sort_and_filter_rows,
    validate_html_artifact, validate_safe_media_url,
};
use sage_gpui::mermaid::zoom_pan::{MAX_ZOOM, MIN_ZOOM, ZoomPanState};
use sage_gpui::mermaid::{
    MarkdownSegment, encode_bgra_png, is_supported_mermaid_header, prepare_export_svg,
    render_mermaid, render_svg_diagram, sanitize_svg, split_mermaid_blocks, strip_and_sanitize_svg,
};

#[test]
fn svg_and_mermaid_sanitization_blocks_unsafe_payloads_and_ascii_diagrams() {
    for bad_svg in [
        "<svg><script>alert(1)</script></svg>",
        "<svg onload=\"alert(1)\"><rect width=\"10\" height=\"10\"/></svg>",
        "<svg><rect onclick='steal()' width=\"10\" height=\"10\"/></svg>",
        "<svg><foreignObject><div>xss</div></foreignObject></svg>",
        "<svg><a href=\"javascript:alert(1)\"><rect/></a></svg>",
        "<svg><image href=\"file:///etc/passwd\"/></svg>",
        "<svg><rect data-path=\"\\\\evil-host\\share\\secret.txt\"/></svg>",
    ] {
        assert!(
            sanitize_svg(bad_svg).is_err(),
            "sanitize_svg must block: {bad_svg}"
        );
        assert!(
            render_svg_diagram(bad_svg).is_err(),
            "render_svg_diagram must block: {bad_svg}"
        );
    }

    let cleaned = strip_and_sanitize_svg(
        "<svg viewBox=\"0 0 80 40\" onload=\"bad()\"><script>evil()</script><foreignObject><b>x</b></foreignObject><rect onclick=\"x()\" width=\"80\" height=\"40\"/></svg>",
    )
    .expect("strip_and_sanitize_svg should scrub script/foreignObject/on*");
    assert!(cleaned.contains("xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(!cleaned.contains("<script"));
    assert!(!cleaned.contains("foreignObject"));
    assert!(!cleaned.contains("onload"));
    assert!(!cleaned.contains("onclick"));

    assert!(
        strip_and_sanitize_svg("<svg><rect data-x=\"\\\\server\\share\\a\"/></svg>").is_err(),
        "UNC path must still be blocked fail-closed"
    );
    assert!(
        render_mermaid("flowchart TD\nA-->B\nclick A \"file:///etc/passwd\"", true).is_err(),
        "Mermaid click file:// must be blocked"
    );

    let export_svg = prepare_export_svg("flowchart TD\nA[Start] --> B[End]", false, true)
        .expect("safe mermaid export must succeed");
    let export_txt = String::from_utf8(export_svg).expect("valid utf-8");
    assert!(export_txt.starts_with("<svg ") && export_txt.contains("xmlns="));

    for ascii in [
        "+------+     +------+\n| Auth | --> | API  |\n+------+     +------+",
        "┌──────┐     ┌──────┐\n│ Auth │ ──▶ │ API  │\n└──────┘     └──────┘",
        "graph: latency over time",
        "graph of request flow",
    ] {
        assert!(
            !is_supported_mermaid_header(ascii),
            "ASCII/prose must not be falsely detected as Mermaid: {ascii}"
        );
    }

    let md = "Intro\n<svg viewBox=\"0 0 40 20\"><rect width=\"40\" height=\"20\"/></svg>\n```html\n<svg><rect/></svg>\n```\n```mermaid\nflowchart LR\nA --> B\n```\n";
    let segs = split_mermaid_blocks(md);
    assert_eq!(
        segs,
        vec![
            MarkdownSegment::Prose("Intro\n".into()),
            MarkdownSegment::Svg(
                "<svg viewBox=\"0 0 40 20\"><rect width=\"40\" height=\"20\"/></svg>".into()
            ),
            MarkdownSegment::Prose("```html\n<svg><rect/></svg>\n```\n".into()),
            MarkdownSegment::Mermaid("flowchart LR\nA --> B\n".into()),
        ]
    );
}

#[test]
fn zoom_pan_state_clamps_zoom_and_pan_and_resets_cleanly() {
    let mut vp = ZoomPanState::fit();
    assert!(vp.fit_mode);
    assert_eq!(vp.zoom_percent(), 100);

    for _ in 0..30 {
        vp.zoom_in();
    }
    assert!(!vp.fit_mode);
    assert_eq!(vp.zoom, MAX_ZOOM);
    assert_eq!(vp.zoom_percent(), 400);

    for _ in 0..30 {
        vp.zoom_out();
    }
    assert_eq!(vp.zoom, MIN_ZOOM);
    assert_eq!(vp.zoom_percent(), 25);

    vp.reset_to_100();
    assert!(!vp.fit_mode);
    assert_eq!(vp.zoom_percent(), 100);

    vp.apply_wheel_zoom(2.0);
    assert!(vp.zoom > 1.0 && vp.zoom <= MAX_ZOOM);

    vp.set_zoom(2.0);
    vp.begin_drag(100.0, 100.0);
    vp.update_drag(5000.0, -5000.0, 600.0, 400.0, 500.0, 300.0);
    assert!(vp.pan_x.is_finite() && vp.pan_y.is_finite());
    assert!(vp.pan_x <= 500.0 && vp.pan_y >= -400.0);
    vp.end_drag();
    assert!(!vp.dragging);

    vp.reset_fit();
    assert!(vp.fit_mode);
    assert_eq!((vp.pan_x, vp.pan_y, vp.zoom_percent()), (0.0, 0.0, 100));
}

#[test]
fn pure_rust_png_encoder_produces_valid_png_and_rejects_bad_buffers() {
    // 2x2 BGRA pixels
    let bgra: [u8; 16] = [
        0xFF, 0x00, 0x00, 0xFF, // blue
        0x00, 0xFF, 0x00, 0xFF, // green
        0x00, 0x00, 0xFF, 0xFF, // red
        0xFF, 0xFF, 0xFF, 0x80, // semi-transparent white
    ];
    let png = encode_bgra_png(2, 2, &bgra).expect("valid 2x2 PNG");
    assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    assert_eq!(&png[12..16], b"IHDR");
    assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 2);
    assert_eq!(u32::from_be_bytes([png[20], png[21], png[22], png[23]]), 2);
    assert!(png.windows(4).any(|w| w == b"IDAT"));
    assert!(png.windows(4).any(|w| w == b"IEND"));

    assert!(encode_bgra_png(0, 2, &[]).is_err());
    assert!(encode_bgra_png(2, 2, &[0u8; 8]).is_err());
}

#[test]
fn csv_parser_handles_rfc4180_tsv_sorting_and_filtering() {
    let raw = "Name,Score,Notes\r\n\"Alice, A.\",100,\"She said \"\"hello\"\"\"\r\nBob,25,\"line1\nline2\"\r\nCharlie,9,ok\r\n";
    let table = parse_csv(raw, None);
    assert_eq!(table.delimiter, ',');
    assert_eq!(table.headers, vec!["Name", "Score", "Notes"]);
    assert_eq!(table.row_count(), 3);
    assert_eq!(
        table.rows[0],
        vec!["Alice, A.", "100", "She said \"hello\""]
    );
    assert_eq!(table.rows[1], vec!["Bob", "25", "line1\nline2"]);

    let asc = sort_and_filter_rows(
        &table,
        "",
        Some(CsvSort {
            col: 1,
            dir: SortDirection::Asc,
        }),
    );
    assert_eq!(asc, vec![2, 1, 0], "numeric sort: 9 < 25 < 100");

    let desc = sort_and_filter_rows(
        &table,
        "",
        Some(CsvSort {
            col: 1,
            dir: SortDirection::Desc,
        }),
    );
    assert_eq!(desc, vec![0, 1, 2]);

    let filtered = sort_and_filter_rows(&table, "hello", None);
    assert_eq!(filtered, vec![0]);

    let tsv = parse_csv("k\tv\nalpha\t1\nbeta\t2\n", None);
    assert_eq!(tsv.delimiter, '\t');
    assert_eq!(tsv.rows[1], vec!["beta", "2"]);
}

#[test]
fn markdown_toc_html_sandbox_and_viewer_registry_contracts() {
    let md = "# Intro\n```bash\n# not a heading\n```\n~~~\n## also ignored\n~~~\n## **Core** `API` [Docs](https://example.com)\n### Notes\n### Notes\n";
    let toc = extract_markdown_toc(md);
    assert_eq!(toc.len(), 4);
    assert_eq!(
        (toc[0].level, toc[0].text.as_str(), toc[0].slug.as_str()),
        (1, "Intro", "intro")
    );
    assert_eq!(
        (toc[1].level, toc[1].text.as_str(), toc[1].slug.as_str()),
        (2, "Core API Docs", "core-api-docs")
    );
    assert_eq!(toc[2].slug, "notes");
    assert_eq!(toc[3].slug, "notes-1");

    assert!(validate_html_artifact("<h1>Hello</h1>").is_ok());
    assert!(validate_html_artifact("<img src=\"file:///etc/passwd\">").is_err());
    assert!(validate_html_artifact("<a href=\"\\\\corp\\share\\x\">x</a>").is_err());
    let data_url = build_sandboxed_html_data_url("<h1>Hi</h1>").expect("safe html data url");
    assert!(data_url.starts_with("data:text/html;charset=utf-8,"));
    assert!(data_url.contains("Content-Security-Policy"));

    assert!(validate_safe_media_url("https://example.com/demo.mp4").is_ok());
    assert!(validate_safe_media_url("file:///tmp/demo.mp4").is_err());
    assert_eq!(format_media_duration(125.0), "2:05");
    assert_eq!(format_media_duration(3661.0), "1:01:01");

    for (raw, expected) in [
        ("mermaid", ArtifactViewerKind::Mermaid),
        ("svg", ArtifactViewerKind::Svg),
        ("markdown", ArtifactViewerKind::Markdown),
        ("html", ArtifactViewerKind::Html),
        ("csv", ArtifactViewerKind::Csv),
        ("code", ArtifactViewerKind::Code),
        ("image", ArtifactViewerKind::Image),
        ("audio", ArtifactViewerKind::Audio),
        ("video", ArtifactViewerKind::Video),
    ] {
        assert_eq!(ArtifactViewerKind::from_kind_str(raw), expected);
    }
}
