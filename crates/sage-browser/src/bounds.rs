use std::collections::HashSet;

use serde_json::Value;

use super::BrowserFailure;
use sage_core::limits::BROWSER_LIMITS;

pub const MASK_FILL_BGRA: [u8; 4] = [0x1b, 0x18, 0x18, 0xff];
pub type MaskRect = (f64, f64, f64, f64);

/// Extracts clip-local CSS mask rects `(rx, ry, rw, rh)` for all sensitive nodes (form controls,
/// contenteditable, credential autocomplete, iframes/objects/embeds, plus open/closed shadow hosts
/// containing them) intersecting `clip = (cx, cy, cw, ch)` from one `DOMSnapshot.captureSnapshot`
/// payload (`Scope Cut 1`, `W49-P1-1`). If intersecting rects exceed `max_rects`, returns the
/// whole clip so masking never fails open.
pub fn collect_snapshot_mask_rects(
    snapshot: &Value,
    clip: MaskRect,
    max_rects: usize,
) -> Result<((f64, f64), Vec<MaskRect>), &'static str> {
    let strings = snapshot["strings"]
        .as_array()
        .ok_or("snapshot missing strings")?;
    let doc = snapshot["documents"]
        .as_array()
        .and_then(|d| d.first())
        .ok_or("snapshot missing primary document")?;
    let scroll = (
        doc["scrollOffsetX"].as_f64().unwrap_or(0.0).max(0.0),
        doc["scrollOffsetY"].as_f64().unwrap_or(0.0).max(0.0),
    );
    let nodes = &doc["nodes"];
    let names = nodes["nodeName"]
        .as_array()
        .ok_or("snapshot missing nodeName")?;
    let parents = nodes["parentIndex"]
        .as_array()
        .ok_or("snapshot missing parentIndex")?;
    let attrs = nodes["attributes"]
        .as_array()
        .ok_or("snapshot missing attributes")?;
    let str_at = |v: &Value| {
        v.as_u64()
            .and_then(|i| strings.get(i as usize))
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    let shadow_roots: HashSet<usize> = nodes
        .pointer("/shadowRootType/index")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_u64().map(|i| i as usize))
        .collect();
    let mut sensitive = vec![false; names.len()];
    for (idx, name_v) in names.iter().enumerate() {
        let tag = str_at(name_v).to_ascii_lowercase();
        let pair_arr = attrs.get(idx).and_then(Value::as_array);
        let attr = |k: &str| {
            pair_arr?
                .chunks_exact(2)
                .find(|p| str_at(&p[0]).eq_ignore_ascii_case(k))
                .map(|p| str_at(&p[1]).to_ascii_lowercase())
        };
        if tag == "input" && attr("type").as_deref() == Some("hidden") {
            continue;
        }
        sensitive[idx] = matches!(
            tag.as_str(),
            "input" | "textarea" | "select" | "iframe" | "frame" | "object" | "embed"
        ) || attr("contenteditable")
            .is_some_and(|v| v.is_empty() || v == "true" || v == "plaintext-only")
            || attr("autocomplete").is_some_and(|v| {
                v.contains("password") || v.contains("cc-") || v.contains("one-time")
            });
    }
    if !shadow_roots.is_empty() {
        for idx in 0..sensitive.len() {
            if !sensitive[idx] {
                continue;
            }
            let mut cur = parents.get(idx).and_then(Value::as_i64).unwrap_or(-1);
            for _ in 0..128 {
                let Ok(u) = usize::try_from(cur) else { break };
                let next = parents.get(u).and_then(Value::as_i64).unwrap_or(-1);
                if shadow_roots.contains(&u)
                    && let Ok(host) = usize::try_from(next)
                    && host < sensitive.len()
                {
                    sensitive[host] = true;
                }
                cur = next;
            }
        }
    }
    let layout = &doc["layout"];
    let node_indices = layout["nodeIndex"]
        .as_array()
        .ok_or("snapshot missing layout.nodeIndex")?;
    let bounds = layout["bounds"]
        .as_array()
        .ok_or("snapshot missing layout.bounds")?;
    let (cx, cy, cw, ch) = clip;
    let mut rects = Vec::new();
    for (ni, b) in node_indices.iter().zip(bounds.iter()) {
        let Some(idx) = ni.as_u64().map(|v| v as usize) else {
            continue;
        };
        if !sensitive.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let Some([bx, by, bw, bh]) = b.as_array().and_then(|a| {
            Some([
                a.first()?.as_f64()?,
                a.get(1)?.as_f64()?,
                a.get(2)?.as_f64()?,
                a.get(3)?.as_f64()?,
            ])
        }) else {
            continue;
        };
        if bw > 0.0 && bh > 0.0 && bx < cx + cw && bx + bw > cx && by < cy + ch && by + bh > cy {
            rects.push((bx - cx, by - cy, bw, bh));
            if rects.len() > max_rects {
                return Ok((scroll, vec![(0.0, 0.0, cw, ch)]));
            }
        }
    }
    Ok((scroll, rects))
}

