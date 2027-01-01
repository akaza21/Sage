use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use gpui::{
    AppContext as _, Context, Entity, Image, ImageFormat, ImageSource, IntoElement, Modifiers,
    MouseButton, MouseDownEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render,
    StyleRefinement, Styled as _, TestAppContext, VisualTestContext, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{RightPaneLens, WorkbenchState};
use sage_gpui_diagrams::mermaid::hit_index::HitBoxKind;
use sage_gpui_diagrams::mermaid::{
    CachedDiagram, DIAGRAM_NATURAL_FONT_PX, DiagramCanvasOptions, DiagramRasterSpec,
    MAX_CACHE_BYTES, MAX_LIGHTBOX_RASTER_PIXELS, MAX_NATIVE_TEXT_RUNS, ViewportRasterRequest,
    ViewportRasterSpec, clear_parsed_svg_cache, compute_viewport_raster_plan, diagram_cache_bytes,
    diagram_theme_hex, known_diagram_size, parsed_svg_cache_stats, prepare_export_svg,
    rasterize_diagram_for_export, rasterize_diagram_for_inline, rasterize_diagram_for_viewport,
    release_all_viewport_rasters, render_diagram_canvas_with_options,
    render_image_with_optional_overlay, render_mermaid, render_mermaid_card, render_mermaid_svg,
    render_svg_card, render_svg_diagram, should_use_native_text_overlay,
    split_shapes_and_text_runs, viewport_raster_for_stage, viewport_raster_pool_bytes,
};
use sage_test_support::TestTempDir;

static PICTURES: Mutex<()> = Mutex::new(());

/// The picture caches belong to the process, so tests that fill them run one at a time.
fn claim_pictures() -> MutexGuard<'static, ()> {
    let guard = PICTURES.lock().unwrap_or_else(PoisonError::into_inner);
    clear_parsed_svg_cache();
    guard
}

fn open_state(cx: &mut TestAppContext, folder: &TestTempDir) -> Entity<WorkbenchState> {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    cx.new(|_| WorkbenchState::new(runtime))
}

