//! Collapsible Comments drawer (`Open` & `Resolved` annotations with Resolve/Reopen, Edit, Delete)
//! and pure structured Markdown feedback formatters for `Send to Chat (N)`.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use super::{AnnotationItem, truncate_quote_preview};
use crate::theme::SagePalette;
use crate::ui::ghost_icon_button;

/// Composes crisp structured Markdown feedback for open artifact annotations, matching Sage's
/// pre-GPUI `artifactAnnotationContext` conventions with quoted anchors and annotation IDs.
///
/// Resolved annotations are excluded. Returns an empty string if no open annotations exist.
pub fn compose_annotations_feedback(
    artifact_title: &str,
    annotations: &[AnnotationItem],
) -> String {
    let open: Vec<&AnnotationItem> = annotations.iter().filter(|a| !a.is_resolved()).collect();
    if open.is_empty() {
        return String::new();
    }
    let heading_title = match artifact_title.trim() {
        "" => "Artifact",
        t => t,
    };
    let noun = if open.len() == 1 {
        "annotation"
    } else {
        "annotations"
    };
    let mut out = format!(
        "Review feedback on \"{heading_title}\" ({} open {noun}):\n",
        open.len()
    );
    for (idx, item) in open.iter().enumerate() {
        let mut meta = Vec::new();
        if let Some(v) = item.version {
            meta.push(format!("v{v}"));
        }
        if !item.anchor.trim().is_empty() {
            meta.push(item.anchor.trim().to_owned());
        }
        if !item.id.trim().is_empty() {
            meta.push(format!("id={}", item.id.trim()));
        }
        let tag = if meta.is_empty() {
            String::new()
        } else {
            format!(" [{}]", meta.join(" · "))
        };
        out.push_str(&format!("\n{}.{tag}\n", idx + 1));
        for line in item.quote.trim().lines() {
            out.push_str(&format!("> {line}\n"));
        }
        out.push_str(&format!("Comment: {}\n", item.comment.trim()));
    }
    out.push_str("\nPlease address these annotations and update the artifact accordingly.");
    out
}

/// Composes structured Markdown context for chat transcript quote annotations (`Annotation 1..N`).
///
/// Resolved annotations are excluded. Returns an empty string if no open annotations exist.
pub fn compose_transcript_quotes_feedback(annotations: &[AnnotationItem]) -> String {
    let open: Vec<&AnnotationItem> = annotations.iter().filter(|a| !a.is_resolved()).collect();
    if open.is_empty() {
        return String::new();
    }
    let mut out = String::from("Referenced transcript annotations:\n");
    for (idx, item) in open.iter().enumerate() {
        let anchor_suffix = match item.anchor.trim() {
            "" => String::new(),
            a => format!(" ({a})"),
        };
        out.push_str(&format!("\nAnnotation {}{anchor_suffix}:\n", idx + 1));
        for line in item.quote.trim().lines() {
            out.push_str(&format!("> {line}\n"));
        }
        out.push_str(&format!("Comment: {}\n", item.comment.trim()));
    }
    out
}

/// State inputs for rendering the collapsible Comments drawer.
pub struct AnnotationPanelProps<'a> {
    pub id_prefix: &'a str,
    pub collapsed: bool,
    pub show_resolved: bool,
    pub annotations: &'a [AnnotationItem],
    /// Empty-state guidance; must name a way to comment that the host surface actually offers.
    pub empty_hint: &'a str,
    pub editing_id: Option<&'a str>,
    pub edit_input: Option<&'a Entity<InputState>>,
    /// Comment focused from its inline highlight mark (accent border).
    pub focused_id: Option<&'a str>,
}

pub type PanelActionFn = Rc<dyn Fn(&mut Window, &mut App)>;
pub type PanelItemActionFn = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// Action callbacks wired by the host surface (Artifact pane or Chat pane).
pub struct AnnotationPanelCallbacks {
    pub on_toggle_collapse: PanelActionFn,
    pub on_toggle_show_resolved: PanelActionFn,
    pub on_toggle_resolve: PanelItemActionFn,
    pub on_start_edit: PanelItemActionFn,
    pub on_save_edit: PanelItemActionFn,
    pub on_cancel_edit: PanelActionFn,
    pub on_delete: PanelItemActionFn,
    pub on_send_to_chat: PanelActionFn,
}

