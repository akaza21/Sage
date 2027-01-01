use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Selectable as _, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::loading::loading_line;
use sage_gpui_core::theme::{SagePalette, ui_px};

use super::AgentRightPane;
use super::artifact_model::{
    ARTIFACT_HEADER_HEIGHT_PX, ArtifactMenuKind, ArtifactOrigin, ArtifactViewMode,
    artifact_kind_icon, workspace_resource_for_artifact,
};
use super::artifacts::ChatArtifact;
use sage_gpui_core::ui::{
    Labeled as _, SegmentSize, ghost_icon_button, segment_pill, segmented_bar, tinted_icon, words,
};

pub(super) struct ArtifactHeader {
    pub(super) show_diff: bool,
    pub(super) show_toc: bool,
    pub(super) version_label: Option<String>,
    pub(super) can_reset: bool,
    pub(super) send_label: Option<String>,
    is_dirty: bool,
    comments: usize,
}

impl ArtifactHeader {
    pub(super) fn new(
        pane: &AgentRightPane,
        sel: &ChatArtifact,
        chat_id: &str,
        version: u32,
    ) -> Self {
        let draft = pane.artifact_editor.draft_for(chat_id, &sel.id);
        let is_dirty = draft.is_some_and(|d| d.is_dirty());
        let comments = pane.open_comments_on(&sel.id);
        let version = version.max(1);
        let has_versions = sel.version_count.max(version) > 1;
        Self {
            show_diff: is_dirty || has_versions,
            show_toc: matches!(sel.lang.as_str(), "markdown" | "md")
                || matches!(sel.kind, "Doc" | "Plan" | "Note" | "Markdown"),
            version_label: has_versions.then(|| format!("v{version}")),
            can_reset: draft.is_some_and(|d| d.has_feedback()),
            send_label: match comments {
                0 => is_dirty.then(|| "Send to Chat".to_owned()),
                count => Some(format!("Send to Chat ({count})")),
            },
            is_dirty,
            comments,
        }
    }
}

pub(super) fn render_artifact_header(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    header: &ArtifactHeader,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    h_flex()
        .id("rp-art-header")
        .w_full()
        .h(px(ARTIFACT_HEADER_HEIGHT_PX))
        .flex_shrink_0()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .border_b_1()
        .border_color(p.hairline)
        .bg(p.subcard)
        .child(render_title(pane, sel, header, p, cx))
        .child(match sel.origin {
            ArtifactOrigin::Writing { .. } => {
                let label = if sel.version_count >= 2 || sel.version >= 2 {
                    format!("v{} Updating…", sel.version.max(2))
                } else {
                    "Creating…".to_owned()
                };
                loading_line("rp-art-writing", label, p).into_any_element()
            }
            _ => render_header_controls(pane, sel, header, p, cx),
        })
        .into_any_element()
}

fn render_title(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    header: &ArtifactHeader,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    let icon = artifact_kind_icon(sel.kind, &sel.lang);
    let title = h_flex()
        .debug_selector(|| "rp-art-title".into())
        .min_w(px(TITLE_MIN_W))
        .flex_shrink(1.0)
        .h(px(28.0))
        .px(px(7.0))
        .gap(px(6.0))
        .child(tinted_icon(icon, 13.5, p.accent_text).flex_shrink_0())
        .child(
            words(12.5, p.text_primary, sel.title.clone())
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM),
        );
    let versions_open = pane.artifact_editor.open_menu == Some(ArtifactMenuKind::Versions);
    let folded = header_tier(pane) == HeaderTier::UltraCompact;
    let version = header.version_label.clone().filter(|_| !folded);
    let version = version.map(|label| {
        h_flex()
            .id("rp-art-version-pill")
            .debug_selector(|| "rp-art-version-pill".into())
            .h(px(22.0))
            .px(px(6.0))
            .gap(px(3.0))
            .rounded(px(5.0))
            .flex_shrink_0()
            .bg(if versions_open {
                p.row_selected
            } else {
                p.card
            })
            .border_1()
            .border_color(p.hairline)
            .text_size(ui_px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_secondary)
            .cursor_pointer()
            .hover(|h| h.bg(p.row_hover).text_color(p.text_primary))
            .labeled("Version history")
            .on_click(cx.listener(|t, _, win, cx| {
                cx.stop_propagation();
                t.toggle_artifact_menu(ArtifactMenuKind::Versions, win, cx);
            }))
            .child(label)
            .child(tinted_icon(IconName::ChevronDown, 10.0, p.text_muted))
    });
    h_flex()
        .flex_1()
        .min_w(px(TITLE_MIN_W))
        .gap(px(8.0))
        .child(title)
        .children(version)
}

