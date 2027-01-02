//! Hover `+ Comment`, right-click block targeting, comment count badges, and selectable prose
//! helpers for native GPUI widget artifacts.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ElementId, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, Role,
    ScrollHandle, SharedString, Window, div, prelude::*, px,
};
use gpui_component::h_flex;
use gpui_component::tooltip::Tooltip;
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::widget_spec::{TextStyle, WidgetNode, WidgetSpec};

use sage_gpui_core::agent_shared::marks::{AnnotationMarks, marks_in_parts};
use sage_gpui_core::agent_shared::quote_places::places_in_parts;
use sage_gpui_core::agent_shared::selection_scope::SelectionCaptureCallback;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{tinted_icon, words};

use super::state::WidgetLocalState;

#[derive(Debug, Clone)]
pub struct WidgetBlockHit {
    pub block_kind: &'static str,
    pub path: String,
    pub label: String,
    pub quote: String,
    pub position: Point<Pixels>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotatedWidgetBlock {
    pub id: String,
    pub path: String,
    pub comment: String,
}

pub type OnWidgetBlockAnnotate = Rc<dyn Fn(WidgetBlockHit, &mut Window, &mut App)>;
pub type OnWidgetBlockFocus = Rc<dyn Fn(String, &mut Window, &mut App)>;
pub type WidgetMarkdownRenderer = Rc<
    dyn Fn(
        ElementId,
        String,
        ScrollHandle,
        AnnotationMarks,
        SelectionCaptureCallback,
    ) -> AnyElement,
>;

#[derive(Clone)]
pub struct WidgetAnnotationHooks {
    pub annotated_blocks: Arc<Vec<AnnotatedWidgetBlock>>,
    pub text_marks: AnnotationMarks,
    pub scroll: ScrollHandle,
    pub on_selection: SelectionCaptureCallback,
    pub on_annotate_block: OnWidgetBlockAnnotate,
    pub on_focus: OnWidgetBlockFocus,
    pub render_markdown: WidgetMarkdownRenderer,
}

pub(super) struct WidgetBlockMeta<'a> {
    pub(super) block_kind: &'static str,
    pub(super) path: &'a str,
    pub(super) label: String,
    pub(super) quote: String,
}

pub(super) struct WidgetTextSlots {
    parts: Rc<[String]>,
    part_marks: Vec<AnnotationMarks>,
    cursor: Cell<usize>,
}

impl WidgetTextSlots {
    pub(super) fn from_spec(
        spec: &WidgetSpec,
        local: &WidgetLocalState,
        hooks: &WidgetAnnotationHooks,
    ) -> Self {
        let mut parts = Vec::new();
        if let Some(title) = &spec.title {
            parts.push(title.clone());
        }
        if let Some(subtitle) = &spec.subtitle {
            parts.push(subtitle.clone());
        }
        collect_node_texts(&spec.root, "0", local, &mut parts);
        let parts: Rc<[String]> = parts.into();
        let part_marks = marks_in_parts(&hooks.text_marks, &parts);
        Self {
            parts,
            part_marks,
            cursor: Cell::new(0),
        }
    }

    pub(super) fn next_slot(
        &self,
        on_selection: &SelectionCaptureCallback,
    ) -> (AnnotationMarks, SelectionCaptureCallback) {
        let part = self.cursor.get();
        self.cursor.set(part.saturating_add(1));
        let marks = self
            .part_marks
            .get(part)
            .cloned()
            .unwrap_or_else(|| AnnotationMarks {
                marks: Arc::new(Vec::new()),
                on_click: Arc::new(|_, _, _| {}),
            });
        let (parts, report) = (Rc::clone(&self.parts), Rc::clone(on_selection));
        let wrapped: SelectionCaptureCallback = Rc::new(move |mut cap, window, cx| {
            if let Some(c) = cap.as_mut() {
                let place = (part, c.occurrence.unwrap_or(0));
                let mut places = places_in_parts(&parts, &c.selected_text).into_iter();
                c.occurrence = places.position(|known| known == place);
            }
            report(cap, window, cx);
        });
        (marks, wrapped)
    }
}

