//! GPU-native GPUI diagram cards (Mermaid + raw SVG) with async background rasterization,
//! byte- and frame-bounded LRU RenderImage cache, deterministic GPU atlas eviction, and fallback.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{
    AnyElement, App, ClipboardItem, Entity, FontWeight, ImageSource, ObjectFit, RenderImage,
    SharedString, ViewElement, Window, div, img, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::svg_safe::{MAX_DISPLAY_H, MAX_DISPLAY_W, rasterize_svg_bytes};
use super::{render_mermaid_svg, render_svg_diagram};
use crate::state::{LightboxImageItem, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const CACHE_CAP: usize = 24;
const MAX_FRAME_CACHE_CAP: usize = 64;
const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const BUDGET_ERR: &str = "Diagram memory budget reached for this view.";

type CacheKey = (u64, usize, bool, bool);
type Dropped = Vec<Arc<RenderImage>>;

#[derive(Clone)]
struct CachedDiagram {
    render_image: Arc<RenderImage>,
    width: f32,
    height: f32,
    byte_size: usize,
    kind: &'static str,
}

#[derive(Clone)]
enum EntryState {
    Pending,
    Ready(Result<CachedDiagram, String>),
}

impl EntryState {
    fn byte_size(&self) -> usize {
        if let Self::Ready(Ok(d)) = self {
            d.byte_size
        } else {
            0
        }
    }

    fn take_image(self) -> Option<Arc<RenderImage>> {
        if let Self::Ready(Ok(d)) = self {
            Some(d.render_image)
        } else {
            None
        }
    }
}

struct CachedEntry(CacheKey, u64, EntryState);

struct DiagramCache {
    entries: VecDeque<CachedEntry>,
    total_bytes: usize,
    frame_gen: u64,
    advance_scheduled: bool,
}

static DIAGRAM_CACHE: OnceLock<Mutex<DiagramCache>> = OnceLock::new();

fn cache_lock() -> &'static Mutex<DiagramCache> {
    DIAGRAM_CACHE.get_or_init(|| {
        Mutex::new(DiagramCache {
            entries: VecDeque::with_capacity(CACHE_CAP),
            total_bytes: 0,
            frame_gen: 1,
            advance_scheduled: false,
        })
    })
}

fn drop_all(images: Dropped, cx: &mut App) {
    for image in images {
        crate::editor::image_tab::drop_render_image(image, cx);
    }
}

impl DiagramCache {
    fn evict_prior(&mut self, cutoff: u64, max_len: usize, max_bytes: usize) -> Dropped {
        let mut dropped = Vec::new();
        while self.entries.len() > max_len || self.total_bytes > max_bytes {
            let need_bytes = self.entries.len() <= max_len;
            let pos = self.entries.iter().position(|e| {
                e.1 < cutoff
                    && !matches!(e.2, EntryState::Pending)
                    && (!need_bytes || e.2.byte_size() > 0)
            });
            let Some(pos) = pos else { break };
            if let Some(old) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.2.byte_size());
                if let Some(img) = old.2.take_image() {
                    dropped.push(img);
                }
            }
        }
        dropped
    }

    fn finish(&mut self, key: CacheKey, out: Result<CachedDiagram, String>) -> Dropped {
        let Some(pos) = self.entries.iter().position(|e| e.0 == key) else {
            return out.ok().map(|d| d.render_image).into_iter().collect();
        };
        let Some(old) = self.entries.remove(pos) else {
            return Vec::new();
        };
        self.total_bytes = self.total_bytes.saturating_sub(old.2.byte_size());
        let mut dropped: Dropped = old.2.take_image().into_iter().collect();
        let new_bytes = out.as_ref().map_or(0, |d| d.byte_size);
        if new_bytes <= MAX_CACHE_BYTES {
            let cap = CACHE_CAP.saturating_sub(1);
            dropped.extend(self.evict_prior(old.1, cap, MAX_CACHE_BYTES - new_bytes));
        }
        let final_out = match out {
            Ok(d) if self.total_bytes.saturating_add(d.byte_size) > MAX_CACHE_BYTES => {
                dropped.push(d.render_image);
                Err(BUDGET_ERR.into())
            }
            other => other,
        };
        let state = EntryState::Ready(final_out);
        self.total_bytes = self.total_bytes.saturating_add(state.byte_size());
        self.entries.push_back(CachedEntry(key, old.1, state));
        dropped
    }

    fn lookup_or_pend(&mut self, key: CacheKey) -> (bool, EntryState, bool, Dropped) {
        let gen_id = self.frame_gen;
        let sched = !std::mem::replace(&mut self.advance_scheduled, true);
        if let Some(idx) = self.entries.iter().position(|e| e.0 == key)
            && let Some(mut entry) = self.entries.remove(idx)
        {
            entry.1 = gen_id;
            let res = entry.2.clone();
            self.entries.push_back(entry);
            return (sched, res, false, Vec::new());
        }
        let dropped = self.evict_prior(gen_id, CACHE_CAP.saturating_sub(1), MAX_CACHE_BYTES);
        if self.entries.len() < MAX_FRAME_CACHE_CAP {
            self.entries
                .push_back(CachedEntry(key, gen_id, EntryState::Pending));
            (sched, EntryState::Pending, true, dropped)
        } else {
            let err = EntryState::Ready(Err(BUDGET_ERR.into()));
            (sched, err, false, dropped)
        }
    }
}

