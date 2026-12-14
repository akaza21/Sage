//! T3 Code / Antigravity style floating Inbox Filter & Display Options popover.
//! Persists grouping, sorting, filtering, and row metadata toggles to SQLite.

use gpui::{
    App, ClickEvent, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_workbench_store::SidebarEnrichment;

use crate::popover::popover_surface;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::project_menu::{sep, switch_row};

pub(super) struct FilterPopoverProps {
    pub(super) enrichment: SidebarEnrichment,
    pub(super) inbox_prefs: (&'static str, &'static str, &'static str, bool),
    pub(super) show_timestamps: bool,
    pub(super) show_badges: bool,
    pub(super) viewport_h: f32,
}

fn section_caption(label: &'static str, palette: SagePalette) -> Div {
    div()
        .px(px(6.0))
        .pt(px(3.0))
        .pb(px(2.0))
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.text_dim)
        .child(label)
}

fn seg_btn(
    id: &'static str,
    label: &'static str,
    active: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .h(px(25.0))
        .px(px(6.0))
        .rounded(px(6.0))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(11.5))
        .when(active, |d| {
            d.bg(palette.row_selected)
                .text_color(palette.text_primary)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |d| {
            d.text_color(palette.text_muted)
                .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_secondary))
        })
        .on_click(on_click)
        .child(div().truncate().child(label))
}

