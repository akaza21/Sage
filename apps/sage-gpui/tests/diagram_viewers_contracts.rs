use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, Modifiers, ParentElement as _,
    Pixels, Render, ScrollDelta, ScrollEvent, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, TestAppContext, VisualTestContext, Window, div, point, px,
};
use sage_gpui::browser::{
    ArtifactSandboxConfig, BrowserPane, BrowserPaneMode, sandbox_fetch_command,
};
use sage_gpui::mermaid::export::ensure_save_extension;
use sage_gpui::mermaid::highlight::{HScrollHeight, ScrollbarMode, axis_locked_hscroll_box};
use sage_gpui::mermaid::viewers::{
    ARTIFACT_TOKEN_HEADER, CsvSort, EphemeralHtmlServer, SortDirection, build_csv_chart_series,
    compute_numeric_stats, detect_csv_chart_defaults, inject_sandbox_csp_with_theme, parse_csv,
    serialize_csv_as_json, sort_and_filter_rows, validate_safe_media_url,
};
use sage_gpui::mermaid::{
    DiagramCache, DiagramEntryState, DiagramId, DiagramRasterSpec, MarkdownSegment, ViewportKey,
    ViewportRasterSpec, compute_viewport_raster_plan, is_supported_mermaid_header,
    make_diagram_cache_key, rasterize_diagram_for_inline, rasterize_diagram_for_viewport,
    render_mermaid, render_svg_diagram, sanitize_svg, split_mermaid_blocks,
};
use sage_gpui::native_dialog::acquire_native_dialog_guard;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::{WorkbenchView, handle_window_blur, register_keybindings};
use sage_gpui::state::{LightboxHiResDiagram, LightboxImageItem, WorkbenchState};
use sage_test_support::TestTempDir;
use serde_json::json;

#[test]
fn a_drawing_runs_no_script_and_opens_no_local_file() {
    for drawing in [
        "<svg><script>alert(1)</script></svg>",
        "<svg onload=\"alert(1)\"><rect width=\"10\" height=\"10\"/></svg>",
        "<svg><rect onclick='steal()' width=\"10\" height=\"10\"/></svg>",
        "<svg><foreignObject><div>x</div></foreignObject></svg>",
        "<svg><a href=\"javascript:alert(1)\"><rect/></a></svg>",
        "<svg><image href=\"file:///etc/passwd\"/></svg>",
        r#"<svg><rect data-path="\\evil-host\share\secret.txt"/></svg>"#,
    ] {
        assert!(sanitize_svg(drawing).is_err(), "{drawing}");
        assert!(render_svg_diagram(drawing).is_err(), "{drawing}");
    }
    let link = "flowchart TD\nA-->B\nclick A \"file:///etc/passwd\"";
    assert!(render_mermaid(link, true).is_err());
    assert!(validate_safe_media_url("https://example.com/demo.mp4").is_ok());
    assert!(validate_safe_media_url("file:///tmp/demo.mp4").is_err());
}

#[test]
fn a_diagram_leaves_the_text_before_it_in_one_piece() {
    let text = "## One\n\n```rust\none();\n```\n\n```rust\ntwo();\n```\n\n## Two\n\nWords\n\n";
    let answer = format!("{text}```mermaid\nflowchart LR\nA --> B\n```\n");
    assert_eq!(
        split_mermaid_blocks(&answer)[0],
        MarkdownSegment::Prose(text.into())
    );
}

#[test]
fn only_real_diagrams_are_drawn() {
    for text in [
        "+------+     +------+\n| Auth | --> | API  |\n+------+     +------+",
        "graph: latency over time",
        "graph of request flow",
    ] {
        assert!(!is_supported_mermaid_header(text), "{text}");
    }
    let answer = "Intro\n<svg><rect/></svg>\n```html\n<svg><rect/></svg>\n```\n```mermaid\nflowchart LR\nA --> B\n```\n";
    assert_eq!(
        split_mermaid_blocks(answer),
        [
            MarkdownSegment::Prose("Intro\n".into()),
            MarkdownSegment::Svg("<svg><rect/></svg>".into()),
            MarkdownSegment::Prose("```html\n<svg><rect/></svg>\n```\n".into()),
            MarkdownSegment::Mermaid("flowchart LR\nA --> B\n".into()),
        ]
    );
    let name = |typed: &str| ensure_save_extension(PathBuf::from(typed), "svg");
    assert_eq!(name("flowchart"), PathBuf::from("flowchart.svg"));
    assert_eq!(name("flowchart.svg"), PathBuf::from("flowchart.svg"));
}