fn frames(vcx: &mut VisualTestContext, count: usize) {
    for _ in 0..count {
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            window.refresh();
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
}

fn zoomed(zoom: f32) -> ViewportRasterSpec {
    ViewportRasterSpec {
        stage_w: 800.,
        stage_h: 480.,
        fit_mode: false,
        zoom,
        ..ViewportRasterSpec::default_fit(1.)
    }
}

const EVERY_DIAGRAM: [(&str, &str); 23] = [
    ("flowchart", "flowchart TD\n  A[Start] -->|\"go\"| B[End]\n"),
    (
        "sequence",
        "sequenceDiagram\n  Alice->>Bob: Hello\n  Bob-->>Alice: Hi\n",
    ),
    (
        "class",
        "classDiagram\n  Animal <|-- Duck : inherits\n  class Duck { +quack() }\n",
    ),
    (
        "state",
        "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Active : start\n",
    ),
    ("er", "erDiagram\n  USER ||--o{ ORDER : places\n"),
    (
        "gantt",
        "gantt\n  title Plan\n  section Core\n  Build :a1, 2026-01-01, 3d\n",
    ),
    ("pie", "pie title Split\n  \"Rust\" : 70\n  \"SQL\" : 30\n"),
    (
        "git",
        "gitGraph\n  commit id: \"init\"\n  branch dev\n  commit id: \"feat\"\n",
    ),
    ("mindmap", "mindmap\n  root((Sage))\n    GPUI\n    ACP\n"),
    ("timeline", "timeline\n  title Releases\n  2026 : First\n"),
    (
        "journey",
        "journey\n  title Review\n  section Check\n    Open: 5: User\n",
    ),
    (
        "xychart",
        "xychart-beta\n  x-axis [a, b]\n  y-axis \"ms\" 0 --> 100\n  bar [40, 80]\n",
    ),
    (
        "quadrant",
        "quadrantChart\n  x-axis Low --> High\n  y-axis Low --> High\n  A: [0.3, 0.7]\n",
    ),
    ("sankey", "sankey-beta\n  A,B,10\n  B,C,6\n"),
    (
        "architecture",
        "architecture-beta\n  service api(server)[API]\n  service db(database)[DB]\n  api:R -- L:db\n",
    ),
    (
        "block",
        "block-beta\n  columns 2\n  a[\"UI\"] b[\"Store\"]\n",
    ),
    (
        "c4",
        "C4Context\n  Person(u, \"User\")\n  System(s, \"Sage\")\n  Rel(u, s, \"Uses\")\n",
    ),
    ("kanban", "kanban\n  todo[To Do]\n    t1[Fix]\n"),
    ("packet", "packet-beta\n  0-7: \"Ver\"\n  8-15: \"Flags\"\n"),
    (
        "radar",
        "radar-beta\n  axis a[\"Speed\"], b[\"Safety\"], c[\"UX\"]\n  curve s[\"Sage\"]{90, 95, 85}\n",
    ),
    (
        "treemap",
        "treemap-beta\n  \"Root\"\n    \"A\": 10\n    \"B\": 20\n",
    ),
    (
        "requirement",
        "requirementDiagram\n  requirement r1 {\n    id: 1\n    text: safe\n    risk: low\n    verifymethod: test\n  }\n  element e1 {\n    type: mod\n  }\n  e1 - satisfies -> r1\n",
    ),
    ("zenuml", "zenuml\n  Alice->Bob: Hello\n"),
];

#[gpui::test]
fn every_kind_of_diagram_is_drawn_and_exported(cx: &mut TestAppContext) {
    let _pictures = claim_pictures();
    let renderer = cx.update(|cx| cx.svg_renderer());
    let spec = DiagramRasterSpec { scale_factor: 1. };
    for (kind, source) in EVERY_DIAGRAM {
        let drawn = rasterize_diagram_for_inline(source, false, true, spec, &renderer);
        assert!(drawn.is_ok(), "{kind}: {:?}", drawn.err());
        let exported = prepare_export_svg(source, false, false);
        let exported = exported.unwrap_or_else(|error| panic!("{kind}: {error}"));
        let picture = Image::from_bytes(ImageFormat::Svg, exported);
        let picture = picture.to_image_data(renderer.clone());
        assert!(picture.is_ok(), "{kind}: {:?}", picture.err());
    }

    let quoted = "flowchart TD\nA <-->|\"actions and updates\"| B\nB -->|unmatched quote\"| C";
    let drawn = String::from_utf8(render_mermaid(quoted, true).unwrap().svg).unwrap();
    for label in ["actions and updates", "unmatched quote"] {
        assert!(drawn.contains(label), "{label}");
        assert!(!drawn.contains(&format!("{label}&quot;")), "{label}");
    }
}

#[gpui::test]
fn a_large_diagram_on_screen_is_saved_without_drawing_it_again(cx: &mut TestAppContext) {
    let _pictures = claim_pictures();
    let renderer = cx.update(|cx| cx.svg_renderer());
    let steps = (0..30).map(|step| format!("  S{step}[Step {step}] -->|next| S{}\n", step + 1));
    let source = format!("flowchart TD\n{}", steps.collect::<String>());
    let spec = DiagramRasterSpec { scale_factor: 1. };

    let started = Instant::now();
    rasterize_diagram_for_inline(&source, false, true, spec, &renderer).unwrap();
    let drawing = started.elapsed();
    let started = Instant::now();
    let saved = String::from_utf8(prepare_export_svg(&source, false, true).unwrap()).unwrap();
    let saving = started.elapsed();

    assert!(saved.len() > 32 * 1024 && saved.contains("Step 29"));
    assert!(saving * 4 < drawing, "{saving:?} after {drawing:?}");
    let from_outside = prepare_export_svg(&saved, true, true);
    assert!(
        from_outside
            .unwrap_err()
            .to_string()
            .contains("32 KiB input limit")
    );
}

#[test]
fn a_huge_drawing_is_cut_to_what_memory_allows() {
    let huge = render_svg_diagram("<svg width=\"32768\" height=\"16384\"></svg>").unwrap();
    assert_eq!((huge.width, huge.height), (16384., 8192.));
    let plan = compute_viewport_raster_plan(12000., 6000., zoomed(1.));
    assert!(plan.crop.is_some());
    assert!(plan.px_w as f32 * plan.px_h as f32 <= MAX_LIGHTBOX_RASTER_PIXELS + 4096.);
}

#[test]
fn text_is_drawn_apart_from_the_shapes_or_stays_in_them() {
    let (dark, light) = (diagram_theme_hex(true).text, diagram_theme_hex(false).text);
    let mut colors = Vec::new();
    for (source, is_dark, some_text_stays, label) in [
        (
            "flowchart LR\nA[\"Line 1<br/>A & B < C\"] -->|go| B[End]",
            true,
            false,
            "A & B < C",
        ),
        ("flowchart LR\nA[Start] --> B[End]", false, false, "Start"),
        (
            "sequenceDiagram\nparticipant U as User\nU->>U: Login",
            true,
            false,
            "Login",
        ),
        (
            "erDiagram\nCUSTOMER {\n  string id PK\n}",
            true,
            false,
            "PK",
        ),
        (
            "gitGraph\n  commit id:\"C0\"\n  branch feat\n  commit id:\"F1\"",
            true,
            true,
            "main",
        ),
        (
            "xychart-beta\n  title \"Sales\"\n  x-axis [Q1, Q2]\n  y-axis \"Revenue\" 0 --> 100\n  bar [40, 80]",
            true,
            true,
            "Sales",
        ),
    ] {
        let color = if is_dark { &dark } else { &light };
        let drawn = render_mermaid_svg(source, is_dark).unwrap();
        let split = split_shapes_and_text_runs(&drawn.svg, &drawn.text_boxes, color);
        let (shapes, overlay) = split.unwrap();
        let shapes = String::from_utf8(shapes).unwrap();
        assert_eq!(shapes.contains("<text"), some_text_stays, "{source}");
        let mut texts = overlay.runs.iter();
        assert!(texts.any(|run| run.text.contains(label)), "{label}");
        colors.push(overlay.runs[0].color);
    }
    assert_ne!(colors[0], colors[1], "dark and light");

    let hidden = "<svg viewBox=\"0 0 400 200\"><text x=\"9\" y=\"9\">  Two\n  words  </text>\
        <g display=\"none\"><text x=\"10\" y=\"10\">Hidden</text></g>\
        <symbol><text x=\"10\" y=\"20\">Symbol</text></symbol>\
        <text x=\"50\" y=\"90\" lengthAdjust=\"spacing\" textLength=\"80\">Fitted</text></svg>";
    let (shapes, overlay) = split_shapes_and_text_runs(hidden.as_bytes(), &[], &dark).unwrap();
    let shapes = String::from_utf8(shapes).unwrap();
    for text in ["Hidden", "Symbol", "Fitted"] {
        assert!(shapes.contains(text), "{text}");
    }
    assert_eq!(overlay.runs.len(), 1);
    assert_eq!(overlay.runs[0].text.as_ref(), "Two words");

    let runs = "<text x=\"10\" y=\"10\">R</text>".repeat(MAX_NATIVE_TEXT_RUNS + 1);
    let too_many = format!("<svg viewBox=\"0 0 100 100\">{runs}</svg>");
    assert!(split_shapes_and_text_runs(too_many.as_bytes(), &[], &dark).is_none());
}

#[test]
fn labels_that_lie_on_each_other_keep_their_text_size() {
    let source = "stateDiagram-v2\n  [*] --> New\n  New --> Closed: a rule blocks it, final\n  \
        New --> Done: ready now and allowed\n  New --> Waiting: ready later, or held\n  \
        Waiting --> Check: due time, slot frees, or resume\n  Check --> Done: still allowed\n  \
        Check --> Waiting: held again\n  Check --> Closed: opted out, left, repeated or expired\n  \
        Waiting --> Closed: a person handled it\n  Done --> [*]\n  Closed --> [*]\n";
    let drawn = render_mermaid_svg(source, true).unwrap();
    let text = diagram_theme_hex(true).text;
    let (_, overlay) = split_shapes_and_text_runs(&drawn.svg, &drawn.text_boxes, &text).unwrap();
    assert!(overlay.runs.iter().any(|run| run.text == "expired"));
    for run in overlay.runs {
        let room = run.max_width_svg.unwrap();
        let needed = run.text.len() as f32 * run.font_size * 0.5;
        assert!(room >= needed, "{}: {room} of {needed}", run.text);
    }
}

struct DiagramWithText(CachedDiagram);

impl Render for DiagramWithText {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let diagram = &self.0;
        render_image_with_optional_overlay(
            "diagram".into(),
            ImageSource::Render(diagram.render_image.clone()),
            (diagram.width, diagram.height),
            None,
            diagram.text_overlay.clone().map(|overlay| (overlay, false)),
        )
    }
}

