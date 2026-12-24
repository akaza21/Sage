//! Black-box contract tests for Wave 3 Lane 2 (`diagram-viewers`):
//! 1. Mermaid/SVG sanitization fail-closed on `<script>`, `on*`, `<foreignObject>`, `javascript:`, `file://`, and UNC paths; ASCII diagrams are never treated as Mermaid while raw `<svg>` splits cleanly.
//! 2. Interactive `ZoomPanState` zoom clamping (`25%..=400%`), drag-to-pan bounds, and Fit/100% reset math.
//! 3. Pure-Rust PNG encoder (`encode_bgra_png`) produces valid PNGs and rejects malformed buffers.
//! 4. RFC 4180 CSV/TSV parsing (quotes, commas, escaped quotes, multiline, TSV auto-detect) + sorting/filtering.
//! 5. Markdown TOC heading extraction (code-fence immunity, inline formatting strip, slug dedupe) & HTML/media viewer security contracts.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;

use sage_gpui::browser::{
    ArtifactSandboxConfig, BrowserPaneMode, build_chromium_launch_args_for_mode,
    sandbox_fetch_command,
};
use sage_gpui::mermaid::viewers::{
    ARTIFACT_TOKEN_HEADER, ArtifactViewerKind, CsvSort, EphemeralHtmlServer, SortDirection,
    extract_markdown_toc, format_media_duration, inject_sandbox_csp_with_theme, parse_csv,
    sort_and_filter_rows, validate_html_artifact, validate_safe_media_url,
};
use sage_gpui::mermaid::zoom_pan::{MAX_ZOOM, MIN_ZOOM, ZoomPanState};
use sage_gpui::mermaid::{
    MarkdownSegment, encode_bgra_png, is_supported_mermaid_header, prepare_export_svg,
    render_mermaid, render_svg_diagram, sanitize_svg, split_mermaid_blocks, strip_and_sanitize_svg,
};
use serde_json::json;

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
    assert!(vp.fit_mode && vp.zoom_percent() == 100);
    for _ in 0..30 {
        vp.zoom_in_from(None);
    }
    assert!(!vp.fit_mode && vp.zoom == MAX_ZOOM && vp.zoom_percent() == 400);
    for _ in 0..30 {
        vp.zoom_out_from(None);
    }
    assert!(vp.zoom == MIN_ZOOM && vp.zoom_percent() == 25);
    vp.reset_to_100();
    assert!(!vp.fit_mode && vp.zoom_percent() == 100);
    vp.apply_wheel_zoom_from(2.0, None, None);
    assert!(vp.zoom > 1.0 && vp.zoom <= MAX_ZOOM);
    vp.set_zoom(2.0);
    vp.begin_drag(100.0, 100.0);
    vp.update_drag(5000.0, -5000.0, 600.0, 400.0, 500.0, 300.0);
    assert!(
        vp.pan_x.is_finite() && vp.pan_y.is_finite() && vp.pan_x <= 500.0 && vp.pan_y >= -400.0
    );
    vp.end_drag();
    vp.reset_fit();
    assert!(
        !vp.dragging && vp.fit_mode && (vp.pan_x, vp.pan_y, vp.zoom_percent()) == (0.0, 0.0, 100)
    );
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
    assert!(inject_sandbox_csp_with_theme("<h1>Hi</h1>", true).contains("Content-Security-Policy"));

    assert!(validate_safe_media_url("https://example.com/demo.mp4").is_ok());
    assert!(validate_safe_media_url("file:///tmp/demo.mp4").is_err());
    assert_eq!(format_media_duration(125.0), "2:05");
    assert_eq!(format_media_duration(3661.0), "1:01:01");

    for (raw, expected) in [
        ("mermaid", ArtifactViewerKind::Mermaid),
        ("svg", ArtifactViewerKind::Svg),
        ("markdown", ArtifactViewerKind::Markdown),
        ("code", ArtifactViewerKind::Code),
        ("html", ArtifactViewerKind::Html),
        ("csv", ArtifactViewerKind::Csv),
        ("image", ArtifactViewerKind::Image),
        ("audio", ArtifactViewerKind::Audio),
        ("video", ArtifactViewerKind::Video),
    ] {
        assert_eq!(ArtifactViewerKind::from_kind_str(raw), expected);
    }
}

fn send_http(addr: &str, raw_req: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect ephemeral preview server");
    stream
        .write_all(raw_req.as_bytes())
        .expect("write preview request");
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    resp
}