fn render_mode_segment(
    pane: &AgentRightPane,
    show_diff: bool,
    is_dirty: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    use ArtifactViewMode as M;
    let cur = pane.artifact_editor.mode;
    let icon_only = header_tier(pane) == HeaderTier::UltraCompact;
    let modes = [
        ("rp-art-mode-preview", M::Preview, "Preview", AssetIcon::Eye),
        ("rp-art-mode-code", M::Code, "Code", AssetIcon::CodeXml),
        ("rp-art-mode-diff", M::Diff, "Diff", AssetIcon::FileDiff),
    ];
    let pills = modes
        .into_iter()
        .filter(|(_, mode, ..)| show_diff || *mode != M::Diff)
        .map(|(id, mode, label, icon)| {
            let click = cx.listener(move |t, _, _, cx| t.set_artifact_mode(mode, cx));
            let pill = if icon_only {
                icon_mode_pill(id, icon, label, cur == mode, p).on_click(click)
            } else {
                segment_pill(
                    id,
                    label,
                    None,
                    cur == mode,
                    SegmentSize::Compact,
                    *p,
                    click,
                )
            };
            pill.when(is_dirty && mode != M::Preview, |d| {
                d.child(div().size(px(5.0)).rounded_full().bg(p.accent))
            })
        });
    segmented_bar(*p)
        .flex_nowrap()
        .flex_shrink_0()
        .children(pills)
}