#[gpui::test]
fn text_is_never_missing_on_screen_or_in_an_exported_picture(cx: &mut TestAppContext) {
    let _pictures = claim_pictures();
    let too_small = 5.99 / DIAGRAM_NATURAL_FONT_PX;
    let readable = 6. / DIAGRAM_NATURAL_FONT_PX;
    assert!(!should_use_native_text_overlay(false, too_small, 10));
    assert!(should_use_native_text_overlay(false, readable, 10));

    let renderer = cx.update(|cx| cx.svg_renderer());
    let source = "flowchart LR\nA[Gateway] -->|route| B[Worker]";
    let draw = |zoom| {
        rasterize_diagram_for_viewport(source, false, true, zoomed(zoom), &renderer).unwrap()
    };
    let (big, small) = (draw(0.6), draw(0.3));
    let (view, vcx) = cx.add_window_view(|_, _| DiagramWithText(big));
    frames(vcx, 1);
    assert!(vcx.debug_bounds("diagram-native-text").is_some());
    view.update(vcx, |view, _| view.0 = small);
    frames(vcx, 1);
    assert!(vcx.debug_bounds("diagram-native-text").is_none());

    let spec = DiagramRasterSpec { scale_factor: 1. };
    let shapes = rasterize_diagram_for_inline(source, false, true, spec, &renderer).unwrap();
    assert!(shapes.text_overlay.is_some());
    let exported = rasterize_diagram_for_export(source, false, true, 1., &renderer).unwrap();
    let exported = exported.as_bytes(0).unwrap().chunks_exact(4);
    let shapes = shapes.render_image.as_bytes(0).unwrap().chunks_exact(4);
    assert_eq!(exported.len(), shapes.len());
    let text_pixels = exported.zip(shapes).filter(|(a, b)| a != b).count();
    assert!(text_pixels >= 100, "{text_pixels}");
}