/// Paints opaque `MASK_FILL_BGRA` boxes over `mask_rects` (clip-local CSS px), scaling accurately
/// to physical pixel dimensions `(w, h)` for any device scale factor (`Scope Cut 1`).
pub fn mask_bgra_boxes(
    bgra: &mut [u8],
    w: u32,
    h: u32,
    mask_rects: &[(f64, f64, f64, f64)],
    css_size: (f64, f64),
) {
    let sx = f64::from(w) / css_size.0.max(1.0);
    let sy = f64::from(h) / css_size.1.max(1.0);
    for &(rx, ry, rw, rh) in mask_rects {
        let x0 = ((rx * sx).floor().max(0.0) as u32).min(w);
        let y0 = ((ry * sy).floor().max(0.0) as u32).min(h);
        let x1 = (((rx + rw) * sx).ceil().max(0.0) as u32).min(w);
        let y1 = (((ry + rh) * sy).ceil().max(0.0) as u32).min(h);
        for y in y0..y1 {
            let row = (y as usize) * (w as usize) * 4;
            for x in x0..x1 {
                let off = row + (x as usize) * 4;
                if off + 4 <= bgra.len() {
                    bgra[off..off + 4].copy_from_slice(&MASK_FILL_BGRA);
                }
            }
        }
    }
}

pub(super) fn admit_text(field: &str, value: &str) -> Result<(), BrowserFailure> {
    let cap = match field {
        "sessionId" => BROWSER_LIMITS.session_id_bytes,
        "url" => BROWSER_LIMITS.url_bytes,
        "handle" => BROWSER_LIMITS.handle_bytes,
        "key" => BROWSER_LIMITS.key_bytes,
        "fill" => BROWSER_LIMITS.fill_bytes,
        "waitText" => BROWSER_LIMITS.wait_text_bytes,
        "snapshotText" => BROWSER_LIMITS.snapshot_text_bytes,
        "nodeRole" => BROWSER_LIMITS.node_role_bytes,
        "nodeName" => BROWSER_LIMITS.node_name_bytes,
        "diagnosticText" => BROWSER_LIMITS.diagnostic_text_bytes,
        "diagnosticLevel" => BROWSER_LIMITS.diagnostic_level_bytes,
        _ => return Err(BrowserFailure::InvalidRequest),
    };
    if value.len() > cap {
        return Err(BrowserFailure::Capacity);
    }
    Ok(())
}

pub(super) fn admit_count(count: usize, cap: usize) -> Result<(), BrowserFailure> {
    if count > cap {
        Err(BrowserFailure::Capacity)
    } else {
        Ok(())
    }
}

pub fn admit_screenshot(width: u32, height: u32, bytes: usize) -> Result<(), BrowserFailure> {
    let limits = BROWSER_LIMITS;
    if width == 0 || height == 0 {
        return Err(BrowserFailure::InvalidRequest);
    }
    if width > limits.screenshot_width
        || height > limits.screenshot_height
        || bytes > limits.screenshot_bytes
    {
        return Err(BrowserFailure::Capacity);
    }
    admit_capture_pixels(f64::from(width), f64::from(height), 1.0).map(|_| ())
}

pub(crate) fn admit_capture_pixels(
    width: f64,
    height: f64,
    scale: f64,
) -> Result<(f64, f64), BrowserFailure> {
    if [width, height, scale]
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(BrowserFailure::InvalidRequest);
    }
    let (width, height) = (
        (width * scale).ceil().max(1.0),
        (height * scale).ceil().max(1.0),
    );
    if width * height > BROWSER_LIMITS.screenshot_pixels as f64 {
        return Err(BrowserFailure::Capacity);
    }
    Ok((width, height))
}
