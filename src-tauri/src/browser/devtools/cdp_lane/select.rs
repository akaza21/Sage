use std::io::Cursor;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;

use super::open;
use sage_browser::{
    AnnotateFrame as Frame, cdp_lane::annotate_helpers::assert_main_world_untouched,
    cdp_lane::annotate_helpers::cdp, cdp_lane::annotate_helpers::mouse,
    cdp_lane::annotate_helpers::overlay_event, cdp_lane::annotate_helpers::press_button,
    cdp_lane::annotate_helpers::watch_main_world, cdp_lane::select_cases,
    cdp_lane::select_cases::item_of,
};
use sage_browser::{confirm_element, pick_element};

fn jpeg_size(data: &str) -> (u32, u32) {
    let bytes = STANDARD.decode(data).expect("frame base64");
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    decoder.read_info().expect("frame is a JPEG");
    let info = decoder.info().unwrap();
    (u32::from(info.width), u32::from(info.height))
}

fn red_box(frame: &Frame) -> (f64, f64, f64, f64) {
    let bytes = STANDARD.decode(&frame.jpeg_base64).expect("frame base64");
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    let pixels = decoder.decode().expect("frame is a JPEG");
    let width = usize::from(decoder.info().unwrap().width);
    let (mut left, mut top, mut right, mut bottom) = (usize::MAX, usize::MAX, 0, 0);
    for (index, pixel) in pixels.chunks(3).enumerate() {
        if pixel[0] > 200 && pixel[1] < 80 && pixel[2] < 80 {
            let (x, y) = (index % width, index / width);
            (left, top) = (left.min(x), top.min(y));
            (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
        }
    }
    assert!(right > left, "the block is in the frame");
    (left as f64, top as f64, right as f64, bottom as f64)
}

#[test]
fn a_click_in_annotate_picks_the_element_without_reaching_the_page() {
    let mut lane = open("/hostile.html");
    watch_main_world(&mut lane);
    lane.capability.port_mut().start_inspect().unwrap();
    lane.capability.port_mut().transport.take_overlay_events();
    let (node, backend, x, y) = press_button(&mut lane);
    let border =
        cdp(&mut lane, "DOM.getBoxModel", json!({"nodeId": node}))["model"]["border"].clone();
    mouse(&mut lane, "mouseMoved", x, y);
    mouse(&mut lane, "mousePressed", x, y);
    mouse(&mut lane, "mouseReleased", x, y);
    let clicked = overlay_event(&mut lane, "Overlay.inspectNodeRequested")
        .expect("a click in inspect mode names the node");
    assert_eq!(clicked["backendNodeId"].as_u64(), Some(backend));

    let picked = lane
        .capability
        .port_mut()
        .pick_element(backend)
        .expect("pick the clicked element");
    assert_eq!(picked.page.selector, "#press");
    assert_eq!(picked.page.positional, "html > body > button");
    assert_eq!(picked.page.text, "Press me");
    assert_eq!(picked.page.title, "Hostile page");
    assert!(!picked.page.sensitive);
    assert_eq!(
        (picked.role.as_str(), picked.name.as_str()),
        ("button", "Press me")
    );
    let corner = |index: usize| border[index].as_f64().unwrap();
    assert!((picked.page.rect.x - corner(0)).abs() < 1.0);
    assert!((picked.page.rect.y - corner(1)).abs() < 1.0);
    assert!((picked.page.rect.width - (corner(4) - corner(0))).abs() < 1.0);
    let viewport = picked.page.viewport;
    assert!(viewport.admitted());
    assert_eq!(
        jpeg_size(&picked.frame.jpeg_base64),
        (picked.frame.width, picked.frame.height)
    );
    assert_eq!(
        f64::from(picked.frame.width),
        (viewport.width * viewport.scale).round()
    );

    let url = lane.site.url("/hostile.html");
    let item = pick_element(&picked.page, &picked.role, &picked.name, "browser-1", &url)
        .and_then(|picked| confirm_element(&picked, 1, "Make this primary"))
        .expect("a valid element item");
    assert_eq!(
        serde_json::to_value(&item).unwrap()["box"],
        json!({
            "x": picked.page.rect.x.round() as i64,
            "y": picked.page.rect.y.round() as i64,
            "width": picked.page.rect.width.round() as i64,
            "height": picked.page.rect.height.round() as i64
        })
    );

    mouse(&mut lane, "mouseMoved", x + 1.0, y);
    assert!(overlay_event(&mut lane, "Overlay.nodeHighlightRequested").is_none());
    lane.capability.port_mut().start_inspect().unwrap();
    mouse(&mut lane, "mouseMoved", x + 2.0, y);
    assert!(overlay_event(&mut lane, "Overlay.nodeHighlightRequested").is_some());

    assert!(
        !lane.wait_text("Pressed for real", 300),
        "the click stayed inert"
    );
    assert_main_world_untouched(&mut lane);
    lane.capability.port_mut().stop_inspect().unwrap();
}

#[test]
fn a_pick_never_reads_form_values_or_hidden_inputs() {
    select_cases::run_pick_never_reads_form_values(open("/form.html"));
}

#[test]
fn a_name_that_may_embed_a_form_value_never_reaches_the_item() {
    select_cases::run_name_embedding_form_value_excluded(open("/annotate.html"));
}

#[test]
fn text_the_user_cannot_see_never_reaches_the_item() {
    select_cases::run_hidden_text_never_reaches_item(open("/annotate.html"));
}

#[test]
fn the_outline_lands_on_the_element_in_the_frozen_frame() {
    let mut lane = open("/annotate.html");
    let (plain, _, _) = item_of(&mut lane, "#block");
    for (setup, undo, device_scale) in [
        ("", "", 1.0),
        ("scrollTo(0, 10); true", "scrollTo(0, 0); true", 1.0),
        (
            "Emulation.setDeviceMetricsOverride",
            "Emulation.clearDeviceMetricsOverride",
            1.5,
        ),
        (
            "Emulation.setPageScaleFactor",
            "Emulation.setPageScaleFactor",
            2.0,
        ),
    ] {
        match setup {
            "" => {}
            "Emulation.setDeviceMetricsOverride" => {
                let (width, height) = (plain.viewport.width, plain.viewport.height);
                cdp(
                    &mut lane,
                    setup,
                    json!({"width": width, "height": height, "deviceScaleFactor": 1.5, "mobile": false}),
                );
            }
            "Emulation.setPageScaleFactor" => {
                cdp(&mut lane, setup, json!({"pageScaleFactor": 2}));
            }
            script => {
                lane.evaluate(script);
            }
        }
        let (page, frame, _) = item_of(&mut lane, "#block");
        let viewport = page.viewport;
        let scale = f64::from(frame.width) / viewport.width;
        assert_eq!(viewport.scale, device_scale, "{setup}");
        assert!((scale - device_scale).abs() < 0.01, "{setup}: {scale}");
        assert!(
            (f64::from(frame.height) / viewport.height - scale).abs() < 0.01,
            "{setup}: the frame keeps the page's proportions"
        );
        let (left, top, right, bottom) = red_box(&frame);
        let expected = [
            page.rect.x - viewport.x,
            page.rect.y - viewport.y,
            page.rect.x - viewport.x + page.rect.width,
            page.rect.y - viewport.y + page.rect.height,
        ];
        let found = [left, top, right, bottom].map(|side| side / scale);
        for (found, expected) in found.iter().zip(expected) {
            assert!(
                (found - expected).abs() <= 1.0,
                "{setup}: outline {expected:?} vs picture {found:?}"
            );
        }
        match undo {
            "" => {}
            "Emulation.clearDeviceMetricsOverride" => {
                cdp(&mut lane, undo, json!({}));
            }
            "Emulation.setPageScaleFactor" => {
                cdp(&mut lane, undo, json!({"pageScaleFactor": 1}));
            }
            script => {
                lane.evaluate(script);
            }
        }
    }
}

#[test]
fn contenteditable_documents_preserve_text_and_names_while_redacting_sensitive_fields() {
    select_cases::run_contenteditable_preserves_text_and_redacts_sensitive(open("/annotate.html"));
}

#[test]
fn text_selection_captures_contenteditable_blocks_and_same_origin_iframes_with_offset() {
    select_cases::run_text_selection_captures_contenteditable_and_iframes(open("/annotate.html"));
}