struct InlineDiagrams {
    state: Entity<WorkbenchState>,
    diagram: String,
    shows_diagram: bool,
}

impl Render for InlineDiagrams {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let state = || self.state.clone();
        div()
            .w(px(600.))
            .h(px(400.))
            .flex()
            .child(render_svg_card("first", &square(1), state(), &palette))
            .child(render_svg_card("second", &square(2), state(), &palette))
            .when(self.shows_diagram, |view| {
                let diagram = render_mermaid_card("third", &self.diagram, state(), &palette);
                view.child(diagram)
            })
    }
}

fn square(shade: usize) -> String {
    format!(
        "<svg width=\"900\" height=\"900\"><rect width=\"900\" height=\"900\" fill=\"#1{shade}5\"/></svg>"
    )
}

#[gpui::test]
fn the_artifact_pane_and_the_chat_share_one_picture_budget(cx: &mut TestAppContext) {
    let _pictures = claim_pictures();
    let folder = TestTempDir::new("sage-picture-budget");
    // The app remembers a workbench by its id, which other tests here use too.
    let _taken_id = cx.new(|_| ());
    let state = open_state(cx, &folder);
    let show = |cx: &mut TestAppContext, lens| {
        state.update(cx, |state, cx| {
            state.window_mode = WorkbenchWindowMode::Agent;
            state.right_pane_open = true;
            state.right_pane_lens = lens;
            cx.notify();
        });
        cx.run_until_parked();
    };
    show(cx, RightPaneLens::Artifacts);
    let request = |stage_id, src, spec: ViewportRasterSpec| ViewportRasterRequest {
        stage_id,
        canvas: state.entity_id(),
        src,
        raw: false,
        dark: true,
        spec,
        plan: compute_viewport_raster_plan(1200., 320., spec),
        discrete_click: true,
    };
    let ask = |cx: &mut gpui::App, stage, source, spec| {
        viewport_raster_for_stage(request(stage, source, spec), &state, |_| {}, cx)
    };
    let (first, second) = ("flowchart LR\nA --> B", "flowchart TD\nX --> Y");
    let small = zoomed(1.);
    assert!(
        cx.update(|cx| ask(cx, "rp-art-one", first, small))
            .is_none()
    );
    cx.run_until_parked();
    assert!(
        cx.update(|cx| ask(cx, "rp-art-one", first, small))
            .is_some()
    );
    assert!(
        cx.update(|cx| ask(cx, "rp-art-two", second, small))
            .is_none()
    );
    assert_eq!(viewport_raster_pool_bytes(), 0, "the other one is gone");
    cx.run_until_parked();
    assert!(viewport_raster_pool_bytes() > 0);
    show(cx, RightPaneLens::Changes);
    assert_eq!(viewport_raster_pool_bytes(), 0);
    assert_eq!(parsed_svg_cache_stats().0, 0);

    show(cx, RightPaneLens::Artifacts);
    cx.update(|cx| ask(cx, "rp-art-three", first, small));
    cx.update(release_all_viewport_rasters);
    cx.update(|cx| ask(cx, "rp-art-three", second, small));
    cx.run_until_parked();
    assert!(
        cx.update(|cx| ask(cx, "rp-art-three", second, small))
            .is_some()
    );
    cx.update(release_all_viewport_rasters);

    let diagram = "flowchart TD\nA[Gateway] --> B[Router]\nB --> C[Auth]\nB --> D[Cache]\nC --> E[Store]\nD --> E\nE --> F[Emit]\nF --> G[Render]";
    let shown_state = state.clone();
    let (chat, vcx) = cx.add_window_view(move |_, _| InlineDiagrams {
        state: shown_state,
        diagram: diagram.into(),
        shows_diagram: true,
    });
    let next_frame = |vcx: &mut VisualTestContext| {
        vcx.update(|window, cx| window.simulate_next_frame(cx));
    };
    for _ in 0..2 {
        next_frame(vcx);
        vcx.run_until_parked();
    }
    assert!(vcx.debug_bounds("third-diag-img").is_some());
    let in_chat = diagram_cache_bytes();
    chat.update(vcx, |chat, _| chat.shows_diagram = false);
    for _ in 0..3 {
        next_frame(vcx);
        vcx.run_until_parked();
    }
    let big = ViewportRasterSpec {
        stage_w: 1600.,
        stage_h: 1200.,
        ..zoomed(3.)
    };
    let plan = compute_viewport_raster_plan(400., 600., big);
    let needed = plan.px_w as usize * plan.px_h as usize * 4;
    assert!(in_chat + needed > MAX_CACHE_BYTES, "{in_chat} {needed}");
    let big_request = || ViewportRasterRequest {
        plan,
        ..request("rp-art-four", diagram, big)
    };
    for _ in 0..2 {
        vcx.update(|_, cx| viewport_raster_for_stage(big_request(), &state, |_| {}, cx));
        vcx.run_until_parked();
        assert_eq!(diagram_cache_bytes(), in_chat, "the chat lost a picture");
        assert!(in_chat + viewport_raster_pool_bytes() <= MAX_CACHE_BYTES);
    }
    chat.update(vcx, |chat, _| chat.shows_diagram = true);
    next_frame(vcx);
    assert!(vcx.debug_bounds("third-diag-img").is_some());
    vcx.update(|window, cx| {
        release_all_viewport_rasters(cx);
        window.remove_window();
    });
}