#[test]
fn a_table_file_keeps_quoted_cells_and_sorts_numbers_as_numbers() {
    let table = parse_csv(
        "Name,Score\r\n\"Alice, A.\",100\r\nBob,\"25\"\r\n\"a \"\"quote\"\"\nline2\",9\r\n",
        None,
    );
    assert_eq!(table.rows[0], ["Alice, A.", "100"]);
    assert_eq!(table.rows[2], ["a \"quote\"\nline2", "9"]);
    let sort = |dir| sort_and_filter_rows(&table, "", Some(CsvSort { col: 1, dir }));
    assert_eq!(sort(SortDirection::Asc), [2, 1, 0]);
    assert_eq!(sort(SortDirection::Desc), [0, 1, 2]);
    assert_eq!(sort_and_filter_rows(&table, "alice", None), [0]);
    let mixed: String = (0..60)
        .map(|n| format!("{n},{}\n", ["", &format!("{n}a"), &n.to_string()][n % 3]))
        .collect();
    let mixed = parse_csv(&format!("n,mixed\n{mixed}"), None);
    let mixed = |dir| sort_and_filter_rows(&mixed, "", Some(CsvSort { col: 1, dir }));
    let kinds = |rows: Vec<usize>| rows.chunks(20).map(|part| part[0] % 3).collect::<Vec<_>>();
    assert_eq!(
        kinds(mixed(SortDirection::Asc)),
        [0, 2, 1],
        "empty, numbers, text"
    );
    assert_eq!(
        kinds(mixed(SortDirection::Desc)),
        [1, 2, 0],
        "empty cells last"
    );
    let tabs = parse_csv("k\tv\nalpha\t1\n", None);
    assert_eq!(tabs.rows[0], ["alpha", "1"]);

    let saas = parse_csv(
        "quarter,ending_arr,customers\nQ1,1680000,1200\nQ2,1920000,1370\nQ3,2160000,1530\nQ4,2640000,1800\n",
        None,
    );
    let all_rows: Vec<usize> = (0..saas.rows.len()).collect();
    assert_eq!(detect_csv_chart_defaults(&saas, &all_rows), (0, vec![1, 2]));
    let stats = compute_numeric_stats(&saas, &all_rows);
    assert_eq!(stats.len(), 2);
    assert_eq!(
        (
            stats[0].name.as_str(),
            stats[0].min,
            stats[0].max,
            stats[0].sum
        ),
        ("ending_arr", 1_680_000.0, 2_640_000.0, 8_400_000.0)
    );
    let exported: serde_json::Value =
        serde_json::from_slice(&serialize_csv_as_json(&saas, &all_rows)).unwrap();
    assert_eq!(exported.as_array().unwrap().len(), 4);
    assert_eq!(exported[3]["quarter"], "Q4");

    let repeated = parse_csv("region,val\nNA,100\nNA,40\nEU,70\nNA,-20\nAPAC,\n", None);
    let rep_rows: Vec<usize> = (0..repeated.rows.len()).collect();
    let chart = build_csv_chart_series(&repeated, &rep_rows, 0, &[1]);
    let pts: Vec<(&str, f64)> = chart.series[0]
        .data
        .iter()
        .map(|pt| (pt.label.as_str(), pt.value))
        .collect();
    assert_eq!(pts, [("NA", 120.0), ("EU", 70.0)]);
    assert!(chart.truncation_note().is_none());

    let mut long_csv = String::from("k,v\n");
    for i in 0..205 {
        long_csv.push_str(&format!("R{i},{i}\n"));
    }
    let long_tbl = parse_csv(&long_csv, None);
    let long_rows: Vec<usize> = (0..long_tbl.rows.len()).collect();
    let long_chart = build_csv_chart_series(&long_tbl, &long_rows, 0, &[1]);
    assert_eq!(
        long_chart.truncation_note().as_deref(),
        Some("First 200 of 205 rows")
    );

    let tricky = parse_csv(
        "zip,tag,id,price,score,score\n00123,5m,123456789012345678901,1.50,42,2.75\n",
        None,
    );
    let tricky_json: serde_json::Value =
        serde_json::from_slice(&serialize_csv_as_json(&tricky, &[0])).unwrap();
    assert_eq!(tricky_json[0]["zip"], json!("00123"));
    assert_eq!(tricky_json[0]["tag"], json!("5m"));
    assert_eq!(tricky_json[0]["id"], json!("123456789012345678901"));
    assert_eq!(tricky_json[0]["price"], json!("1.50"));
    assert_eq!(tricky_json[0]["score"], json!(42));
    assert_eq!(tricky_json[0]["score_2"], json!(2.75));

    let accounting = parse_csv(
        "item,duration,refund\na,5m,-$40.00\nb,12m,(300)\nc,30m,100\nd,8m,n/a\n",
        None,
    );
    let acc_rows: Vec<usize> = (0..accounting.rows.len()).collect();
    let acc_stats = compute_numeric_stats(&accounting, &acc_rows);
    assert_eq!(acc_stats.len(), 1);
    assert_eq!(
        (
            acc_stats[0].name.as_str(),
            acc_stats[0].sum,
            acc_stats[0].skipped
        ),
        ("refund", -240.0, 1)
    );
    let acc_sorted = sort_and_filter_rows(
        &accounting,
        "",
        Some(CsvSort {
            col: 2,
            dir: SortDirection::Asc,
        }),
    );
    assert_eq!(acc_sorted[..3], [1, 0, 2]);
    let sparse_csv = parse_csv("month,a,b\nJan,,10\nFeb,20,30\nMar,40,50\n", None);
    let sparse_chart = build_csv_chart_series(&sparse_csv, &[0, 1, 2], 0, &[1, 2]);
    assert_eq!(sparse_chart.labels, ["Jan", "Feb", "Mar"]);
    let sparse_refs: Vec<_> = sparse_chart.series.iter().collect();
    assert_eq!(
        sage_gpui::widgets::align_series_rows_ordered(&sparse_refs, &sparse_chart.labels),
        vec![
            ("Jan".into(), vec![None, Some(10.0)]),
            ("Feb".into(), vec![Some(20.0), Some(30.0)]),
            ("Mar".into(), vec![Some(40.0), Some(50.0)]),
        ]
    );

    let hit = render_mermaid(
        "flowchart LR\nFilterNode[認証] -->|再試行| CalcNode[処理]\nCalcNode -->|再試行| FilterNode",
        true,
    )
    .unwrap()
    .hit_index
    .expect("flowchart must build hit index");
    assert!(hit.boxes.iter().any(|b| b.node_id == "FilterNode"));
    let retries: Vec<&str> = hit
        .boxes
        .iter()
        .filter(|b| b.title == "再試行")
        .map(|b| b.node_id.as_str())
        .collect();
    assert_eq!(retries, ["再試行", "再試行-2"]);
}

