//! Scope Cut 1 (`NN1`, `W49-P1-1`, `W49-P2-1..3`) contract tests for `DOMSnapshot.captureSnapshot`
//! sensitive-rect extraction and HiDPI BGRA pixel masking.

use sage_browser::{MASK_FILL_BGRA, collect_snapshot_mask_rects, mask_bgra_boxes};
use serde_json::json;

#[test]
fn snapshot_mask_plain_clip_returns_empty_and_scrolled_15x_closed_shadow_masks_exact_pixels() {
    // 0: DOCUMENT, 1: DIV (plain), 2: DIV (shadow host), 3: #document-fragment (closed shadow),
    // 4: INPUT type=password inside closed shadow, 5: INPUT far outside plain clip.
    let snap = json!({
        "strings": [
            "#document", "DIV", "#document-fragment", "INPUT", "type", "password", "closed", "P"
        ],
        "documents": [{
            "scrollOffsetX": 0.0,
            "scrollOffsetY": 600.0,
            "nodes": {
                "parentIndex": [-1, 0, 0, 2, 3, 0],
                "nodeName": [0, 7, 1, 2, 3, 3],
                "attributes": [[], [], [], [], [4, 5], []],
                "shadowRootType": { "index": [3], "value": [6] }
            },
            "layout": {
                "nodeIndex": [1, 2, 4, 5],
                "bounds": [
                    [10.0, 10.0, 200.0, 40.0],
                    [20.0, 650.0, 120.0, 60.0],
                    [20.0, 650.0, 120.0, 60.0],
                    [20.0, 900.0, 100.0, 30.0]
                ]
            }
        }]
    });

    // (a) NN1: clip over plain paragraph (0, 0, 220, 80) has zero sensitive rects even though
    // sensitive inputs exist elsewhere on the page.
    let (scroll, plain_rects) =
        collect_snapshot_mask_rects(&snap, (0.0, 0.0, 220.0, 80.0), 256).unwrap();
    assert_eq!(scroll, (0.0, 600.0));
    assert!(
        plain_rects.is_empty(),
        "plain clip must not withhold or mask capture"
    );

    // (b) Scrolled page (scrollY = 600) at 1.5x device scale: clip is (0, 600, 200, 140) CSS ->
    // 300x210 physical px. Password field at doc (20, 650, 120, 60) -> clip-local (20, 50, 120, 60)
    // -> physical [30..210, 75..165].
    let (_, masked_rects) =
        collect_snapshot_mask_rects(&snap, (0.0, 600.0, 200.0, 140.0), 256).unwrap();
    assert_eq!(masked_rects.len(), 2); // closed shadow input + shadow host
    assert_eq!(masked_rects[0], (20.0, 50.0, 120.0, 60.0));

    let (pw, ph) = (300u32, 210u32);
    let mut bgra = vec![0u8; (pw * ph * 4) as usize];
    for px in bgra.chunks_exact_mut(4) {
        px.copy_from_slice(&[0x00, 0xff, 0x00, 0xff]); // #00ff00 green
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

#[test]
fn snapshot_mask_overflow_cap_masks_whole_clip_never_fails_open() {
    // W49-P1-1: 4 sensitive inputs inside the clip with cap = 3 must mask the entire clip
    // rather than dropping the 4th input.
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
    let (_, rects) = collect_snapshot_mask_rects(&snap, (0.0, 0.0, 200.0, 160.0), 3).unwrap();
    assert_eq!(rects, vec![(0.0, 0.0, 200.0, 160.0)]);
}