struct OpenArtifact(Entity<WorkbenchState>, Option<(&'static str, String)>);

impl Render for OpenArtifact {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.0.read(cx).palette();
        let open = self.1.as_ref().map(|(id, source)| {
            let options = DiagramCanvasOptions::artifact_pane(*id, source, true, "Drawing");
            render_diagram_canvas_with_options(options, self.0.clone(), &palette)
        });
        div().size_full().children(open)
    }
}

#[gpui::test]
fn a_zoomed_diagram_leaves_room_for_the_next_one(cx: &mut TestAppContext) {
    let _pictures = claim_pictures();
    let folder = TestTempDir::new("sage-next-diagram");
    let state = open_state(cx, &folder);
    state.update(cx, |state, _| {
        state.window_mode = WorkbenchWindowMode::Agent;
        state.right_pane_open = true;
        state.right_pane_lens = RightPaneLens::Artifacts;
    });
    let drawing = |w, h| {
        format!("<svg width=\"{w}\" height=\"{h}\"><rect width=\"{w}\" height=\"{h}\"/></svg>")
    };
    let (pane, vcx) = cx.add_window_view(|_, _| OpenArtifact(state, None));
    let open = |vcx: &mut VisualTestContext, artifact| {
        pane.update(vcx, |pane, _| pane.1 = artifact);
        frames(vcx, 8);
    };
    for next in ["second", "first"] {
        open(vcx, Some(("first", drawing(527, 415))));
        for _ in 0..7 {
            let zoom_in = vcx.debug_bounds("first-zin").unwrap().center();
            vcx.simulate_click(zoom_in, Modifiers::none());
            frames(vcx, 3);
        }
        assert!(viewport_raster_pool_bytes() > MAX_CACHE_BYTES * 2 / 3);
        open(vcx, Some((next, drawing(589, 1311))));
        let picture = ["second-stage-img", "first-stage-img"].map(|id| vcx.debug_bounds(id));
        assert!(picture.iter().any(Option::is_some), "{next} is not drawn");
        open(vcx, None);
        assert_eq!(viewport_raster_pool_bytes(), 0, "{next} is closed");
    }
}

struct OnePicture(Entity<WorkbenchState>, &'static str, usize);

impl Render for OnePicture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.0.read(cx).palette();
        let picture = render_svg_card(self.1, &square(self.2), self.0.clone(), &palette);
        div().size_full().child(picture)
    }
}