fn send(address: &str, request: &str, headers: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    let request = format!("{request} HTTP/1.1\r\nHost: {address}\r\n{headers}\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    answer
}

#[gpui::test]
fn an_html_preview_serves_only_its_own_page_and_leaves_to_no_other(cx: &mut TestAppContext) {
    let page = inject_sandbox_csp_with_theme(
        "<html><head lang='en'><meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\"></head><body><object data='x'></object></body></html>",
        true,
    );
    let lower = page.to_ascii_lowercase();
    assert!(!lower.contains("http-equiv=\"refresh\"") && !lower.contains("<object"));

    let server = EphemeralHtmlServer::start(page).unwrap();
    let url = url::Url::parse(&server.url).unwrap();
    let address = format!("127.0.0.1:{}", url.port().unwrap());
    let path = url.path();
    let token = format!("{ARTIFACT_TOKEN_HEADER}: {}\r\n", server.auth_token);
    let served = send(&address, &format!("GET {path}"), &token);
    assert!(served.starts_with("HTTP/1.1 200"), "{served}");
    assert!(served.contains("sandbox allow-scripts;"));
    assert!(served.contains("Cross-Origin-Resource-Policy: same-origin"));
    let from_other_site = format!("{token}Sec-Fetch-Site: cross-site\r\n");
    for (case, request, headers, status) in [
        ("method", format!("POST {path}"), &token, "HTTP/1.1 405"),
        (
            "no token",
            format!("GET {path}"),
            &String::new(),
            "HTTP/1.1 403",
        ),
        (
            "other site",
            format!("GET {path}"),
            &from_other_site,
            "HTTP/1.1 403",
        ),
        (
            "guessed path",
            "GET /preview.html".into(),
            &token,
            "HTTP/1.1 404",
        ),
    ] {
        let answer = send(&address, &request, headers);
        assert!(answer.starts_with(status), "{case}: {answer}");
    }

    let outside = TcpListener::bind("127.0.0.1:0").unwrap();
    outside.set_nonblocking(true).unwrap();
    let port = outside.local_addr().unwrap().port();
    let config = ArtifactSandboxConfig {
        allowed_url: server.url.clone(),
        auth_token: server.auth_token.clone(),
    };
    let mode = BrowserPaneMode::ArtifactSandbox(config.clone());
    let decide = |method, url: &str| {
        let request = json!({ "requestId": "r1", "request": { "url": url, "method": method } });
        let event = json!({ "method": "Fetch.requestPaused", "params": request });
        sandbox_fetch_command(&config, &event).unwrap().0
    };
    assert!(mode.allows_navigation_to(&server.url));
    assert_eq!(decide("GET", &server.url), "Fetch.continueRequest");
    assert_eq!(decide("POST", &server.url), "Fetch.failRequest");
    for url in [
        "http://192.0.2.1:3478/turn".to_owned(),
        format!("http://127.0.0.1:{port}/"),
        format!("http://[::1]:{port}/"),
        "https://evil.example/".to_owned(),
    ] {
        assert!(!mode.allows_navigation_to(&url), "{url}");
        assert_eq!(decide("GET", &url), "Fetch.failRequest", "{url}");
    }

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-html-preview");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let (pane, vcx) = cx.add_window_view(|window, cx| {
        let (url, token) = (server.url.clone(), server.auth_token.clone());
        BrowserPane::new_artifact_sandbox(state.clone(), url, token, window, cx)
    });
    pane.update_in(vcx, |pane, window, cx| {
        pane.load_url(format!("http://127.0.0.1:{port}/"), window, cx);
    });
    vcx.run_until_parked();
    assert!(state.read_with(vcx, |state, _| {
        let blocked = "Navigation blocked in sandboxed preview";
        state.toasts.iter().any(|t| t.message.contains(blocked))
    }));
    assert!(outside.accept().is_err(), "the preview reached a server");
}

