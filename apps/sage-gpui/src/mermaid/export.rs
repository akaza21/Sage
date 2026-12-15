//! Native SVG and pure-Rust PNG export pipeline for DiagramCanvas, Lightbox, and Media viewers.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Entity, RenderImage, SvgRenderer, Window};

use super::card::CachedDiagram;
use super::normalize::LightboxRasterSpec;
use super::svg_safe::rasterize_svg_for_lightbox;
use super::{render_mermaid_svg, render_svg_diagram, sanitize_svg};
pub use crate::native_dialog::ensure_save_extension;
use crate::native_dialog::{
    PNG_SAVE_FILTER, SVG_SAVE_FILTER, SaveFileFilter, extract_win32_hwnd,
    prompt_save_path_with_filter,
};
use crate::state::WorkbenchState;

const MAX_EXPORT_EDGE: u32 = 8192;
const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
const ZLIB_STORE_BLOCK_MAX: usize = 65_535;

/// Encodes BGRA8 pixel data (as produced by GPUI `RenderImage::as_bytes`) into a spec-compliant
/// RGBA8 PNG byte stream using RFC 1950/1951 stored zlib blocks with zero external codecs.
pub fn encode_bgra_png(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || width > MAX_EXPORT_EDGE || height > MAX_EXPORT_EDGE {
        return Err(format!(
            "PNG export dimensions {width}x{height} out of valid range (1..={MAX_EXPORT_EDGE})."
        ));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "PNG export dimensions overflowed.".to_owned())?;
    if bgra.len() != expected {
        return Err(format!(
            "PNG export buffer length {} does not match {width}x{height}x4.",
            bgra.len()
        ));
    }

    let row_bytes = (width as usize) * 4;
    let raw_len = (row_bytes + 1) * (height as usize);
    let mut raw = Vec::with_capacity(raw_len);
    for row in bgra.chunks_exact(row_bytes) {
        raw.push(0);
        for px in row.chunks_exact(4) {
            raw.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }

    let zlib = wrap_zlib_stored(&raw);
    let mut out = Vec::with_capacity(PNG_SIGNATURE.len() + 33 + zlib.len() + 24);
    out.extend_from_slice(&PNG_SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // 8-bit depth
    ihdr[9] = 6; // RGBA color type
    write_png_chunk(&mut out, *b"IHDR", &ihdr);
    write_png_chunk(&mut out, *b"IDAT", &zlib);
    write_png_chunk(&mut out, *b"IEND", &[]);
    Ok(out)
}

/// Encodes frame 0 of a GPUI `RenderImage` into PNG bytes.
pub fn raster_image_to_png(image: &RenderImage) -> Result<Vec<u8>, String> {
    let sz = image.size(0);
    let (w, h) = (
        u32::try_from(sz.width.0).unwrap_or(0),
        u32::try_from(sz.height.0).unwrap_or(0),
    );
    let bgra = image
        .as_bytes(0)
        .ok_or_else(|| "Rendered image has no pixel buffer.".to_owned())?;
    encode_bgra_png(w, h, bgra)
}

/// Resolves a sanitized SVG payload ready for writing to disk.
pub fn prepare_export_svg(source: &str, is_raw_svg: bool, dark: bool) -> Result<Vec<u8>, String> {
    let rendered = if is_raw_svg {
        render_svg_diagram(source)?
    } else {
        render_mermaid_svg(source, dark)?
    };
    let text = std::str::from_utf8(&rendered.svg)
        .map_err(|_| "Rendered SVG is not valid UTF-8.".to_owned())?;
    let clean = sanitize_svg(text)?;
    Ok(clean.into_bytes())
}

/// Prompts the user for a destination path and exports a sanitized SVG diagram.
pub fn export_diagram_svg(
    source: String,
    is_raw_svg: bool,
    dark: bool,
    suggested_stem: &str,
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let bytes = match prepare_export_svg(&source, is_raw_svg, dark) {
        Ok(b) => b,
        Err(err) => {
            push_toast(&state, format!("Export SVG failed: {err}"), true, cx);
            return;
        }
    };
    let suggested = format!("{}.svg", sanitize_filename_stem(suggested_stem));
    export_raw_bytes(bytes, &suggested, "SVG", state, window, cx);
}

/// Prompts the user for a destination path and exports a rasterized diagram/image as PNG.
pub fn export_diagram_png(
    image: Arc<RenderImage>,
    suggested_stem: &str,
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let suggested = format!("{}.png", sanitize_filename_stem(suggested_stem));
    let dir = default_export_dir(&state, cx);
    let owner_hwnd = extract_win32_hwnd(window);
    cx.spawn(async move |cx| {
        let Some(dest) =
            prompt_save_path_with_filter(owner_hwnd, dir, suggested, PNG_SAVE_FILTER, cx).await
        else {
            return;
        };
        let res = cx
            .background_executor()
            .spawn(async move {
                let png = raster_image_to_png(&image)?;
                std::fs::write(&dest, &png).map_err(|e| format!("Write failed: {e}"))?;
                Ok::<PathBuf, String>(dest)
            })
            .await;
        cx.update(|cx| match res {
            Ok(path) => push_toast(
                &state,
                format!("Exported PNG to {}", path.display()),
                false,
                cx,
            ),
            Err(err) => push_toast(&state, format!("Export PNG failed: {err}"), true, cx),
        });
    })
    .detach();
}

/// Prompts for a save path and rasterizes a Mermaid/SVG source directly to PNG on a background
/// thread (used when downloading PNG from Source view or before a raster is cached).
pub fn export_diagram_png_from_source(
    source: String,
    is_raw_svg: bool,
    dark: bool,
    suggested_stem: &str,
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let suggested = format!("{}.png", sanitize_filename_stem(suggested_stem));
    let dir = default_export_dir(&state, cx);
    let owner_hwnd = extract_win32_hwnd(window);
    let scale_factor = window.scale_factor();
    let svg_renderer = cx.svg_renderer();
    cx.spawn(async move |cx| {
        let Some(dest) =
            prompt_save_path_with_filter(owner_hwnd, dir, suggested, PNG_SAVE_FILTER, cx).await
        else {
            return;
        };
        let res = cx
            .background_executor()
            .spawn(async move {
                let image = super::rasterize_diagram_for_lightbox(
                    &source,
                    is_raw_svg,
                    dark,
                    scale_factor,
                    &svg_renderer,
                )?;
                let png = raster_image_to_png(&image)?;
                std::fs::write(&dest, &png).map_err(|e| format!("Write failed: {e}"))?;
                Ok::<PathBuf, String>(dest)
            })
            .await;
        cx.update(|cx| match res {
            Ok(path) => push_toast(
                &state,
                format!("Exported PNG to {}", path.display()),
                false,
                cx,
            ),
            Err(err) => push_toast(&state, format!("Export PNG failed: {err}"), true, cx),
        });
    })
    .detach();
}

/// Prompts the user for a save path and writes arbitrary bytes on a background thread.
pub fn export_raw_bytes(
    bytes: Vec<u8>,
    suggested_name: &str,
    label: &'static str,
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let filter = filter_for_suggested_name(suggested_name);
    let dir = default_export_dir(&state, cx);
    let owner_hwnd = extract_win32_hwnd(window);
    let suggested = suggested_name.to_owned();
    cx.spawn(async move |cx| {
        let Some(dest) = prompt_save_path_with_filter(owner_hwnd, dir, suggested, filter, cx).await
        else {
            return;
        };
        let res = cx
            .background_executor()
            .spawn(async move {
                std::fs::write(&dest, &bytes).map_err(|e| format!("Write failed: {e}"))?;
                Ok::<PathBuf, String>(dest)
            })
            .await;
        cx.update(|cx| match res {
            Ok(path) => push_toast(
                &state,
                format!("Exported {label} to {}", path.display()),
                false,
                cx,
            ),
            Err(err) => push_toast(&state, format!("Export {label} failed: {err}"), true, cx),
        });
    })
    .detach();
}

fn filter_for_suggested_name(suggested_name: &str) -> SaveFileFilter {
    if suggested_name.to_ascii_lowercase().ends_with(".svg") {
        SVG_SAVE_FILTER
    } else if suggested_name.to_ascii_lowercase().ends_with(".png") {
        PNG_SAVE_FILTER
    } else {
        SaveFileFilter {
            description: "All files (*.*)",
            pattern: "*.*",
            default_ext: "",
        }
    }
}

pub(crate) fn sanitize_filename_stem(raw: &str) -> String {
    let mut stem = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            stem.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !stem.is_empty() {
            stem.push('-');
            prev_dash = true;
        }
        if stem.len() >= 48 {
            break;
        }
    }
    let clean = stem.trim_matches('-');
    if clean.is_empty() {
        "diagram".to_owned()
    } else {
        clean.to_owned()
    }
}

fn default_export_dir(state: &Entity<WorkbenchState>, cx: &App) -> PathBuf {
    let s = state.read(cx);
    if let Some(pid) = s.active_project.as_ref().map(|p| p.id.as_str())
        && let Ok(ws) = s.runtime.primary_workspace(pid)
    {
        return ws.root().to_path_buf();
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn push_toast(state: &Entity<WorkbenchState>, msg: String, is_error: bool, cx: &mut App) {
    state.update(cx, |s, cx| {
        s.push_toast(msg, is_error);
        cx.notify();
    });
}

fn wrap_zlib_stored(raw: &[u8]) -> Vec<u8> {
    let blocks = raw.len().div_ceil(ZLIB_STORE_BLOCK_MAX).max(1);
    let mut out = Vec::with_capacity(2 + raw.len() + blocks * 5 + 4);
    out.extend_from_slice(&[0x78, 0x01]);
    if raw.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        let mut offset = 0usize;
        while offset < raw.len() {
            let end = (offset + ZLIB_STORE_BLOCK_MAX).min(raw.len());
            let chunk = &raw[offset..end];
            let is_final = end == raw.len();
            let len = chunk.len() as u16;
            let nlen = !len;
            out.push(u8::from(is_final));
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&nlen.to_le_bytes());
            out.extend_from_slice(chunk);
            offset = end;
        }
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let (mut s1, mut s2) = (1u32, 0u32);
    for &b in data {
        s1 = (s1 + u32::from(b)) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_png(&chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32_png(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Re-rasterizes a Mermaid or raw SVG diagram at high resolution for the Lightbox viewport & zoom.
/// Callers must release the returned `RenderImage` via `drop_render_image` when the Lightbox closes.
pub fn rasterize_diagram_for_lightbox_view(
    src: &str,
    raw: bool,
    dark: bool,
    spec: LightboxRasterSpec,
    svg: &SvgRenderer,
) -> Result<CachedDiagram, String> {
    let d = if raw {
        render_svg_diagram(src)?
    } else {
        render_mermaid_svg(src, dark)?
    };
    let (render_image, byte_size) =
        rasterize_svg_for_lightbox(&d.svg, d.width, d.height, spec, svg)?;
    Ok(CachedDiagram {
        render_image,
        width: d.width,
        height: d.height,
        byte_size,
        kind: d.kind,
    })
}

pub fn rasterize_diagram_for_lightbox(
    src: &str,
    raw: bool,
    dark: bool,
    scale_factor: f32,
    svg: &SvgRenderer,
) -> Result<Arc<RenderImage>, String> {
    rasterize_diagram_for_lightbox_view(
        src,
        raw,
        dark,
        LightboxRasterSpec::default_fit(scale_factor),
        svg,
    )
    .map(|d| d.render_image)
}