fn filter_chip(
    id: &'static str,
    label: &'static str,
    active: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .h(px(26.0))
        .px(px(8.0))
        .gap(px(5.0))
        .rounded(px(7.0))
        .border_1()
        .items_center()
        .cursor_pointer()
        .text_size(px(11.5))
        .when(active, |d| {
            d.bg(palette.row_selected)
                .border_color(palette.hairline_strong)
                .text_color(palette.text_primary)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |d| {
            d.bg(palette.composer)
                .border_color(palette.hairline)
                .text_color(palette.text_secondary)
                .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        })
        .on_click(on_click)
        .when(active, |d| {
            d.child(
                Icon::new(IconName::Check)
                    .size(px(11.0))
                    .text_color(palette.accent),
            )
        })
        .child(div().flex_1().min_w_0().truncate().child(label))
}

pub(super) fn render_inbox_filter_popover(
    props: &FilterPopoverProps,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
) -> Div {
    let enrichment = props.enrichment;
    let (group_key, sort_key, filter_key, show_branches) = props.inbox_prefs;
    let has_custom = SidebarEnrichment::is_non_default_inbox_view(group_key, sort_key, filter_key);
    let max_body_h = (props.viewport_h - 104.0).clamp(220.0, 540.0);

    let reset_st = state.clone();
    let mut header = h_flex()
        .h(px(26.0))
        .px(px(6.0))
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child("Display options"),
        );
    if has_custom {
        header = header.child(
            div()
                .id("if-reset")
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.accent_text)
                .hover(move |s| s.bg(palette.row_hover))
                .on_click(move |_, _, cx| {
                    reset_st.update(cx, |s, cx| s.reset_inbox_display_defaults(cx));
                })
                .child("Reset"),
        );
    }

    let mut group_bar = h_flex()
        .mx(px(4.0))
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(px(8.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline);
    for (id, label, key) in [
        ("if-grp-status", "Status", SidebarEnrichment::GROUP_STATUS),
        (
            "if-grp-project",
            "Project",
            SidebarEnrichment::GROUP_PROJECT,
        ),
        ("if-grp-none", "None", SidebarEnrichment::GROUP_NONE),
    ] {
        let st = state.clone();
        group_bar = group_bar.child(seg_btn(
            id,
            label,
            group_key == key,
            palette,
            move |_, _, cx| {
                st.update(cx, |s, cx| {
                    s.set_inbox_display_option(Some(key), None, None, None, cx)
                });
            },
        ));
    }

    let mut sort_bar = h_flex()
        .mx(px(4.0))
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(px(8.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline);
    for (id, label, key) in [
        (
            "if-sort-activity",
            "Last activity",
            SidebarEnrichment::SORT_LAST_ACTIVITY,
        ),
        (
            "if-sort-created",
            "Created",
            SidebarEnrichment::SORT_CREATED,
        ),
    ] {
        let st = state.clone();
        sort_bar = sort_bar.child(seg_btn(
            id,
            label,
            sort_key == key,
            palette,
            move |_, _, cx| {
                st.update(cx, |s, cx| {
                    s.set_inbox_display_option(None, Some(key), None, None, cx)
                });
            },
        ));
    }

    let mk_filter_row = |pairs: [(&'static str, &'static str, &'static str); 2]| {
        let mut row = h_flex().mx(px(4.0)).gap(px(4.0));
        for (id, label, key) in pairs {
            let st = state.clone();
            row = row.child(filter_chip(
                id,
                label,
                filter_key == key,
                palette,
                move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        s.set_inbox_display_option(None, None, Some(key), None, cx)
                    });
                },
            ));
        }
        row
    };

    let mut body = v_flex()
        .id("inbox-filter-popover-scroll")
        .max_h(px(max_body_h))
        .overflow_y_scrollbar()
        .gap(px(2.0))
        .child(section_caption("Group by", palette))
        .child(group_bar)
        .child(section_caption("Sort by", palette))
        .child(sort_bar)
        .child(section_caption("Filter", palette))
        .child(mk_filter_row([
            ("if-flt-all", "All", SidebarEnrichment::FILTER_ALL),
            (
                "if-flt-attention",
                "Needs attention",
                SidebarEnrichment::FILTER_NEEDS_ATTENTION,
            ),
        ]))
        .child(mk_filter_row([
            (
                "if-flt-working",
                "Working",
                SidebarEnrichment::FILTER_WORKING,
            ),
            ("if-flt-pr", "Has PR", SidebarEnrichment::FILTER_HAS_PR),
        ]))
        .child(sep(palette))
        .child(section_caption("Show", palette));

    type ShowToggle = (&'static str, &'static str, bool, fn(&mut SidebarEnrichment));
    let enrich_toggles: [ShowToggle; 5] = [
        (
            "if-show-project",
            "Projects",
            enrichment.show_project,
            |e| {
                e.show_project = !e.show_project;
            },
        ),
        (
            "if-show-device",
            "Host / Device",
            enrichment.show_device,
            |e| {
                e.show_device = !e.show_device;
            },
        ),
        ("if-show-pr", "Pull requests", enrichment.show_pr, |e| {
            e.show_pr = !e.show_pr;
        }),
        ("if-show-harness", "Harness", enrichment.show_harness, |e| {
            e.show_harness = !e.show_harness;
        }),
        (
            "if-show-diff",
            "Diff stats",
            enrichment.show_diff_stats,
            |e| {
                e.show_diff_stats = !e.show_diff_stats;
            },
        ),
    ];

    for (idx, (id, label, on, flip)) in enrich_toggles.into_iter().enumerate() {
        let st = state.clone();
        body = body.child(switch_row(id, label, on, palette, move |_, _, cx| {
            st.update(cx, |s, cx| {
                let mut next = s.sidebar_enrichment;
                flip(&mut next);
                s.set_sidebar_enrichment(next, cx);
            });
        }));
        if idx == 1 {
            let br_st = state.clone();
            body = body.child(switch_row(
                "if-show-branches",
                "Branches / Worktrees",
                show_branches,
                palette,
                move |_, _, cx| {
                    br_st.update(cx, |s, cx| {
                        s.set_inbox_display_option(None, None, None, Some(!show_branches), cx);
                    });
                },
            ));
        }
    }

    let ts_st = state.clone();
    let ts_cur = props.show_timestamps;
    let badge_st = state.clone();
    let badge_cur = props.show_badges;
    let hov_st = state.clone();
    body = body
        .child(switch_row(
            "if-show-timestamps",
            "Last activity",
            ts_cur,
            palette,
            move |_, _, cx| {
                ts_st.update(cx, |s, cx| s.set_sidebar_row_flags(Some(!ts_cur), None, cx));
            },
        ))
        .child(switch_row(
            "if-show-badges",
            "Waiting / Status badges",
            badge_cur,
            palette,
            move |_, _, cx| {
                badge_st.update(cx, |s, cx| {
                    s.set_sidebar_row_flags(None, Some(!badge_cur), cx)
                });
            },
        ))
        .child(switch_row(
            "if-show-hover",
            "Hover overview",
            enrichment.show_hover_overview,
            palette,
            move |_, _, cx| {
                hov_st.update(cx, |s, cx| {
                    let mut next = s.sidebar_enrichment;
                    next.show_hover_overview = !next.show_hover_overview;
                    s.set_sidebar_enrichment(next, cx);
                });
            },
        ));

    popover_surface(&palette)
        .w(px(256.0))
        .gap(px(2.0))
        .child(header)
        .child(body)
}