fn icon_mode_pill(
    id: &'static str,
    icon: AssetIcon,
    label: &'static str,
    active: bool,
    p: &SagePalette,
) -> gpui::Stateful<Div> {
    let (hover_bg, hover_fg) = (p.row_hover, p.text_primary);
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .h(px(22.0))
        .px(px(5.0))
        .gap(px(3.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .when(active, |d| d.bg(p.row_selected).text_color(p.text_primary))
        .when(!active, |d| {
            d.text_color(p.text_muted)
                .hover(move |h| h.bg(hover_bg).text_color(hover_fg))
        })
        .labeled(label)
        .child(Icon::new(icon).size(px(13.0)))
}

const COMPACT_HEADER_WIDTH: f32 = 560.0;
const ULTRA_COMPACT_HEADER_WIDTH: f32 = 380.0;
const TITLE_MIN_W: f32 = 72.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HeaderTier {
    Regular,
    Compact,
    UltraCompact,
}

pub(super) fn artifact_pane_width(pane: &AgentRightPane) -> f32 {
    f32::from(pane.artifact_annotations.preview_bounds.get().size.width)
}

pub(super) fn header_tier(pane: &AgentRightPane) -> HeaderTier {
    tier_for_width(artifact_pane_width(pane))
}

fn tier_for_width(w: f32) -> HeaderTier {
    if w <= 0.0 || w >= COMPACT_HEADER_WIDTH {
        HeaderTier::Regular
    } else if w < ULTRA_COMPACT_HEADER_WIDTH {
        HeaderTier::UltraCompact
    } else {
        HeaderTier::Compact
    }
}

pub(super) fn pane_bounds_tracker(
    pane: &AgentRightPane,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let slot = pane.artifact_annotations.preview_bounds.clone();
    let (rendered, ent) = (header_tier(pane), cx.entity().downgrade());
    gpui::canvas(
        move |bounds, window, cx| {
            slot.set(bounds);
            if tier_for_width(f32::from(bounds.size.width)) != rendered {
                let ent = ent.clone();
                window.defer(cx, move |_, cx| {
                    let _ = ent.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn render_header_controls(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    header: &ArtifactHeader,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let menu_open = pane.artifact_editor.open_menu == Some(ArtifactMenuKind::Export);
    let tier = header_tier(pane);
    let compact = tier != HeaderTier::Regular;
    let copy_split = h_flex()
        .flex_shrink_0()
        .rounded(px(6.0))
        .border_1()
        .border_color(p.hairline)
        .child(
            Button::new("rp-art-copy")
                .xsmall()
                .ghost()
                .icon(IconName::Copy)
                .when(!compact, |b| b.label("Copy"))
                .labeled("Copy artifact content")
                .on_click(cx.listener(|t, _, _, cx| t.copy_artifact_content(cx))),
        )
        .child(div().w(px(1.0)).h(px(14.0)).bg(p.hairline))
        .child(
            ghost_icon_button(
                "rp-art-export-toggle",
                IconName::ChevronDown,
                "Save, export, and more",
            )
            .selected(menu_open)
            .debug_selector(|| "rp-art-export-toggle".into())
            .on_click(cx.listener(|t, _, win, cx| {
                t.toggle_artifact_menu(ArtifactMenuKind::Export, win, cx)
            })),
        );
    let comments_active = pane.artifact_editor.comments_open;
    let comments_toggle = h_flex()
        .id("rp-art-comments-toggle")
        .debug_selector(|| "rp-art-comments-toggle".into())
        .h(px(24.0))
        .px(px(6.0))
        .gap(px(4.0))
        .rounded(px(6.0))
        .flex_shrink_0()
        .cursor_pointer()
        .when(comments_active, |d| {
            d.bg(p.accent_surface).text_color(p.accent_text)
        })
        .when(!comments_active, |d| {
            d.text_color(p.text_muted)
                .hover(|h| h.bg(p.row_hover).text_color(p.text_primary))
        })
        .labeled("Comments")
        .on_click(cx.listener(|t, _, _, cx| t.toggle_artifact_comments(cx)))
        .child(Icon::new(AssetIcon::MessageSquareText).size(px(13.0)))
        .when(header.comments > 0, |d| {
            d.child(
                div()
                    .text_size(ui_px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(header.comments.to_string()),
            )
        });
    let open_in_editor =
        workspace_resource_for_artifact(&sel.origin, &sel.markdown).map(|resource| {
            let state = pane.state.clone();
            Button::new("rp-art-open-in-editor")
                .debug_selector(|| "rp-art-open-in-editor".into())
                .xsmall()
                .ghost()
                .icon(IconName::ExternalLink)
                .when(!compact, |b| b.label("Open in Editor"))
                .labeled("Open in Editor")
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, cx| s.open_file_in_editor(resource.clone(), cx));
                })
        });
    let drawer_owns_send = comments_active && pane.artifact_annotations.open_count_for(&sel.id) > 0;
    h_flex()
        .flex_shrink_0()
        .gap(px(if tier == HeaderTier::UltraCompact {
            4.0
        } else {
            6.0
        }))
        .children(open_in_editor)
        .child(render_mode_segment(
            pane,
            header.show_diff,
            header.is_dirty,
            p,
            cx,
        ))
        .child(copy_split)
        .child(comments_toggle)
        .when(header.can_reset && tier != HeaderTier::UltraCompact, |d| {
            d.child(
                ghost_icon_button("rp-art-reset", IconName::Undo2, "Reset edits and comments")
                    .on_click(cx.listener(|t, _, _, cx| t.reset_artifact_draft(cx))),
            )
        })
        .when_some(
            header.send_label.clone().filter(|_| !drawer_owns_send),
            |d, label| {
                d.child(
                    Button::new("rp-art-send")
                        .debug_selector(|| "rp-art-send".into())
                        .xsmall()
                        .primary()
                        .icon(IconName::ArrowUp)
                        .when(!compact, |b| {
                            b.label(label.clone())
                                .tooltip("Send staged comments and edits to active chat")
                        })
                        .when(compact, |b| b.labeled(label))
                        .on_click(cx.listener(|t, _, _, cx| t.send_artifact_feedback_to_chat(cx))),
                )
            },
        )
        .into_any_element()
}
