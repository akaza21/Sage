//! GPU-native GPUI Mermaid diagram card with LRU RenderImage cache, deterministic GPU eviction,
//! and cached error fallback.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{
    AnyElement, App, ClipboardItem, Entity, FontWeight, Image, ImageFormat, ImageSource, ObjectFit,
    RenderImage, SharedString, ViewElement, Window, div, img, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::text::TextView;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::{MarkdownSegment, render_mermaid_svg};
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const CACHE_CAP: usize = 24;
const MAX_FRAME_CACHE_CAP: usize = 64;

#[derive(Clone)]
struct CachedDiagram {
    render_image: Arc<RenderImage>,
    width: f32,
    height: f32,
    kind: &'static str,
}

#[derive(Clone)]
struct CachedEntry {
    hash: u64,
    len: usize,
    dark: bool,
    last_used_gen: u64,
    outcome: Result<CachedDiagram, String>,
}

struct DiagramCache {
    entries: VecDeque<CachedEntry>,
    frame_gen: u64,
    advance_scheduled: bool,
}

static DIAGRAM_CACHE: OnceLock<Mutex<DiagramCache>> = OnceLock::new();

fn cache_lock() -> &'static Mutex<DiagramCache> {
    DIAGRAM_CACHE.get_or_init(|| {
        Mutex::new(DiagramCache {
            entries: VecDeque::with_capacity(CACHE_CAP),
            frame_gen: 1,
            advance_scheduled: false,
        })
    })
}

fn advance_frame_gen(cx: &mut App) {
    let mut dropped = Vec::new();
    {
        let mut state = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        let finished_gen = state.frame_gen;
        state.frame_gen = state.frame_gen.wrapping_add(1);
        state.advance_scheduled = false;
        while state.entries.len() > CACHE_CAP {
            let Some(pos) = state
                .entries
                .iter()
                .position(|e| e.last_used_gen < finished_gen)
            else {
                break;
            };
            if let Some(old) = state.entries.remove(pos)
                && let Ok(diag) = old.outcome
            {
                dropped.push(diag.render_image);
            }
        }
    }
    for img in dropped {
        crate::editor::image_tab::drop_render_image(img, cx);
    }
}

fn hash_source(source: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    hasher.finish()
}

fn cached_diagram(source: &str, dark: bool, cx: &mut App) -> Result<CachedDiagram, String> {
    let hash = hash_source(source);
    let len = source.len();
    let (current_gen, schedule_advance, hit) = {
        let mut state = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        let frame_gen = state.frame_gen;
        let sched = !state.advance_scheduled;
        if sched {
            state.advance_scheduled = true;
        }
        let hit = state
            .entries
            .iter()
            .position(|e| e.hash == hash && e.len == len && e.dark == dark)
            .and_then(|idx| state.entries.remove(idx))
            .map(|mut entry| {
                entry.last_used_gen = frame_gen;
                let res = entry.outcome.clone();
                state.entries.push_back(entry);
                res
            });
        (frame_gen, sched, hit)
    };
    if schedule_advance {
        cx.defer(advance_frame_gen);
    }
    if let Some(res) = hit {
        return res;
    }

    let outcome = match render_mermaid_svg(source, dark) {
        Ok(diag) => Image::from_bytes(ImageFormat::Svg, diag.svg)
            .to_image_data(cx.svg_renderer())
            .map(|render_image| CachedDiagram {
                render_image,
                width: diag.width,
                height: diag.height,
                kind: diag.kind,
            })
            .map_err(|err| format!("Failed to rasterize Mermaid SVG: {err}")),
        Err(err) => Err(err),
    };

    let mut evicted: Option<Arc<RenderImage>> = None;
    let final_outcome = {
        let mut state = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(idx) = state
            .entries
            .iter()
            .position(|e| e.hash == hash && e.len == len && e.dark == dark)
            && let Some(mut existing) = state.entries.remove(idx)
        {
            existing.last_used_gen = current_gen;
            let res = existing.outcome.clone();
            state.entries.push_back(existing);
            if let Ok(dup) = outcome {
                evicted = Some(dup.render_image);
            }
            res
        } else {
            // Evict only entries from earlier frames so a frame with >24 diagrams never thrashes.
            if state.entries.len() >= CACHE_CAP
                && let Some(pos) = state
                    .entries
                    .iter()
                    .position(|e| e.last_used_gen < current_gen)
                && let Some(old) = state.entries.remove(pos)
                && let Ok(old_diag) = old.outcome
            {
                evicted = Some(old_diag.render_image);
            }
            if state.entries.len() < MAX_FRAME_CACHE_CAP {
                state.entries.push_back(CachedEntry {
                    hash,
                    len,
                    dark,
                    last_used_gen: current_gen,
                    outcome: outcome.clone(),
                });
                outcome
            } else {
                if let Ok(extra) = outcome {
                    evicted = Some(extra.render_image);
                }
                Err("Diagram display limit reached for this view (max 64).".into())
            }
        }
    };

    if let Some(old_image) = evicted {
        crate::editor::image_tab::drop_render_image(old_image, cx);
    }
    final_outcome
}