#[gpui::test]
fn html_artifact_sandbox_blocks_forms_navigation_popups_outbound_and_webrtc(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use std::net::TcpListener;
    use std::time::Duration;

    // 1. Meta refresh neutralization + CSP injection + iframe/object stripping.
    let raw = r#"<html><head lang="en"><meta http-equiv="refresh" content="0;url=https://evil.example"></head><body><form action="https://evil.example" method="post"></form></body></html>"#;
    let doc = inject_sandbox_csp_with_theme(raw, true);
    assert!(
        !doc.to_ascii_lowercase().contains("http-equiv=\"refresh\"")
            && doc.contains("form-action 'none'")
    );
    let stripped = inject_sandbox_csp_with_theme(
        "<html><body><iframe src='about:blank'></iframe><object data='x'></object><p>ok</p></body></html>",
        true,
    );
    assert!(
        !stripped.to_ascii_lowercase().contains("<iframe")
            && !stripped.to_ascii_lowercase().contains("<object")
    );

    // 2. Real EphemeralHtmlServer enforces GET-only, unguessable path, per-session token, and non-cross-site.
    let srv = EphemeralHtmlServer::start(doc).expect("start ephemeral server");
    let parsed = url::Url::parse(&srv.url).expect("parse server url");
    let addr = format!("{}:{}", parsed.host_str().unwrap(), parsed.port().unwrap());
    let (path, tok) = (parsed.path(), &srv.auth_token);
    let ok = send_http(
        &addr,
        &format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{ARTIFACT_TOKEN_HEADER}: {tok}\r\n\r\n"),
    );
    assert!(
        ok.starts_with("HTTP/1.1 200 OK")
            && ok.contains("sandbox allow-scripts;")
            && ok.contains("Cross-Origin-Resource-Policy: same-origin")
    );
    for (req, status) in [
        (
            format!(
                "POST {path} HTTP/1.1\r\nHost: {addr}\r\n{ARTIFACT_TOKEN_HEADER}: {tok}\r\n\r\n"
            ),
            "HTTP/1.1 405",
        ),
        (
            format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
            "HTTP/1.1 403",
        ),
        (
            format!(
                "GET {path} HTTP/1.1\r\nHost: {addr}\r\n{ARTIFACT_TOKEN_HEADER}: {tok}\r\nSec-Fetch-Site: cross-site\r\n\r\n"
            ),
            "HTTP/1.1 403",
        ),
        (
            format!(
                "GET /preview.html HTTP/1.1\r\nHost: {addr}\r\n{ARTIFACT_TOKEN_HEADER}: {tok}\r\n\r\n"
            ),
            "HTTP/1.1 404",
        ),
    ] {
        assert!(
            send_http(&addr, &req).starts_with(status),
            "expected {status}"
        );
    }

    // 3. Y1 network boundary + CDP Fetch.requestPaused gate: verify a real local TCP listener
    //    CAN be reached by a direct control connection (proving the counter is non-vacuous), then
    //    assert the sandbox blocks IP literals / loopback / ::1 / hostnames and leaves accepts unchanged.
    let probe = TcpListener::bind("127.0.0.1:0").expect("bind loopback probe");
    let probe_addr = probe.local_addr().unwrap();
    let probe_port = probe_addr.port();
    probe.set_nonblocking(true).expect("nonblocking probe");
    let accepts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let stop_probe = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (acc_bg, stop_bg) = (accepts.clone(), stop_probe.clone());
    let probe_thread = std::thread::spawn(move || {
        while !stop_bg.load(std::sync::atomic::Ordering::Relaxed) {
            if let Ok((stream, _)) = probe.accept() {
                acc_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                drop(stream);
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    });
    let _ctrl = TcpStream::connect_timeout(&probe_addr, Duration::from_millis(250))
        .expect("Y1 control: direct TCP connect to local probe must succeed");
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    while accepts.load(std::sync::atomic::Ordering::SeqCst) == 0
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        accepts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "Y1 control: probe listener must count the direct connection"
    );

    let cfg = ArtifactSandboxConfig {
        allowed_url: srv.url.clone(),
        auth_token: srv.auth_token.clone(),
    };
    let mode = BrowserPaneMode::ArtifactSandbox(cfg.clone());
    assert!(mode.allows_navigation_to(&srv.url));
    for (method, req_url, expected_cmd) in [
        ("GET", srv.url.clone(), "Fetch.continueRequest"),
        ("POST", srv.url.clone(), "Fetch.failRequest"),
        (
            "GET",
            "http://192.0.2.1:3478/turn".to_owned(),
            "Fetch.failRequest",
        ),
        (
            "GET",
            format!("http://127.0.0.1:{probe_port}/exfil"),
            "Fetch.failRequest",
        ),
        (
            "GET",
            format!("http://[::1]:{probe_port}/exfil"),
            "Fetch.failRequest",
        ),
        (
            "GET",
            "https://evil.example/exfil".to_owned(),
            "Fetch.failRequest",
        ),
    ] {
        if expected_cmd == "Fetch.failRequest" && method == "GET" {
            assert!(
                !mode.allows_navigation_to(&req_url),
                "nav must block {req_url}"
            );
        }
        let evt = json!({"method":"Fetch.requestPaused","params":{"requestId":"r1","request":{"url":req_url,"method":method}}});
        assert_eq!(
            sandbox_fetch_command(&cfg, &evt).map(|(c, _)| c),
            Some(expected_cmd),
            "{method} {req_url}"
        );
    }

    // 4. X2 engine-level containment launch-flag asserts.
    let std_args = build_chromium_launch_args_for_mode(Path::new("/tmp/p"), 800, 600, None);
    let sb_args =
        build_chromium_launch_args_for_mode(Path::new("/tmp/p"), 800, 600, Some(&srv.url));
    for pref in [
        "--force-webrtc-ip-handling-policy=",
        "--proxy-server=",
        "--proxy-bypass-list=",
        "--host-resolver-rules=",
    ] {
        assert!(
            !std_args.iter().any(|a| a.starts_with(pref)),
            "std must not carry {pref}"
        );
    }
    for req in [
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_owned(),
        "--proxy-server=http://127.0.0.1:9".to_owned(),
        format!("--proxy-bypass-list=<-loopback>;{addr}"),
        "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1".to_owned(),
    ] {
        assert!(sb_args.iter().any(|a| a == &req), "sandbox missing {req}");
    }
    assert!(
        sb_args
            .iter()
            .any(|a| a.starts_with("--disable-features=") && a.contains("Prerender2"))
    );

    // 5. Real BrowserPane sandbox rejects external navigation and leaves probe listener at 0 accepts.
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let root = std::env::temp_dir().join(format!("sage-html-sb-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let runtime = sage_gpui::runtime::BackendRuntime::open_in(root.join("profile")).unwrap();
    let state = cx.new(|_| sage_gpui::state::WorkbenchState::new(runtime));
    let (pane, vcx) = cx.add_window_view(|w, cx| {
        sage_gpui::browser::BrowserPane::new_artifact_sandbox(
            state.clone(),
            srv.url.clone(),
            srv.auth_token.clone(),
            w,
            cx,
        )
    });
    pane.read_with(vcx, |p, _| assert!(p.is_artifact_sandbox()));
    vcx.update(|w, cx| {
        pane.update(cx, |p, cx| {
            p.load_url(format!("http://127.0.0.1:{probe_port}/exfil"), w, cx);
            p.load_url("https://evil.example/exfil".into(), w, cx);
        })
    });
    vcx.run_until_parked();
    assert!(state.read_with(vcx, |s, _| s.toasts.iter().any(|t| {
        t.message
            .contains("Navigation blocked in sandboxed preview")
    })));
    assert_eq!(
        accepts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "Y1: sandboxed BrowserPane must add 0 connections beyond the direct control"
    );
    stop_probe.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = probe_thread.join();
    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui::test]
fn diagram_cache_renders_six_large_diagrams_within_budget_and_recovers_after_eviction(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use sage_gpui::mermaid::{
        DiagramCache, DiagramEntryState, DiagramRasterSpec, MAX_CACHE_BYTES,
        make_diagram_cache_key, rasterize_diagram_for_inline, rasterize_diagram_for_lightbox,
    };

    let svg = cx.update(|cx| cx.svg_renderer());
    let spec = DiagramRasterSpec { scale_factor: 1.5 };
    let sources: Vec<String> = (0..6)
        .map(|i| {
            format!(
                "flowchart LR\n\
                 A{i}[Client Request {i}] --> B{i}[Gateway Router]\n\
                 B{i} --> C{i}[Auth Validator]\n\
                 C{i} --> D{i}[Session Store]\n\
                 C{i} --> E{i}[Tool Dispatcher]\n\
                 E{i} --> F{i}[SQLite Ledger]\n\
                 E{i} --> G{i}[Worker Pool]\n\
                 G{i} --> H{i}[Stream Renderer]\n"
            )
        })
        .collect();

    // 1. Display-sized rasterization stays compact (~<= 3 MB) while Lightbox rasterizes higher-res.
    let rendered: Vec<_> = sources
        .iter()
        .map(|s| rasterize_diagram_for_inline(s, false, true, spec, &svg).expect("inline raster"))
        .collect();
    for d in &rendered {
        assert!(
            d.byte_size > 0 && d.byte_size <= 3 * 1024 * 1024,
            "inline raster must stay compact (got {} bytes)",
            d.byte_size
        );
    }
    let hi_res = rasterize_diagram_for_lightbox(&sources[0], false, true, 2.0, &svg)
        .expect("lightbox high-res raster");
    assert!(
        hi_res.size(0).width.0 >= rendered[0].render_image.size(0).width.0,
        "lightbox image should be at least as sharp as inline raster"
    );
    cx.update(|cx| sage_gpui::editor::image_tab::drop_render_image(hi_res, cx));

    let off_screen = |index: usize| {
        let mut diagram = rendered[index].clone();
        diagram.render_image = std::sync::Arc::new(gpui::RenderImage::new(Vec::new()));
        diagram
    };
    // 2. Scrolling through 6 large diagrams renders all 6 while staying strictly under MAX_CACHE_BYTES.
    let mut full_cache = DiagramCache::with_budget(MAX_CACHE_BYTES);
    for (idx, src) in sources.iter().enumerate() {
        let key = make_diagram_cache_key(src, true, false, spec.scale_factor);
        let (_, st, spawn, _) = full_cache.lookup_or_pend(key);
        assert!(spawn && matches!(st, DiagramEntryState::Pending));
        let _ = full_cache.finish(key, Ok(off_screen(idx)));
        let (_, ready, _, _) = full_cache.lookup_or_pend(key);
        assert!(
            matches!(ready, DiagramEntryState::Ready(Ok(_))),
            "diagram {idx} must render cleanly"
        );
        assert!(full_cache.total_bytes() <= MAX_CACHE_BYTES);
        let _ = full_cache.advance_frame();
    }
    // V4: scale changes keep serving the previous-scale raster across repeated renders while
    // Pending (never flashing "Rendering diagram...") and spawn once; cache key is width-free.
    let scaled_key = make_diagram_cache_key(&sources[0], true, false, 2.0);
    let (_, st_r1, spawn_r1, _) = full_cache.lookup_or_pend(scaled_key);
    let (_, st_r2, spawn_r2, _) = full_cache.lookup_or_pend(scaled_key);
    assert!(
        spawn_r1 && !spawn_r2,
        "V4: scale change must spawn once while Pending"
    );
    assert!(
        matches!(st_r1, DiagramEntryState::Ready(Ok(_)))
            && matches!(st_r2, DiagramEntryState::Ready(Ok(_))),
        "V4: repeated renders while Pending must keep showing previous-scale raster, never Pending"
    );

    // 3. Tight budget refusal is NEVER cached as Ready(Err); diagram renders once off-screen memory frees.
    let tight_budget = rendered[0].byte_size + rendered[1].byte_size + 64;
    let mut tight = DiagramCache::with_budget(tight_budget);
    let keys: Vec<_> = sources[..3]
        .iter()
        .map(|s| make_diagram_cache_key(s, true, false, spec.scale_factor))
        .collect();
    // Frame 1: diagrams 0 and 1 occupy budget; diagram 2 exceeds budget in the same frame.
    for (i, key) in keys[..2].iter().enumerate() {
        assert!(tight.lookup_or_pend(*key).2);
        let _ = tight.finish(*key, Ok(off_screen(i)));
    }
    assert!(tight.lookup_or_pend(keys[2]).2);
    let dropped = tight.finish(keys[2], Ok(off_screen(2)));
    assert_eq!(
        dropped.len(),
        1,
        "refused image must be dropped immediately"
    );
    assert!(tight.total_bytes() <= tight_budget);
    assert!(
        !matches!(
            tight.lookup_or_pend(keys[2]).1,
            DiagramEntryState::Ready(Err(_))
        ),
        "budget refusal must never be cached as Ready(Err)"
    );
    // Frame 2: advance frame (diagrams 0 & 1 scrolled off-screen); diagram 2 evicts them and renders!
    let _ = tight.advance_frame();
    let (_, st2, spawn2, _) = tight.lookup_or_pend(keys[2]);
    assert!(
        spawn2 && matches!(st2, DiagramEntryState::Pending),
        "refused diagram must retry once off-screen entries can be evicted"
    );
    let evicted = tight.finish(keys[2], Ok(off_screen(2)));
    assert!(
        !evicted.is_empty(),
        "off-screen diagrams must evict to make room"
    );
    assert!(matches!(
        tight.lookup_or_pend(keys[2]).1,
        DiagramEntryState::Ready(Ok(_))
    ));
    assert!(tight.total_bytes() <= tight_budget);

    // T7: Two visible diagrams that together exceed budget must NOT evict each other in a loop,
    // and Mermaid parse errors surface a plain reason without "memory budget".
    let err_msg = sage_gpui::mermaid::plain_diagram_error("Mermaid parse error: unexpected token");
    assert_eq!(err_msg, "Could not render diagram: unexpected token");
    assert!(!err_msg.to_ascii_lowercase().contains("memory budget"));
    let one_diagram_budget = rendered[0].byte_size + rendered[1].byte_size - 1;
    let mut no_loop = DiagramCache::with_budget(one_diagram_budget);
    assert!(no_loop.lookup_or_pend(keys[0]).2);
    let _ = no_loop.finish(keys[0], Ok(off_screen(0)));
    assert!(no_loop.lookup_or_pend(keys[1]).2);
    let _ = no_loop.finish(keys[1], Ok(off_screen(1)));
    // Next frame with BOTH diagrams still visible: key 0 stays Ready, key 1 stays Deferred (no loop).
    let _ = no_loop.advance_frame();
    assert!(matches!(
        no_loop.lookup_or_pend(keys[0]).1,
        DiagramEntryState::Ready(Ok(_))
    ));
    let (_, st_loop, spawn_loop, _) = no_loop.lookup_or_pend(keys[1]);
    assert!(
        !spawn_loop && matches!(st_loop, DiagramEntryState::Deferred),
        "T7: visible diagram 1 must stay Deferred while visible diagram 0 holds the frame budget"
    );

    // 4. T3 + U6-L3 + W23 Live P3 + L1: Real WorkbenchView with Lightbox open + hi-res image.
    for (raw, ext, want) in [
        ("flowchart", "png", "flowchart.png"),
        ("flowchart.", "svg", "flowchart.svg"),
        ("diagram.svg", "svg", "diagram.svg"),
    ] {
        assert_eq!(
            sage_gpui::mermaid::export::ensure_save_extension(std::path::PathBuf::from(raw), ext),
            std::path::PathBuf::from(want)
        );
    }
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    cx.update(sage_gpui::shell::register_keybindings);
    let root = std::env::temp_dir().join(format!("sage-lb-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let runtime = sage_gpui::runtime::BackendRuntime::open_in(root.join("profile")).unwrap();
    let state = cx.new(|_| sage_gpui::state::WorkbenchState::new(runtime));
    let hi_res = cx.read(|cx| {
        rasterize_diagram_for_lightbox(&sources[0], false, true, 2.0, &cx.svg_renderer()).unwrap()
    });
    let hi_res_weak = std::sync::Arc::downgrade(&hi_res);
    let lb_item = sage_gpui::state::LightboxImageItem {
        label: "Flowchart".into(),
        caption: String::new(),
        data_url: None,
        resource: None,
        decoded: None,
        render_image: Some(rendered[0].render_image.clone()),
        diagram_source: Some((sources[0].clone(), false)),
        text_overlay: rendered[0].text_overlay.clone(),
        hit_index: rendered[0].hit_index.clone(),
    };
    let lb_key = (0, sources[0].clone(), true, 0, 1088, 704, true, 0, 0, 0);
    state.update(cx, |s, cx| {
        s.open_lightbox(vec![lb_item.clone()], 0, cx);
        s.set_lightbox_hi_res(
            sage_gpui::state::LightboxHiResDiagram {
                key: lb_key.clone(),
                image: hi_res,
                width: 1600.0,
                height: 700.0,
                crop: None,
                text_overlay: None,
                hit_index: None,
            },
            0,
            cx,
        );
    });
    let st_win = state.clone();
    let (_wb, vcx) =
        cx.add_window_view(move |w, cx| sage_gpui::shell::WorkbenchView::new(st_win, w, cx));
    let step = |vcx: &mut gpui::VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };
    step(vcx);
    step(vcx);

    // L1: Wide (1600x700) Fit paints non-empty, zoom-in grows lb-stage-img.
    let fit_wide = vcx.debug_bounds("lb-stage-img").expect("L1 wide Fit");
    assert!(f32::from(fit_wide.size.width) >= 200.0 && f32::from(fit_wide.size.height) >= 80.0);
    vcx.simulate_event(gpui::ScrollEvent {
        position: fit_wide.center(),
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 2.0)),
        modifiers: gpui::Modifiers::control(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    step(vcx);
    let zoomed = vcx.debug_bounds("lb-stage-img").expect("L1 zoom-in");
    assert!(f32::from(zoomed.size.width) > f32::from(fit_wide.size.width));

    // (a) Native save-dialog blur guard keeps Lightbox open.
    {
        let _dialog = sage_gpui::native_dialog::acquire_native_dialog_guard();
        vcx.update(|_, cx| sage_gpui::shell::handle_window_blur(&state, cx));
        assert!(state.read_with(vcx, |s, _| s.lightbox.is_some()));
    }
    // (b) Lightbox "…" menu -> 1st Escape closes menu, 2nd closes Lightbox + drops hi-res.
    let more = vcx.debug_bounds("lb-more").expect("lb-more");
    vcx.simulate_click(more.center(), gpui::Modifiers::none());
    step(vcx);
    assert!(vcx.debug_bounds("lb-more-menu").is_some());
    vcx.simulate_keystrokes("escape");
    step(vcx);
    assert!(
        vcx.debug_bounds("lb-more-menu").is_none()
            && state.read_with(vcx, |s, _| s.lightbox.is_some())
    );
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(state.read_with(vcx, |s, _| s.lightbox.is_none()) && hi_res_weak.upgrade().is_none());

    // (c) Tall (700x1400) paints in Fit; Alt-Tab blur without dialog guard closes Lightbox.
    state.update(vcx, |s, cx| {
        s.open_lightbox(
            vec![sage_gpui::state::LightboxImageItem {
                label: "TallFlow".into(),
                ..lb_item
            }],
            0,
            cx,
        );
        s.set_lightbox_hi_res(
            sage_gpui::state::LightboxHiResDiagram {
                key: lb_key,
                image: rendered[0].render_image.clone(),
                width: 700.0,
                height: 1400.0,
                crop: None,
                text_overlay: rendered[0].text_overlay.clone(),
                hit_index: rendered[0].hit_index.clone(),
            },
            0,
            cx,
        );
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let fit_tall = vcx.debug_bounds("lb-stage-img").expect("L1 tall Fit");
    assert!(f32::from(fit_tall.size.width) >= 100.0 && f32::from(fit_tall.size.height) >= 200.0);
    vcx.update(|_, cx| sage_gpui::shell::handle_window_blur(&state, cx));
    assert!(state.read_with(vcx, |s, _| s.lightbox.is_none()));

    // L2: axis_locked_hscroll (used by code blocks, CSV, diffs) keeps vertical wheel on the
    // outer transcript and pans sideways only on Shift+Wheel or horizontal trackpad gestures.
    struct HScrollHost {
        v: gpui::ScrollHandle,
    }
    impl gpui::Render for HScrollHost {
        fn render(
            &mut self,
            _window: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{
                InteractiveElement as _, IntoElement as _, ParentElement as _,
                StatefulInteractiveElement as _, Styled as _, div, px,
            };
            div()
                .id("l2-outer")
                .w(px(400.0))
                .h(px(300.0))
                .overflow_y_scroll()
                .track_scroll(&self.v)
                .child(
                    div().w_full().h(px(900.0)).child(
                        sage_gpui::mermaid::highlight::axis_locked_hscroll_box(
                            "l2-inner",
                            sage_gpui::mermaid::highlight::HScrollHeight::Fixed(140.0),
                            None,
                            0.0,
                            Some(sage_gpui::mermaid::highlight::ScrollbarMode::Hover),
                            div()
                                .debug_selector(|| "l2-wide".to_owned())
                                .w(px(1200.0))
                                .h(px(120.0))
                                .into_any_element(),
                        ),
                    ),
                )
        }
    }
    let wheel = |hcx: &mut gpui::VisualTestContext,
                 pos: gpui::Point<gpui::Pixels>,
                 dx: f32,
                 dy: f32,
                 modifiers: gpui::Modifiers| {
        hcx.simulate_event(gpui::ScrollEvent {
            position: pos,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(dx), gpui::px(dy))),
            modifiers,
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        hcx.update(|w, cx| w.draw(cx).clear(cx));
    };
    let v_h = gpui::ScrollHandle::new();
    let v_clone = v_h.clone();
    let (_host, hcx) = cx.add_window_view(move |_, _| HScrollHost { v: v_clone });
    hcx.update(|w, cx| w.draw(cx).clear(cx));
    let x0 = f32::from(hcx.debug_bounds("l2-wide").expect("l2-wide").origin.x);
    wheel(
        hcx,
        gpui::point(gpui::px(120.0), gpui::px(60.0)),
        0.0,
        -40.0,
        gpui::Modifiers::none(),
    );
    let after_vert = hcx.debug_bounds("l2-wide").expect("l2-wide");
    let x_vert = f32::from(after_vert.origin.x);
    assert!(
        (x_vert - x0).abs() < 0.5 && f32::from(v_h.offset().y) < -10.0,
        "L2 vertical"
    );
    wheel(
        hcx,
        gpui::point(gpui::px(120.0), after_vert.bottom() - gpui::px(20.0)),
        -80.0,
        0.0,
        gpui::Modifiers::none(),
    );
    let after_horiz = hcx.debug_bounds("l2-wide").expect("l2-wide");
    let x_horiz = f32::from(after_horiz.origin.x);
    assert!(x_horiz < x0 - 10.0, "L2 horizontal gesture");
    let v_before_shift = v_h.offset().y;
    let y_shift = (after_horiz.bottom() - gpui::px(10.0)).max(gpui::px(4.0));
    wheel(
        hcx,
        gpui::point(gpui::px(120.0), y_shift),
        0.0,
        -80.0,
        gpui::Modifiers::shift(),
    );
    let x_shift = f32::from(hcx.debug_bounds("l2-wide").expect("l2-wide").origin.x);
    assert!(
        x_shift < x_horiz - 10.0 && v_h.offset().y == v_before_shift,
        "L2 Shift+wheel"
    );
    // W2: chat_text_view_style() locks assistant Markdown code blocks to horizontal axis so a
    // vertical wheel over a wide fenced code block scrolls the transcript without sideways pan.
    let style = sage_gpui::agent::chat_text_view_style();
    assert_eq!(style.code_block.restrict_scroll_to_axis, Some(true));
    struct MdCodeHost {
        v: gpui::ScrollHandle,
        tv: gpui::Entity<gpui_component::text::TextViewState>,
    }
    impl gpui::Render for MdCodeHost {
        fn render(
            &mut self,
            _window: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{
                InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
                Styled as _, div, px,
            };
            div()
                .id("w2-md-outer")
                .w(px(400.0))
                .h(px(260.0))
                .overflow_y_scroll()
                .track_scroll(&self.v)
                .child(
                    div().w_full().h(px(900.0)).child(
                        gpui_component::text::TextView::new(&self.tv)
                            .style(sage_gpui::agent::chat_text_view_style()),
                    ),
                )
        }
    }
    let md_v = gpui::ScrollHandle::new();
    let md_v_clone = md_v.clone();
    let long_code = format!("```rust\nlet x = \"{}\";\n```\n", "abcdefghij".repeat(20));
    let (_md_host, mdcx) = cx.add_window_view(move |_, cx| MdCodeHost {
        v: md_v_clone,
        tv: cx.new(|cx| gpui_component::text::TextViewState::markdown(&long_code, cx)),
    });
    mdcx.update(|w, cx| w.draw(cx).clear(cx));
    wheel(
        mdcx,
        gpui::point(gpui::px(120.0), gpui::px(40.0)),
        0.0,
        -48.0,
        gpui::Modifiers::none(),
    );
    assert!(
        f32::from(md_v.offset().y) < -10.0,
        "W2: vertical wheel over assistant Markdown code block must scroll enclosing transcript"
    );

    // D1(e): narrow frameless DiagramCanvas renders centered without hscroll; wide 8-participant
    // sequence diagram renders at natural width inside axis-locked hscroll with no hint text, and
    // vertical wheel over the wide diagram scrolls the enclosing transcript rather than panning X.
    struct DiagramLayoutHost {
        v: gpui::ScrollHandle,
        state: gpui::Entity<sage_gpui::state::WorkbenchState>,
    }
    impl gpui::Render for DiagramLayoutHost {
        fn render(
            &mut self,
            _window: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{
                InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
                Styled as _, div, px,
            };
            let palette = sage_gpui::theme::SagePalette::dark();
            let narrow = "flowchart LR\n  A[Start] --> B[End]";
            let wide = "sequenceDiagram\n  participant A\n  participant B\n  participant C\n  participant D\n  participant E\n  participant F\n  participant G\n  participant H\n  A->>B: alpha\n  B->>C: beta\n  C->>D: gamma\n  D->>E: delta\n  E->>F: epsilon\n  F->>G: zeta\n  G->>H: eta\n  H-->>A: done";
            div()
                .id("d1-outer")
                .w(px(560.0))
                .h(px(420.0))
                .overflow_y_scroll()
                .track_scroll(&self.v)
                .child(
                    div()
                        .w_full()
                        .h(px(1400.0))
                        .child(sage_gpui::mermaid::render_mermaid_card(
                            "d1-narrow",
                            narrow,
                            self.state.clone(),
                            &palette,
                        ))
                        .child(sage_gpui::mermaid::render_mermaid_card(
                            "d1-wide",
                            wide,
                            self.state.clone(),
                            &palette,
                        )),
                )
        }
    }
    let d1_v = gpui::ScrollHandle::new();
    let d1_v_clone = d1_v.clone();
    let d1_state = state.clone();
    let (_d1_host, d1cx) = cx.add_window_view(move |_, _| DiagramLayoutHost {
        v: d1_v_clone,
        state: d1_state,
    });
    for _ in 0..8 {
        d1cx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        d1cx.run_until_parked();
        if d1cx.debug_bounds("d1-narrow-diag-img").is_some()
            && d1cx.debug_bounds("d1-wide-diag-img").is_some()
        {
            break;
        }
    }
    let narrow_wrap = d1cx
        .debug_bounds("d1-narrow-diag-centered")
        .expect("D1: narrow diagram must render centered");
    let narrow_img = d1cx
        .debug_bounds("d1-narrow-diag-img")
        .expect("D1: narrow diagram image");
    assert!(
        d1cx.debug_bounds("d1-narrow-diag-wide-hscroll").is_none(),
        "D1: narrow diagram must not wrap in horizontal scroll"
    );
    let left_pad = f32::from(narrow_img.origin.x) - f32::from(narrow_wrap.origin.x);
    let right_pad = f32::from(narrow_wrap.right()) - f32::from(narrow_img.right());
    assert!(
        (left_pad - right_pad).abs() <= 2.0,
        "D1: narrow diagram must be centered (left={left_pad}, right={right_pad})"
    );
    let wide_hscroll = d1cx
        .debug_bounds("d1-wide-diag-wide-hscroll")
        .expect("D1: wide 8-participant diagram must use axis-locked hscroll");
    let wide_img = d1cx
        .debug_bounds("d1-wide-diag-img")
        .expect("D1: wide diagram image");
    assert!(
        f32::from(wide_img.size.width) > 560.0,
        "D1: wide diagram must stay at natural width > column width, got {}",
        f32::from(wide_img.size.width)
    );
    assert!(
        d1cx.debug_bounds("d1-wide-scroll-hint").is_none(),
        "D1: no scroll hint text element"
    );
    let wide_x0 = f32::from(wide_img.origin.x);
    let wide_pt = gpui::point(
        wide_hscroll.origin.x + gpui::px(80.0),
        (wide_hscroll.origin.y + gpui::px(40.0)).min(gpui::px(400.0)),
    );
    wheel(d1cx, wide_pt, 0.0, -64.0, gpui::Modifiers::none());
    let wide_x1 = f32::from(d1cx.debug_bounds("d1-wide-diag-img").unwrap().origin.x);
    assert!(
        (wide_x1 - wide_x0).abs() < 0.5 && f32::from(d1_v.offset().y) < -10.0,
        "D1: vertical wheel over wide diagram must scroll transcript without horizontal pan (x0={wide_x0}, x1={wide_x1}, vy={:?})",
        d1_v.offset().y
    );
    // W2: Image viewer passes real fitted `effective_scale` so zooming from Fit steps from ~34%
    // (~59% -> ~944px) instead of jumping from a false 100% label to 125% (2000px).
    struct MediaHost {
        state: gpui::Entity<sage_gpui::state::WorkbenchState>,
        png: Vec<u8>,
    }
    impl gpui::Render for MediaHost {
        fn render(
            &mut self,
            _window: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _, div, px};
            let palette = sage_gpui::theme::SagePalette::dark();
            div()
                .w(px(560.0))
                .h(px(440.0))
                .child(sage_gpui::mermaid::viewers::render_image_viewer(
                    "w2-media",
                    "wide.png",
                    Some(&self.png),
                    None,
                    Some("image/png"),
                    Some((1600, 800)),
                    self.state.clone(),
                    &palette,
                ))
        }
    }
    let m_png = encode_bgra_png(2, 2, &[0xFFu8; 16]).expect("w2 png");
    let m_state = state.clone();
    let (_m_host, mcx) = cx.add_window_view(move |_, _| MediaHost {
        state: m_state,
        png: m_png,
    });
    for _ in 0..3 {
        mcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let zin = mcx
        .debug_bounds("w2-media-zin")
        .expect("W2: image viewer zoom-in pill");
    mcx.simulate_click(zin.center(), gpui::Modifiers::none());
    mcx.update(|w, cx| w.draw(cx).clear(cx));
    let zoomed_img = mcx
        .debug_bounds("w2-media-img")
        .expect("W2: zoomed image bounds");
    assert!(
        f32::from(zoomed_img.size.width) > 600.0 && f32::from(zoomed_img.size.width) < 1200.0,
        "W2: zoom-in from Fit must step from real effective_scale (~34% -> ~59%), got width={}",
        f32::from(zoomed_img.size.width)
    );

    // X4: Lightbox decoded image (render_image: None) uses real PNG dimensions (1600x900) rather
    // than a fake 820x480 fallback, so Fit computes real <100% scale and exact 16:9 aspect ratio.
    let big_png = encode_bgra_png(1600, 900, &vec![0xFFu8; 1600 * 900 * 4]).expect("1600x900 png");
    let dec_img = std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, big_png));
    state.update(cx, |s, cx| {
        s.open_lightbox(
            vec![sage_gpui::state::LightboxImageItem {
                label: "shot-1600x900.png".into(),
                caption: "X4 decoded".into(),
                data_url: None,
                resource: None,
                decoded: Some(dec_img),
                render_image: None,
                diagram_source: None,
                text_overlay: None,
                hit_index: None,
            }],
            0,
            cx,
        );
    });
    let lb_state = state.clone();
    let (_lb_host, lbcx) =
        cx.add_window_view(move |w, cx| sage_gpui::shell::WorkbenchView::new(lb_state, w, cx));
    for _ in 0..3 {
        lbcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let lb_fit = lbcx
        .debug_bounds("lb-stage-img")
        .expect("X4: decoded 1600x900 image must render inside Lightbox stage");
    let fit_w = f32::from(lb_fit.size.width);
    let fit_h = f32::from(lb_fit.size.height);
    assert!(
        ((fit_w / fit_h) - (1600.0 / 900.0)).abs() < 0.03,
        "X4: decoded image must preserve true 1600x900 aspect ratio (not 820x480), got {fit_w}x{fit_h}"
    );
    lbcx.simulate_event(gpui::ScrollEvent {
        position: lb_fit.center(),
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 2.0)),
        modifiers: gpui::Modifiers::control(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    lbcx.update(|w, cx| w.draw(cx).clear(cx));
    let lb_zoomed = lbcx
        .debug_bounds("lb-stage-img")
        .expect("X4: zoomed decoded image bounds");
    assert!(
        f32::from(lb_zoomed.size.width) > fit_w + 10.0,
        "X4: zoom-in from real Fit scale must grow image width beyond {fit_w}, got {}",
        f32::from(lb_zoomed.size.width)
    );
    let _ = std::fs::remove_dir_all(&root);
}