#[gpui::test]
fn diagrams_share_one_memory_budget_without_an_error_or_a_loop(cx: &mut TestAppContext) {
    let renderer = cx.update(|cx| cx.svg_renderer());
    let spec = DiagramRasterSpec { scale_factor: 1.5 };
    let source = |n: usize| format!("flowchart LR\nA{n}[Request] --> B{n}[Router] --> C{n}[Store]");
    let sources = [0, 1, 2].map(source);
    let drawn = sources
        .each_ref()
        .map(|source| rasterize_diagram_for_inline(source, false, true, spec, &renderer).unwrap());
    let diagram = |n: usize| {
        let mut diagram = drawn[n].clone();
        diagram.render_image = Arc::new(gpui::RenderImage::new(Vec::new()));
        diagram
    };
    let keys = sources
        .each_ref()
        .map(|source| make_diagram_cache_key(source, true, false, 1.5));
    let budget = drawn[0].byte_size + drawn[1].byte_size + 64;
    let is_ready = |state: &DiagramEntryState| matches!(state, DiagramEntryState::Ready(Ok(_)));

    let mut cache = DiagramCache::with_budget(budget);
    for n in [0, 1] {
        assert!(cache.lookup_or_pend(keys[n]).2);
        cache.finish(keys[n], Ok(diagram(n)));
        assert!(is_ready(&cache.lookup_or_pend(keys[n]).1));
    }
    assert!(cache.lookup_or_pend(keys[2]).2);
    let refused = cache.finish(keys[2], Ok(diagram(2)));
    assert_eq!(refused.len(), 1);
    let state = cache.lookup_or_pend(keys[2]).1;
    assert!(!matches!(state, DiagramEntryState::Ready(_)), "an error");
    cache.advance_frame();
    assert!(cache.lookup_or_pend(keys[2]).2, "drawn once there is room");
    cache.finish(keys[2], Ok(diagram(2)));
    assert!(is_ready(&cache.lookup_or_pend(keys[2]).1));
    assert!(cache.total_bytes() <= budget);

    let mut cache = DiagramCache::with_budget(budget - 65);
    for n in [0, 1] {
        cache.lookup_or_pend(keys[n]);
        cache.finish(keys[n], Ok(diagram(n)));
    }
    cache.advance_frame();
    assert!(is_ready(&cache.lookup_or_pend(keys[0]).1));
    let (_, second, draws_again, _) = cache.lookup_or_pend(keys[1]);
    assert!(matches!(second, DiagramEntryState::Deferred));
    assert!(!draws_again, "two visible diagrams push each other out");

    let zoomed = make_diagram_cache_key(&sources[0], true, false, 2.);
    for draws in [true, false] {
        let (_, state, spawns, _) = cache.lookup_or_pend(zoomed);
        assert_eq!(spawns, draws);
        assert!(is_ready(&state), "the old picture stays until the new one");
    }
}