/// Renders the clean, collapsible Comments drawer with open/resolved groups, inline edit,
/// Resolve/Reopen toggles, Delete, and `Send to Chat (N)` (hidden when open count is 0).
pub fn render_annotation_panel(
    props: &AnnotationPanelProps<'_>,
    p: &SagePalette,
    cb: AnnotationPanelCallbacks,
) -> AnyElement {
    let (resolved, open): (Vec<&AnnotationItem>, Vec<&AnnotationItem>) =
        props.annotations.iter().partition(|a| a.is_resolved());
    let (open_n, resolved_n, pfx) = (open.len(), resolved.len(), props.id_prefix);
    let (toggle_cb, send_cb, hover) = (
        Rc::clone(&cb.on_toggle_collapse),
        Rc::clone(&cb.on_send_to_chat),
        p.row_hover,
    );
    let chevron = chevron_icon(!props.collapsed);

    let header = h_flex()
        .w_full()
        .h(px(36.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .justify_between()
        .bg(p.subcard)
        .border_t_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .id(SharedString::from(format!("{pfx}-ann-panel-toggle")))
                .gap(px(6.0))
                .items_center()
                .cursor_pointer()
                .px(px(4.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| (toggle_cb)(win, cx))
                .child(Icon::new(chevron).size(px(13.0)).text_color(p.text_muted))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child("Comments"),
                )
                .when(open_n > 0, |row| {
                    row.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded_full()
                            .bg(p.accent_surface)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent_text)
                            .child(format!("{open_n}")),
                    )
                })
                .when(resolved_n > 0, |row| {
                    row.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(p.text_muted)
                            .child(format!("· {resolved_n} resolved")),
                    )
                }),
        )
        .when(open_n > 0, |row| {
            row.child(
                Button::new(SharedString::from(format!("{pfx}-ann-send")))
                    .xsmall()
                    .primary()
                    .icon(IconName::ArrowUp)
                    .label(format!("Send to Chat ({open_n})"))
                    .on_click(move |_, win, cx| (send_cb)(win, cx)),
            )
        });

    let mut panel = v_flex().w_full().bg(p.card).child(header);
    if props.collapsed {
        return panel.into_any_element();
    }

    let mut body = v_flex().w_full().p(px(10.0)).gap(px(8.0));
    if open.is_empty() && resolved.is_empty() {
        body = body.child(
            div()
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child(props.empty_hint.to_owned()),
        );
    } else {
        for item in open {
            body = body.child(render_annotation_card(props, item, p, &cb));
        }
        if !resolved.is_empty() {
            let toggle_res = Rc::clone(&cb.on_toggle_show_resolved);
            let res_icon = chevron_icon(props.show_resolved);
            body = body.child(
                h_flex()
                    .id(SharedString::from(format!("{pfx}-ann-resolved-hdr")))
                    .gap(px(5.0))
                    .items_center()
                    .pt(px(4.0))
                    .cursor_pointer()
                    .on_click(move |_, win, cx| (toggle_res)(win, cx))
                    .child(Icon::new(res_icon).size(px(12.0)).text_color(p.text_muted))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_muted)
                            .child(format!("Resolved ({resolved_n})")),
                    ),
            );
            if props.show_resolved {
                for item in resolved {
                    body = body.child(render_annotation_card(props, item, p, &cb));
                }
            }
        }
    }
    panel = panel.child(body);
    panel.into_any_element()
}

