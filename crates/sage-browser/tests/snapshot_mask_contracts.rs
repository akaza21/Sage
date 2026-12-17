//! Scope Cut 1 (`NN1`, `W49-P1-1`, `W50-P1-1`, `W50-P2-1`) contract tests for
//! `DOMSnapshot.captureSnapshot` sensitive-rect extraction and HiDPI BGRA pixel masking.

use sage_browser::{MASK_FILL_BGRA, collect_snapshot_mask_rects, mask_bgra_boxes};
use serde_json::json;

#[test]
fn snapshot_mask_plain_clip_flat_shadow_and_device_scale_conversion() {
    // Real Chromium Blink flat-tree DOMSnapshot shape (no `#document-fragment` shadow-root node;
    // `shadowRootType` marks nodes inside the shadow tree). Node 2 (`APP-SHELL`) is the shadow
    // host (0..800x900), node 3 is a shadow-tree wrapper `DIV` (parent = 2, `shadowRootType =
    // closed`), and node 4 is the closed-shadow password `INPUT` inside it (parent = 3, CSS
    // 20,650,120,60). With the intermediate shadow `DIV`, base `86e4fc688`'s ancestor walk fires
    // and masks the 800x900 host; the fixed implementation masks only node 4 (`W51-P2-2` item 3).
    for scale in [1.0_f64, 1.5_f64] {
        let snap = json!({
            "strings": ["#document", "P", "APP-SHELL", "DIV", "INPUT", "type", "password", "closed"],
            "documents": [{
                "scrollOffsetX": 0.0,
                "scrollOffsetY": 600.0 * scale,
                "nodes": {
                    "parentIndex": [-1, 0, 0, 2, 3, 0],
                    "nodeName": [0, 1, 2, 3, 4, 4],
                    "attributes": [[], [], [], [], [5, 6], []],
                    "shadowRootType": { "index": [3, 4], "value": [7, 7] }
                },
                "layout": {
                    "nodeIndex": [1, 2, 3, 4, 5],
                    "bounds": [
                        [10.0 * scale, 10.0 * scale, 200.0 * scale, 40.0 * scale],
                        [0.0, 0.0, 800.0 * scale, 900.0 * scale],
                        [10.0 * scale, 640.0 * scale, 200.0 * scale, 100.0 * scale],
                        [20.0 * scale, 650.0 * scale, 120.0 * scale, 60.0 * scale],
                        [20.0 * scale, 950.0 * scale, 100.0 * scale, 30.0 * scale]
                    ]
                }
            }]
        });

        // (a) NN1 + W50-P2-1: plain clip over paragraph (0, 0, 220, 80) intersects the 800x900
        // shadow host but NOT the password input -> must NOT mask the app-shell host.
        let (scroll, plain_rects) =
            collect_snapshot_mask_rects(&snap, (0.0, 0.0, 220.0, 80.0), scale, 256).unwrap();
        assert_eq!(scroll, (0.0, 600.0));
        assert!(
            plain_rects.is_empty(),
            "scale={scale}: shadow host must not be over-masked on plain clip"
        );

        // (b) W50-P1-1: scrolled page (scrollY = 600 CSS) at device scale `scale` -> password
        // input at CSS (20, 650, 120, 60) maps to exact clip-local CSS (20, 50, 120, 60),
        // and only that input is masked (len == 1, NOT the 800x900 host).
        let (scroll2, masked_rects) =
            collect_snapshot_mask_rects(&snap, (0.0, 600.0, 200.0, 140.0), scale, 256).unwrap();
        assert_eq!(scroll2, (0.0, 600.0));
        assert_eq!(masked_rects, vec![(20.0, 50.0, 120.0, 60.0)]);

        if (scale - 1.5).abs() < 1e-6 {
            let (pw, ph) = (300u32, 210u32);
            let mut bgra = vec![0u8; (pw * ph * 4) as usize];
            for px in bgra.chunks_exact_mut(4) {
                px.copy_from_slice(&[0x00, 0xff, 0x00, 0xff]);
            }
            mask_bgra_boxes(&mut bgra, pw, ph, &masked_rects, (200.0, 140.0));
            let pixel = |x: u32, y: u32| -> [u8; 4] {
                let off = ((y * pw + x) * 4) as usize;
                [bgra[off], bgra[off + 1], bgra[off + 2], bgra[off + 3]]
            };
            assert_eq!(pixel(5, 5), [0x00, 0xff, 0x00, 0xff]);
            assert_eq!(pixel(29, 75), [0x00, 0xff, 0x00, 0xff]);
            assert_eq!(pixel(30, 75), MASK_FILL_BGRA);
            assert_eq!(pixel(209, 164), MASK_FILL_BGRA);
            assert_eq!(pixel(210, 165), [0x00, 0xff, 0x00, 0xff]);
        }
    }
}

#[test]
fn snapshot_mask_overflow_cap_masks_whole_clip_never_fails_open() {
    let snap = json!({
        "strings": ["#document", "INPUT"],
        "documents": [{
            "scrollOffsetX": 0.0,
            "scrollOffsetY": 0.0,
            "nodes": {
                "parentIndex": [-1, 0, 0, 0, 0],
                "nodeName": [0, 1, 1, 1, 1],
                "attributes": [[], [], [], [], []]
            },
            "layout": {
                "nodeIndex": [1, 2, 3, 4],
                "bounds": [
                    [10.0, 10.0, 40.0, 20.0],
                    [10.0, 40.0, 40.0, 20.0],
                    [10.0, 70.0, 40.0, 20.0],
                    [10.0, 100.0, 40.0, 20.0]
                ]
            }
        }]
    });
    let (_, rects) = collect_snapshot_mask_rects(&snap, (0.0, 0.0, 200.0, 160.0), 1.0, 3).unwrap();
    assert_eq!(rects, vec![(0.0, 0.0, 200.0, 160.0)]);
}