pub(super) struct WidgetAnnotations<'a> {
    pub(super) hooks: &'a WidgetAnnotationHooks,
    pub(super) slots: WidgetTextSlots,
}

impl<'a> WidgetAnnotations<'a> {
    pub(super) fn new(
        spec: &WidgetSpec,
        local: &WidgetLocalState,
        hooks: &'a WidgetAnnotationHooks,
    ) -> Self {
        Self {
            hooks,
            slots: WidgetTextSlots::from_spec(spec, local, hooks),
        }
    }

    pub(super) fn next_selectable_text(
        &self,
        id: impl Into<ElementId>,
        markdown: String,
    ) -> AnyElement {
        let (part_marks, on_selection) = self.slots.next_slot(&self.hooks.on_selection);
        render_selectable_widget_text(id, markdown, self.hooks, part_marks, on_selection)
    }
}

fn collect_node_texts(
    node: &WidgetNode,
    path: &str,
    local: &WidgetLocalState,
    out: &mut Vec<String>,
) {
    match node {
        WidgetNode::Stack { children, .. } | WidgetNode::Grid { children, .. } => {
            for (idx, child) in children.iter().enumerate() {
                collect_node_texts(child, &format!("{path}.{idx}"), local, out);
            }
        }
        WidgetNode::Card {
            subtitle, children, ..
        } => {
            if let Some(text) = subtitle {
                out.push(text.clone());
            }
            for (idx, child) in children.iter().enumerate() {
                collect_node_texts(child, &format!("{path}.{idx}"), local, out);
            }
        }
        WidgetNode::Tabs { tabs, default_tab } => {
            let chosen = local.open_tabs.get(path).copied();
            let open = chosen
                .unwrap_or(*default_tab)
                .min(tabs.len().saturating_sub(1));
            if let Some(tab) = tabs.get(open) {
                for (idx, child) in tab.children.iter().enumerate() {
                    collect_node_texts(child, &format!("{path}.t{open}.{idx}"), local, out);
                }
            }
        }
        WidgetNode::Text { content, .. } => out.push(content.clone()),
        _ => {}
    }
}

pub(super) fn widget_text_block_kind(style: TextStyle) -> &'static str {
    match style {
        TextStyle::Heading => "Section",
        TextStyle::Body | TextStyle::Muted | TextStyle::Mono => "Callout",
    }
}

pub(super) fn text_excerpt(content: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for word in content.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.chars().take(max_chars).collect()
}

pub fn render_selectable_widget_text(
    id: impl Into<ElementId>,
    markdown: String,
    hooks: &WidgetAnnotationHooks,
    part_marks: AnnotationMarks,
    on_selection: SelectionCaptureCallback,
) -> AnyElement {
    (hooks.render_markdown)(
        id.into(),
        markdown,
        hooks.scroll.clone(),
        part_marks,
        on_selection,
    )
}

fn block_group(artifact_id: &str, path: &str) -> SharedString {
    SharedString::from(format!("w-blk-{artifact_id}-{path}"))
}