struct StillBesideBusy(Entity<OnePicture>, Entity<OnePicture>);

impl Render for StillBesideBusy {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let still = self.0.clone();
        let still = still.cached(StyleRefinement::default().size_full());
        div().flex().size_full().child(still).child(self.1.clone())
    }
}

#[gpui::test]
fn a_picture_in_a_still_view_stays_while_another_view_draws_many(cx: &mut TestAppContext) {
    let _pictures = claim_pictures();
    let folder = TestTempDir::new("sage-still-picture");
    let state = open_state(cx, &folder);
    let still = cx.new(|_| OnePicture(state.clone(), "still", 0));
    let busy = cx.new(|_| OnePicture(state, "busy", 1));
    let view = StillBesideBusy(still.clone(), busy.clone());
    let (_, vcx) = cx.add_window_view(|_, _| view);
    for shade in 1..8 {
        busy.update(vcx, |busy, cx| {
            busy.2 = shade;
            cx.notify();
        });
        for _ in 0..3 {
            vcx.update(|window, cx| window.simulate_next_frame(cx));
            vcx.run_until_parked();
        }
        assert!(vcx.debug_bounds("busy-diag-img").is_some(), "{shade}");
        if shade == 1 {
            still.update(vcx, |_, cx| cx.notify());
            vcx.run_until_parked();
        }
    }
    still.update(vcx, |_, cx| cx.notify());
    vcx.update(|window, cx| window.simulate_next_frame(cx));
    assert!(vcx.debug_bounds("still-diag-img").is_some());
    vcx.update(|window, _| window.remove_window());
}

struct DiagramInChatAndPane(Entity<WorkbenchState>, String);

impl Render for DiagramInChatAndPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.0.read(cx).palette();
        let pane = DiagramCanvasOptions::artifact_pane("pane", &self.1, false, "Diagram");
        let pane = render_diagram_canvas_with_options(pane, self.0.clone(), &palette);
        let chat = render_mermaid_card("chat", &self.1, self.0.clone(), &palette);
        div()
            .w(px(620.))
            .h(px(2200.))
            .flex()
            .flex_col()
            .when(!self.1.is_empty(), |view| view.child(pane).child(chat))
    }
}

#[gpui::test]
fn a_diagram_never_holds_up_the_window_and_its_size_is_kept(cx: &mut TestAppContext) {
    let _pictures = claim_pictures();
    let folder = TestTempDir::new("sage-diagram-place");
    let state = open_state(cx, &folder);
    let arrows = (0..18).map(|n| format!("N{} --> N{}\n", n % 6, (n * 7 + 3) % 6));
    let large = format!("flowchart TD\n{}", arrows.collect::<String>());
    let started = Instant::now();
    render_mermaid(&large, true).unwrap();
    let layout_time = started.elapsed();

    let (view, vcx) = cx.add_window_view(|_, _| DiagramInChatAndPane(state, String::new()));
    let started = Instant::now();
    view.update(vcx, |view, cx| {
        view.1.clone_from(&large);
        cx.notify();
    });
    vcx.update(|window, cx| window.simulate_next_frame(cx));
    let window_time = started.elapsed();
    assert!(vcx.debug_bounds("chat-diag-pending").is_some());
    assert!(
        window_time < layout_time / 3,
        "{window_time:?} {layout_time:?}"
    );

    frames(vcx, 8);
    let drawn = vcx.debug_bounds("chat-diag-img").unwrap().size.height;
    let (_, reserved) = known_diagram_size(&large, false, false).unwrap();
    assert!(
        (px(reserved) - drawn).abs() <= px(2.),
        "{reserved} {drawn:?}"
    );
}