fn render_annotation_card(
    props: &AnnotationPanelProps<'_>,
    item: &AnnotationItem,
    p: &SagePalette,
    cb: &AnnotationPanelCallbacks,
) -> AnyElement {
    let (pfx, resolved) = (props.id_prefix, item.is_resolved());
    let is_editing = props.editing_id == Some(item.id.as_str());
    let focused = props.focused_id == Some(item.id.as_str());
    let quote_preview = truncate_quote_preview(&item.quote, 120);
    let (id_res, id_edit, id_save, id_del) = (
        item.id.clone(),
        item.id.clone(),
        item.id.clone(),
        item.id.clone(),
    );
    let (res_cb, edit_cb, save_cb, cancel_cb, del_cb) = (
        Rc::clone(&cb.on_toggle_resolve),
        Rc::clone(&cb.on_start_edit),
        Rc::clone(&cb.on_save_edit),
        Rc::clone(&cb.on_cancel_edit),
        Rc::clone(&cb.on_delete),
    );
    let (res_icon, res_lbl) = if resolved {
        (IconName::Undo2, "Reopen")
    } else {
        (IconName::CircleCheck, "Resolve")
    };

    let actions = h_flex()
        .items_center()
        .gap(px(4.0))
        .child(
            ghost_btn(format!("{pfx}-ann-resolve-{}", item.id), res_lbl)
                .icon(res_icon)
                .on_click(move |_, win, cx| (res_cb)(id_res.clone(), win, cx)),
        )
        .when(!is_editing, |row| {
            row.child(
                ghost_btn(format!("{pfx}-ann-edit-{}", item.id), "Edit")
                    .on_click(move |_, win, cx| (edit_cb)(id_edit.clone(), win, cx)),
            )
        })
        .child(
            ghost_icon_button(
                format!("{pfx}-ann-del-{}", item.id),
                IconName::Delete,
                "Delete comment",
            )
            .on_click(move |_, win, cx| (del_cb)(id_del.clone(), win, cx)),
        );

    let body_el: AnyElement = if is_editing && let Some(input) = props.edit_input {
        v_flex()
            .w_full()
            .gap(px(6.0))
            .child(
                div()
                    .w_full()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(p.composer)
                    .border_1()
                    .border_color(p.accent)
                    .child(Input::new(input).small().appearance(false)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(4.0))
                    .child(
                        ghost_btn(format!("{pfx}-ann-edit-cancel-{}", item.id), "Cancel")
                            .on_click(move |_, win, cx| (cancel_cb)(win, cx)),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "{pfx}-ann-edit-save-{}",
                            item.id
                        )))
                        .xsmall()
                        .primary()
                        .label("Save")
                        .on_click(move |_, win, cx| (save_cb)(id_save.clone(), win, cx)),
                    ),
            )
            .into_any_element()
    } else {
        div()
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .text_size(px(12.0))
            .text_color(if resolved {
                p.text_muted
            } else {
                p.text_primary
            })
            .child(item.comment.clone())
            .into_any_element()
    };

    let meta = h_flex()
        .gap(px(5.0))
        .items_center()
        .when(!item.anchor.trim().is_empty(), |row| {
            row.child(
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(p.accent_surface)
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.accent_text)
                    .child(item.anchor.clone()),
            )
        })
        .when(resolved, |row| {
            row.child(
                div()
                    .text_size(px(10.0))
                    .text_color(p.success)
                    .child("Resolved"),
            )
        });

    v_flex()
        .id(SharedString::from(format!("{pfx}-ann-card-{}", item.id)))
        .w_full()
        .p(px(9.0))
        .gap(px(6.0))
        .rounded(px(9.0))
        .bg(p.subcard)
        .border_1()
        .when(focused, |card| {
            card.debug_selector(|| "ann-focused-card".into())
        })
        .border_color(if focused {
            p.accent
        } else if resolved {
            p.hairline
        } else {
            p.hairline_strong
        })
        .when(resolved, |card| card.opacity(0.76))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(meta)
                .child(actions),
        )
        .child(
            div()
                .w_full()
                .pl(px(8.0))
                .border_l_2()
                .border_color(if resolved {
                    p.hairline_strong
                } else {
                    p.accent
                })
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .child(format!("“{quote_preview}”")),
        )
        .child(body_el)
        .into_any_element()
}

fn ghost_btn(id: String, label: &'static str) -> Button {
    Button::new(SharedString::from(id))
        .xsmall()
        .ghost()
        .label(label)
}

fn chevron_icon(expanded: bool) -> IconName {
    if expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    }
}