fn advance_frame_gen(cx: &mut App) {
    let dropped = {
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        let finished = st.frame_gen;
        st.frame_gen = st.frame_gen.wrapping_add(1);
        st.advance_scheduled = false;
        st.evict_prior(finished, CACHE_CAP, MAX_CACHE_BYTES)
    };
    drop_all(dropped, cx);
}

fn cached_diagram(
    src: &str,
    dark: bool,
    raw: bool,
    wb: &Entity<WorkbenchState>,
    cx: &mut App,
) -> EntryState {
    let mut h = DefaultHasher::new();
    src.hash(&mut h);
    let key = (h.finish(), src.len(), !raw && dark, raw);
    let (sched, result, spawn, dropped) = {
        let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
        st.lookup_or_pend(key)
    };
    drop_all(dropped, cx);
    if sched {
        cx.defer(advance_frame_gen);
    }
    if spawn {
        let (svg, owned, weak) = (cx.svg_renderer(), src.to_owned(), wb.downgrade());
        cx.spawn(async move |cx| {
            let out = cx
                .background_executor()
                .spawn(async move {
                    let d = if raw {
                        render_svg_diagram(&owned)?
                    } else {
                        render_mermaid_svg(&owned, dark)?
                    };
                    let (render_image, byte_size) =
                        rasterize_svg_bytes(&d.svg, d.width, d.height, &svg)?;
                    Ok::<_, String>(CachedDiagram {
                        render_image,
                        width: d.width,
                        height: d.height,
                        byte_size,
                        kind: d.kind,
                    })
                })
                .await;
            cx.update(|cx| {
                let mut st = cache_lock().lock().unwrap_or_else(|e| e.into_inner());
                let dropped = st.finish(key, out);
                drop(st);
                drop_all(dropped, cx);
                if let Some(entity) = weak.upgrade() {
                    entity.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }
    result
}

pub(super) fn copy_toast(
    text: String,
    toast: &'static str,
    st: Entity<WorkbenchState>,
    cx: &mut App,
) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    st.update(cx, |s, cx| {
        s.push_toast(toast, false);
        cx.notify();
    });
}

struct DiagramCard {
    id: String,
    source: String,
    is_raw_svg: bool,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for DiagramCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, raw) = (self.palette, self.is_raw_svg);
        let rendered = cached_diagram(&self.source, p.is_dark, raw, &self.state, cx);
        let badge = if raw { "SVG" } else { "Mermaid" };
        let kind_label = match &rendered {
            EntryState::Pending => "Rendering",
            EntryState::Ready(Ok(_)) if raw => "Vector",
            EntryState::Ready(Ok(e)) if e.kind == "Mermaid" => "Diagram",
            EntryState::Ready(Ok(e)) => e.kind,
            EntryState::Ready(Err(_)) => "Source",
        };
        let (copy_text, st_copy, st_expand) = (self.source.clone(), self.state.clone(), self.state);
        let toast = if raw {
            "Copied SVG source"
        } else {
            "Copied Mermaid source"
        };
        let cid = SharedString::from(format!("{}-copy", self.id));
        let btn = Button::new(cid).xsmall().ghost();
        let btn = btn.icon(IconName::Copy).label("Copy source");
        let copy_btn = btn.on_click(move |_, _, cx| {
            copy_toast(copy_text.clone(), toast, st_copy.clone(), cx);
        });
        let lb_entry = match &rendered {
            EntryState::Ready(Ok(e)) => Some(LightboxImageItem {
                label: format!("{badge} · {kind_label}"),
                caption: "Click outside or press Esc to close".to_owned(),
                data_url: None,
                resource: None,
                decoded: None,
                render_image: Some(e.render_image.clone()),
                diagram_source: Some(self.source.clone()),
            }),
            _ => None,
        };
        let expand_btn = lb_entry.clone().map(|item| {
            let (st_exp, eid) = (
                st_expand.clone(),
                SharedString::from(format!("{}-expand", self.id)),
            );
            Button::new(eid)
                .xsmall()
                .ghost()
                .icon(IconName::Maximize)
                .label("Expand")
                .on_click(move |_, _, cx| {
                    let it = item.clone();
                    st_exp.update(cx, |s, cx| s.open_lightbox(vec![it], 0, cx));
                })
        });
        let b_el = div()
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.accent_text)
            .child(badge);
        let k_el = div()
            .text_size(px(11.0))
            .text_color(p.text_muted)
            .child(kind_label);
        let title = h_flex().gap(px(6.0)).items_center().child(b_el).child(k_el);
        let actions = h_flex()
            .gap(px(4.0))
            .items_center()
            .when_some(expand_btn, |r, eb| r.child(eb))
            .child(copy_btn);
        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(p.hairline)
            .child(title)
            .child(actions);
        let body = match rendered {
            EntryState::Pending => div()
                .w_full()
                .h(px(96.0))
                .flex()
                .justify_center()
                .items_center()
                .text_xs()
                .text_color(p.text_muted)
                .child("Rendering diagram...")
                .into_any_element(),
            EntryState::Ready(Ok(entry)) => {
                const CHAT_COLUMN_DISPLAY_W: f32 = 680.0;
                let (w, h) = (entry.width.max(1.0), entry.height.max(1.0));
                let max_w = MAX_DISPLAY_W.min(CHAT_COLUMN_DISPLAY_W);
                let fit = (max_w / w).min(MAX_DISPLAY_H / h).min(1.0);
                let pic = img(ImageSource::Render(entry.render_image))
                    .w(px((w * fit).max(160.0)))
                    .h(px((h * fit).max(96.0)))
                    .max_w_full()
                    .object_fit(ObjectFit::Contain);
                let b = div()
                    .id(SharedString::from(format!("{}-canvas", self.id)))
                    .w_full()
                    .p(px(12.0))
                    .flex()
                    .justify_center()
                    .items_center()
                    .overflow_hidden()
                    .when_some(lb_entry, |el, item| {
                        let st_click = st_expand.clone();
                        el.cursor_pointer().on_click(move |_, _, cx| {
                            let it = item.clone();
                            st_click.update(cx, |s, cx| s.open_lightbox(vec![it], 0, cx));
                        })
                    });
                b.child(pic).into_any_element()
            }
            EntryState::Ready(Err(reason)) => {
                let c = div().w_full().p(px(10.0)).rounded(px(6.0));
                let c = c.bg(p.card).border_1().border_color(p.hairline);
                let c = c.font_family(MONO_FONT_FAMILY).text_xs();
                let c = c.text_color(p.text_secondary).child(self.source);
                let err = div().text_xs().text_color(p.text_muted).child(reason);
                let v = v_flex().w_full().gap(px(8.0)).p(px(10.0));
                v.child(err).child(c).into_any_element()
            }
        };
        let card = v_flex().w_full().rounded(px(10.0)).bg(p.subcard);
        let card = card.border_1().border_color(p.hairline).overflow_hidden();
        card.child(header).child(body)
    }
}

fn render_diagram_card(
    id: impl Into<String>,
    src: &str,
    raw: bool,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let card = DiagramCard {
        id: id.into(),
        source: src.to_owned(),
        is_raw_svg: raw,
        state,
        palette: *p,
    };
    ViewElement::new(card).into_any_element()
}

/// Renders a Mermaid diagram as a GPU-rasterized SVG card with header, copy action, and fallback.
pub fn render_mermaid_card(
    id: impl Into<String>,
    src: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    render_diagram_card(id, src, false, state, p)
}

/// Renders a raw fenced SVG diagram as a GPU-rasterized card with header, copy action, and fallback.
pub fn render_svg_card(
    id: impl Into<String>,
    src: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    render_diagram_card(id, src, true, state, p)
}