#[gpui::test]
fn the_picture_view_closes_step_by_step_and_frees_its_picture(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    cx.update(register_keybindings);
    let folder = TestTempDir::new("sage-picture-view");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let source = "flowchart LR\nA[Request] --> B[Router]";
    let renderer = cx.update(|cx| cx.svg_renderer());
    let spec = ViewportRasterSpec::default_fit(2.);
    let draw_picture =
        || rasterize_diagram_for_viewport(source, false, true, spec, &renderer).unwrap();
    let small = draw_picture().render_image;
    let open = |cx: &mut TestAppContext| {
        let diagram = draw_picture();
        let weak = Arc::downgrade(&diagram.render_image);
        let plan = compute_viewport_raster_plan(diagram.width, diagram.height, spec);
        let id = DiagramId::of(source, false, true);
        let item = LightboxImageItem {
            label: "Flowchart".into(),
            caption: String::new(),
            data_url: None,
            resource: None,
            decoded: None,
            render_image: Some(small.clone()),
            diagram_source: Some((source.into(), false)),
            text_overlay: None,
            hit_index: None,
        };
        let sharp = LightboxHiResDiagram {
            key: (0, id, ViewportKey::of(spec, plan)),
            diagram,
        };
        state.update(cx, |state, cx| {
            state.open_lightbox(vec![item], 0, cx);
            state.set_lightbox_hi_res(sharp, cx);
        });
        weak
    };
    let picture = open(cx);
    let shown_state = state.clone();
    let (_, vcx) =
        cx.add_window_view(move |window, cx| WorkbenchView::new(shown_state, window, cx));
    let is_open = |vcx: &VisualTestContext| state.read_with(vcx, |s, _| s.lightbox.is_some());
    let draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };
    draw(vcx);
    draw(vcx);
    let fitted = vcx.debug_bounds("lb-stage-img").unwrap();
    vcx.simulate_event(ScrollEvent {
        position: fitted.center(),
        delta: ScrollDelta::Lines(point(0., 2.)),
        modifiers: Modifiers::control(),
        ..Default::default()
    });
    draw(vcx);
    let zoomed = vcx.debug_bounds("lb-stage-img").unwrap();
    assert!(zoomed.size.width > fitted.size.width);

    let dialog = acquire_native_dialog_guard();
    vcx.update(|_, cx| handle_window_blur(&state, cx));
    assert!(is_open(vcx), "the save dialog closed it");
    drop(dialog);
    let more = vcx.debug_bounds("lb-more").unwrap().center();
    vcx.simulate_click(more, Modifiers::none());
    draw(vcx);
    assert!(vcx.debug_bounds("lb-more-menu").is_some());
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    assert!(vcx.debug_bounds("lb-more-menu").is_none() && is_open(vcx));
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!is_open(vcx) && picture.upgrade().is_none());

    open(vcx);
    draw(vcx);
    vcx.update(|_, cx| handle_window_blur(&state, cx));
    assert!(!is_open(vcx), "another window came to the front");
}

#[gpui::test]
fn a_zoomed_drawing_is_saved_whole(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-saved-drawing");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let source = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4000 1000"><rect width="4000" height="1000" fill="#f00"/></svg>"##;
    let item = LightboxImageItem {
        label: "Strip".into(),
        caption: String::new(),
        data_url: None,
        resource: None,
        decoded: None,
        render_image: None,
        diagram_source: Some((source.into(), true)),
        text_overlay: None,
        hit_index: None,
    };
    state.update(cx, |state, cx| state.open_lightbox(vec![item], 0, cx));
    let shown_state = state.clone();
    let (_, vcx) =
        cx.add_window_view(move |window, cx| WorkbenchView::new(shown_state, window, cx));
    let draw = |vcx: &mut VisualTestContext| {
        for _ in 0..3 {
            vcx.update(|window, cx| window.draw(cx).clear(cx));
            vcx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            vcx.run_until_parked();
        }
    };
    draw(vcx);
    let picture = vcx.debug_bounds("lb-stage-img").unwrap();
    for _ in 0..8 {
        vcx.simulate_event(ScrollEvent {
            position: picture.center(),
            delta: ScrollDelta::Lines(point(0., 4.)),
            modifiers: Modifiers::control(),
            ..Default::default()
        });
        draw(vcx);
    }
    let crop = state.read_with(vcx, |state, _| {
        let shown = state.lightbox.as_ref().unwrap().hi_res_diagram.as_ref();
        shown.unwrap().diagram.crop
    });
    assert!(crop.is_some(), "the drawing still fits the view");

    let more = vcx.debug_bounds("lb-more").unwrap().center();
    vcx.simulate_click(more, Modifiers::none());
    draw(vcx);
    let download = vcx.debug_bounds("lb-m-download").unwrap();
    let words = point(download.left() + px(30.), download.center().y);
    vcx.simulate_click(words, Modifiers::none());
    let saved = folder.join("strip.png");
    vcx.simulate_new_path_selection(|_| Some(saved.clone()));
    vcx.run_until_parked();
    let png = std::fs::read(saved).unwrap();
    let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    assert_eq!(side(16), 4 * side(20), "only a part was saved");
}