pub(super) fn comment_action_bar(
    artifact_id: &str,
    meta: &WidgetBlockMeta<'_>,
    hooks: &WidgetAnnotationHooks,
    floating: bool,
    p: SagePalette,
) -> AnyElement {
    let matching: Vec<&AnnotatedWidgetBlock> = hooks
        .annotated_blocks
        .iter()
        .filter(|note| note.path == meta.path)
        .collect();
    let count = matching.len();
    let first_id = matching.first().map(|note| note.id.clone());
    let group = block_group(artifact_id, meta.path);

    let count_pill = first_id.map(|id| {
        let on_focus = Rc::clone(&hooks.on_focus);
        let path_sel = meta.path.to_owned();
        h_flex()
            .id(SharedString::from(format!(
                "widget-comment-count-{artifact_id}-{path_sel}"
            )))
            .debug_selector(move || format!("widget-comment-count-{path_sel}"))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("View {count} block comments")))
            .h(px(20.0))
            .px(px(5.0))
            .gap(px(3.0))
            .items_center()
            .rounded(px(5.0))
            .bg(p.accent_surface)
            .text_size(ui_px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.accent_text)
            .cursor_pointer()
            .hover(move |s| s.bg(p.accent).text_color(p.text_inverse))
            .tooltip(|window, cx| Tooltip::new("View block comments").build(window, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                (on_focus)(id.clone(), window, cx);
            })
            .child(tinted_icon(AssetIcon::MessageSquare, 10.5, p.accent_text))
            .child(count.to_string())
    });

    let on_annotate = Rc::clone(&hooks.on_annotate_block);
    let path_sel = meta.path.to_owned();
    let hit_kind = meta.block_kind;
    let hit_path = meta.path.to_owned();
    let hit_label = meta.label.clone();
    let hit_quote = meta.quote.clone();
    let show_word = floating && count == 0;
    let add_btn = h_flex()
        .id(SharedString::from(format!(
            "widget-comment-{artifact_id}-{path_sel}"
        )))
        .debug_selector(move || format!("widget-comment-{path_sel}"))
        .role(Role::Button)
        .aria_label(SharedString::from("Comment on this block"))
        .h(px(20.0))
        .px(px(if show_word { 6.0 } else { 4.0 }))
        .gap(px(3.0))
        .items_center()
        .rounded(px(5.0))
        .text_size(ui_px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_secondary)
        .cursor_pointer()
        .hover(move |s| s.bg(p.row_hover).text_color(p.text_primary))
        .tooltip(|window, cx| Tooltip::new("Comment on this block").build(window, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            (on_annotate)(
                WidgetBlockHit {
                    block_kind: hit_kind,
                    path: hit_path.clone(),
                    label: hit_label.clone(),
                    quote: hit_quote.clone(),
                    position: ev.position(),
                },
                window,
                cx,
            );
        })
        .child(tinted_icon(AssetIcon::Plus, 10.5, p.text_secondary))
        .when(show_word, |el| {
            el.child(words(10.5, p.text_secondary, "Comment"))
        });

    let bar = if floating {
        h_flex()
            .absolute()
            .top(px(4.0))
            .right(px(4.0))
            .p(px(2.0))
            .gap(px(2.0))
            .items_center()
            .rounded(px(6.0))
            .bg(p.popover)
            .border_1()
            .border_color(p.hairline_strong)
            .shadow_sm()
    } else {
        h_flex().flex_shrink_0().items_center().gap(px(3.0))
    };
    bar.when(count == 0, |bar| {
        bar.invisible().group_hover(group, |s| s.visible())
    })
    .children(count_pill)
    .child(add_btn)
    .into_any_element()
}

pub(super) fn wrap_commentable_block(
    artifact_id: &str,
    meta: WidgetBlockMeta<'_>,
    hooks: &WidgetAnnotationHooks,
    inline_actions: bool,
    content: impl IntoElement,
    p: SagePalette,
) -> AnyElement {
    let group = block_group(artifact_id, meta.path);
    let path_sel = meta.path.to_owned();
    let overlay = (!inline_actions).then(|| comment_action_bar(artifact_id, &meta, hooks, true, p));
    let hit_kind = meta.block_kind;
    let hit_path = meta.path.to_owned();
    let hit_label = meta.label;
    let hit_quote = meta.quote;
    let on_annotate = Rc::clone(&hooks.on_annotate_block);
    div()
        .id(SharedString::from(format!(
            "widget-blk-{artifact_id}-{path_sel}"
        )))
        .debug_selector(move || format!("widget-blk-{path_sel}"))
        .group(group)
        .relative()
        .w_full()
        .min_w_0()
        .on_mouse_down(
            MouseButton::Right,
            move |ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                (on_annotate)(
                    WidgetBlockHit {
                        block_kind: hit_kind,
                        path: hit_path.clone(),
                        label: hit_label.clone(),
                        quote: hit_quote.clone(),
                        position: ev.position,
                    },
                    window,
                    cx,
                );
            },
        )
        .child(content)
        .children(overlay)
        .into_any_element()
}