/// Returns `true` when split Markdown contains at least one fenced Mermaid diagram block.
pub fn has_mermaid_blocks(segments: &[MarkdownSegment]) -> bool {
    segments
        .iter()
        .any(|s| matches!(s, MarkdownSegment::Mermaid(_)))
}

struct MermaidCard {
    id: String,
    source: String,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for MermaidCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = self.palette;
        let rendered = cached_diagram(&self.source, palette.is_dark, cx);
        let kind_label = match &rendered {
            Ok(entry) => entry.kind,
            Err(_) => "Source",
        };
        let copy_text = self.source.clone();
        let st_copy = self.state;
        let copy_btn = Button::new(SharedString::from(format!("{}-copy", self.id)))
            .xsmall()
            .ghost()
            .icon(IconName::Copy)
            .label("Copy source")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                st_copy.update(cx, |s, cx| {
                    s.push_toast("Copied Mermaid source", false);
                    cx.notify();
                });
            });

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.accent_text)
                            .child("Mermaid"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child(kind_label),
                    ),
            )
            .child(copy_btn);

        let body = match rendered {
            Ok(entry) => {
                let disp_w = entry.width.clamp(160.0, 960.0);
                let disp_h = entry.height.clamp(96.0, 560.0);
                div()
                    .w_full()
                    .p(px(12.0))
                    .flex()
                    .justify_center()
                    .items_center()
                    .overflow_hidden()
                    .child(
                        img(ImageSource::Render(entry.render_image))
                            .w(px(disp_w))
                            .h(px(disp_h))
                            .max_w_full()
                            .object_fit(ObjectFit::Contain),
                    )
                    .into_any_element()
            }
            Err(reason) => v_flex()
                .w_full()
                .gap(px(8.0))
                .p(px(10.0))
                .child(div().text_xs().text_color(palette.text_muted).child(reason))
                .child(
                    div()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(6.0))
                        .bg(palette.card)
                        .border_1()
                        .border_color(palette.hairline)
                        .font_family(MONO_FONT_FAMILY)
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(self.source),
                )
                .into_any_element(),
        };

        v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(palette.subcard)
            .border_1()
            .border_color(palette.hairline)
            .overflow_hidden()
            .child(header)
            .child(body)
    }
}

/// Renders a Mermaid diagram as a GPU-rasterized SVG card with header, copy action, and fallback.
pub fn render_mermaid_card(
    id_prefix: impl Into<String>,
    source: &str,
    state: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    ViewElement::new(MermaidCard {
        id: id_prefix.into(),
        source: source.to_owned(),
        state,
        palette: *palette,
    })
    .into_any_element()
}

/// Renders segmented Markdown prose + inline Mermaid diagram cards with optional copy footer.
pub fn render_markdown_with_mermaid(
    id_prefix: &str,
    segments: Vec<MarkdownSegment>,
    copy_source: Option<String>,
    hl: (bool, bool),
    state: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let (is_match, is_active) = hl;
    let mut body = v_flex()
        .w_full()
        .gap(px(10.0))
        .when(is_match, |d| {
            d.px(px(10.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .border_color(palette.accent)
        })
        .when(is_active, |d| d.border_2())
        .when(is_match && !is_active, |d| d.border_1());

    for (idx, seg) in segments.into_iter().enumerate() {
        match seg {
            MarkdownSegment::Prose(md) => {
                body = body.child(
                    div()
                        .w_full()
                        .text_size(px(14.0))
                        .line_height(px(23.0))
                        .text_color(palette.text_body)
                        .child(
                            TextView::markdown(
                                SharedString::from(format!("{id_prefix}-p{idx}")),
                                md,
                            )
                            .selectable(true),
                        ),
                );
            }
            MarkdownSegment::Mermaid(src) => {
                body = body.child(render_mermaid_card(
                    format!("{id_prefix}-m{idx}"),
                    &src,
                    state.clone(),
                    palette,
                ));
            }
        }
    }

    let mut wrap = v_flex().w_full().gap(px(6.0)).child(body);
    if let Some(full_text) = copy_source {
        let st_copy = state;
        let copy = Button::new(SharedString::from(format!("{id_prefix}-copy-all")))
            .icon(IconName::Copy)
            .ghost()
            .xsmall()
            .compact()
            .tooltip("Copy response")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(full_text.clone()));
                st_copy.update(cx, |s, cx| {
                    s.push_toast("Copied response", false);
                    cx.notify();
                });
            });
        wrap = wrap.child(h_flex().gap(px(6.0)).items_center().child(copy));
    }
    wrap.into_any_element()
}