#[gpui::test]
fn a_late_picture_never_replaces_the_next_one(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let folder = TestTempDir::new("sage-late-picture");
    let state =
        cx.new(|_| WorkbenchState::new(BackendRuntime::open_in(folder.to_owned()).unwrap()));
    let source = "flowchart LR\nA[Request] --> B[Router]";
    let item = LightboxImageItem {
        label: "Flowchart".into(),
        caption: String::new(),
        data_url: None,
        resource: None,
        decoded: None,
        render_image: None,
        diagram_source: Some((source.into(), false)),
        text_overlay: None,
        hit_index: None,
    };
    let spec = ViewportRasterSpec::default_fit(1.);
    let plan = compute_viewport_raster_plan(400., 100., spec);
    let first = (
        0,
        DiagramId::of(source, false, true),
        ViewportKey::of(spec, plan),
    );
    for (steps_before_the_next, by_thumbnail) in (0..16).map(|n| (n / 2, n % 2 == 1)) {
        state.update(cx, |state, cx| {
            state.open_lightbox(vec![item.clone(), item.clone()], 0, cx);
            state.request_lightbox_hi_res(first, spec, false, cx);
        });
        for _ in 0..steps_before_the_next {
            cx.background_executor.tick();
        }
        state.update(cx, |state, cx| match by_thumbnail {
            true => state.show_lightbox_image(1, cx),
            false => state.step_lightbox(1, cx),
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _| {
            let shown = &state.lightbox.as_ref().unwrap().hi_res_diagram;
            assert!(shown.is_none(), "after {steps_before_the_next} steps");
        });
    }
}

struct WideCodeInTranscript(ScrollHandle);

impl Render for WideCodeInTranscript {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let wide = div()
            .debug_selector(|| "wide-code".into())
            .w(px(1200.))
            .h(px(120.));
        let code = axis_locked_hscroll_box(
            "code",
            HScrollHeight::Fixed(140.),
            None,
            0.,
            Some(ScrollbarMode::Hover),
            wide.into_any_element(),
        );
        div()
            .id("transcript")
            .w(px(400.))
            .h(px(300.))
            .overflow_y_scroll()
            .track_scroll(&self.0)
            .child(div().w_full().h(px(900.)).child(code))
    }
}

#[gpui::test]
fn the_wheel_over_wide_code_scrolls_the_chat(cx: &mut TestAppContext) {
    let transcript = ScrollHandle::new();
    let handle = transcript.clone();
    let (_, vcx) = cx.add_window_view(move |_, _| WideCodeInTranscript(handle));
    let mut scroll = |x: f32, y: f32, modifiers| -> (Pixels, Pixels) {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let code = vcx.debug_bounds("wide-code").unwrap();
        vcx.simulate_event(ScrollEvent {
            position: point(px(120.), code.bottom() - px(10.)),
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            modifiers,
            ..Default::default()
        });
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let code = vcx.debug_bounds("wide-code").unwrap();
        (code.left(), transcript.offset().y)
    };
    let (left, _) = scroll(0., 0., Modifiers::none());
    let (code, chat) = scroll(0., -20., Modifiers::none());
    assert!(code == left && chat < px(-10.), "{code:?} {chat:?}");
    let (sideways, chat) = scroll(-80., 0., Modifiers::none());
    assert!(sideways < left - px(10.), "{sideways:?}");
    let (with_shift, still) = scroll(0., -80., Modifiers::shift());
    assert!(
        with_shift < sideways - px(10.) && still == chat,
        "{with_shift:?} {still:?}"
    );
}