#[gpui::test]
fn clicks_and_drags_move_the_diagram_as_expected(cx: &mut TestAppContext) {
    let _pictures = claim_pictures();
    let folder = TestTempDir::new("sage-diagram-mouse");
    let state = open_state(cx, &folder);
    let wide = (0..20).fold("flowchart LR\n".to_owned(), |text, n| {
        format!(
            "{text}N{n}[Service {n}] --> N{}[Service {}]\n",
            n + 1,
            n + 1
        )
    });
    let index = render_mermaid(&wide, true).unwrap();
    let index = Arc::clone(index.hit_index.as_ref().unwrap());
    let (_, vcx) = cx.add_window_view(move |_, _| DiagramInChatAndPane(state, wide));
    let click = |vcx: &mut VisualTestContext, at: Point<Pixels>| {
        vcx.simulate_click(at, Modifiers::none());
        frames(vcx, 3);
    };
    let picture = |vcx: &mut VisualTestContext| vcx.debug_bounds("pane-stage-img").unwrap();
    frames(vcx, 8);
    let fit = vcx.debug_bounds("pane-zfit").unwrap().center();
    click(vcx, fit);
    let fitted = picture(vcx);
    let node = index
        .boxes
        .iter()
        .find(|part| part.kind == HitBoxKind::Node);
    let (node_left, node_top, node_w, node_h) = node.unwrap().rect;
    let (left, top, width, height) = index.viewbox;
    let node = fitted.origin
        + point(
            fitted.size.width * ((node_left + node_w * 0.5 - left) / width),
            fitted.size.height * ((node_top + node_h * 0.5 - top) / height),
        );
    vcx.simulate_mouse_move(node, None, Modifiers::none());
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("diag-hover-callout").is_some());

    let drag = |vcx: &mut VisualTestContext, x: f32| {
        let end = node + point(px(x), px(0.));
        vcx.simulate_mouse_down(node, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        frames(vcx, 3);
        picture(vcx).size.width
    };
    let fitted = fitted.size.width;
    assert!((drag(vcx, 24.) - fitted).abs() < px(1.), "a drag");
    assert!(drag(vcx, 2.) > fitted * 1.5, "a click that trembles");
    let double_click = |vcx: &mut VisualTestContext, position: Point<Pixels>| {
        let (button, modifiers, click_count) = (MouseButton::Left, Modifiers::none(), 2);
        vcx.simulate_click(position, modifiers);
        vcx.simulate_event(MouseDownEvent {
            button,
            position,
            modifiers,
            click_count,
            first_mouse: false,
        });
        vcx.simulate_event(MouseUpEvent {
            button,
            position,
            modifiers,
            click_count,
        });
        frames(vcx, 3);
        picture(vcx).size.width
    };
    let middle = vcx.debug_bounds("pane-stage").unwrap().center();
    assert!((double_click(vcx, middle) - fitted).abs() < px(1.));
    assert!(double_click(vcx, node) > fitted * 1.5);
}

#[test]
fn diagrams_use_compact_layout_auto_fit_and_2x_supersampling() {
    use sage_gpui_diagrams::mermaid::zoom_pan::compute_lightbox_open_view;

    let source = "flowchart LR\nA[Client] --> B[Gateway] --> C[Auth] --> D[Worker] --> E[Store]";
    let drawn = render_mermaid(source, true).unwrap();
    assert!(
        drawn.width < 950.0,
        "compact layout should keep a 5-node flowchart concise, got {}",
        drawn.width
    );
    let plan_1x = compute_viewport_raster_plan(drawn.width, drawn.height, zoomed(1.0));
    assert!(
        plan_1x.supersample_2x,
        "100% diagram within pixel budget should 2x-supersample strokes"
    );
    let lightbox = compute_lightbox_open_view(drawn.width, drawn.height, 760.0, 520.0);
    assert!(
        lightbox.fit_mode,
        "medium-wide diagram should auto-fit in lightbox without snapping to cropped 100%"
    );
    let fitted_stage = ViewportRasterSpec {
        stage_w: 520.0,
        stage_h: 420.0,
        fit_mode: true,
        zoom: 1.0,
        ..ViewportRasterSpec::default_fit(1.0)
    };
    let plan_fit = compute_viewport_raster_plan(drawn.width, drawn.height, fitted_stage);
    assert!(plan_fit.supersample_2x);
    assert!(plan_fit.display_w <= 520.0);
}
