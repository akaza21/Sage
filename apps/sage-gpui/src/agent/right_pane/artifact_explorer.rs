//! Explorable per-chat Artifacts catalog UI (`AR1`): search box, group filter chips, grouped
//! sections with counts, explicit `"Load N more"` paging, `"Jump to message"` links, and direct
//! Editor opening for written workspace document/media files.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, Styled, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_catalog::{
    ARTIFACT_PAGE_SIZE, ArtifactCatalogPage, ArtifactGroup, build_artifact_catalog_page,
};
use super::artifact_explorer_row::render_catalog_row;
use super::artifact_model::ARTIFACT_HEADER_HEIGHT_PX;
use super::artifacts::ChatArtifact;
use super::popovers::pill_badge;

pub(super) struct ArtifactExplorerState {
    pub(super) open: bool,
    pub(super) search_input: Entity<InputState>,
    pub(super) group_filter: Option<ArtifactGroup>,
    pub(super) page_limit: usize,
    pending_clear_search: bool,
}

impl ArtifactExplorerState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AgentRightPane>) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search artifacts…"));
        Self {
            open: false,
            search_input,
            group_filter: None,
            page_limit: ARTIFACT_PAGE_SIZE,
            pending_clear_search: false,
        }
    }

    pub(super) fn reset_for_chat_switch(&mut self) {
        self.open = false;
        self.group_filter = None;
        self.page_limit = ARTIFACT_PAGE_SIZE;
        self.pending_clear_search = true;
    }

    pub(super) fn flush_pending_clear(
        &mut self,
        window: &mut Window,
        cx: &mut Context<AgentRightPane>,
    ) {
        if self.pending_clear_search {
            self.pending_clear_search = false;
            self.search_input
                .update(cx, |i, cx| i.set_value("", window, cx));
        }
    }
}

pub(super) fn render_artifact_explorer(
    pane: &AgentRightPane,
    artifacts: &[ChatArtifact],
    has_previewable: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let query = pane.artifact_explorer.search_input.read(cx).value();
    let page = build_artifact_catalog_page(
        artifacts,
        pane.artifact_explorer.group_filter,
        query.as_str(),
        pane.artifact_explorer.page_limit,
    );
    let chat_id = pane
        .state
        .read(cx)
        .active_chat_id
        .clone()
        .unwrap_or_default();

    v_flex()
        .id("rp-art-explorer")
        .debug_selector(|| "rp-art-explorer".into())
        .flex_1()
        .min_h_0()
        .w_full()
        .child(render_explorer_header(&page, has_previewable, p, cx))
        .child(render_search_row(pane, !query.trim().is_empty(), cx))
        .child(render_filter_chips(pane, &page, p, cx))
        .child(render_grouped_list(pane, &page, &chat_id, p, cx))
        .into_any_element()
}

fn render_explorer_header(
    page: &ArtifactCatalogPage,
    has_previewable: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let back_btn = has_previewable.then(|| {
        Button::new("rp-art-explorer-close")
            .debug_selector(|| "rp-art-explorer-close".into())
            .xsmall()
            .ghost()
            .label("Preview")
            .on_click(cx.listener(|t, _, _, cx| {
                t.artifact_explorer.open = false;
                cx.notify();
            }))
    });
    h_flex()
        .id("rp-art-explorer-header")
        .w_full()
        .h(px(ARTIFACT_HEADER_HEIGHT_PX))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .border_b_1()
        .border_color(p.hairline)
        .bg(p.subcard)
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child("Artifacts"),
                )
                .child(pill_badge(page.total_unfiltered.to_string(), p)),
        )
        .when_some(back_btn, |row, btn| row.child(btn))
        .into_any_element()
}

fn render_search_row(
    pane: &AgentRightPane,
    has_query: bool,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    h_flex()
        .id("rp-art-search")
        .debug_selector(|| "rp-art-search".into())
        .w_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .pt(px(8.0))
        .pb(px(4.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&pane.artifact_explorer.search_input).xsmall()),
        )
        .when(has_query, |row| {
            row.child(
                Button::new("rp-art-search-clear")
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(IconName::Close)
                    .tooltip("Clear search")
                    .on_click(
                        cx.listener(|t, _, win, cx| t.reset_artifact_explorer_filters(win, cx)),
                    ),
            )
        })
        .into_any_element()
}

impl AgentRightPane {
    fn reset_artifact_explorer_filters(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.artifact_explorer.group_filter = None;
        self.artifact_explorer.page_limit = ARTIFACT_PAGE_SIZE;
        self.artifact_explorer
            .search_input
            .update(cx, |i, cx| i.set_value("", win, cx));
        cx.notify();
    }
}

fn render_filter_chips(
    pane: &AgentRightPane,
    page: &ArtifactCatalogPage,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let active = pane.artifact_explorer.group_filter;
    let total_hits: usize = page.group_counts.iter().map(|(_, n)| *n).sum();
    let mut row = h_flex()
        .id("rp-art-filter-chips")
        .w_full()
        .flex_shrink_0()
        .flex_wrap()
        .gap(px(4.0))
        .px(px(10.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(crate::popover::filter_chip(
            "rp-art-chip-all",
            format!("All ({total_hits})"),
            active.is_none(),
            true,
            p,
            cx.listener(|t, _, _, cx| {
                t.artifact_explorer.group_filter = None;
                t.artifact_explorer.page_limit = ARTIFACT_PAGE_SIZE;
                cx.notify();
            }),
        ));
    for &(group, count) in &page.group_counts {
        if count == 0 && active != Some(group) {
            continue;
        }
        row = row.child(crate::popover::filter_chip(
            SharedString::from(format!("rp-art-chip-{}", group.slug())),
            format!("{} ({count})", group.label()),
            active == Some(group),
            true,
            p,
            cx.listener(move |t, _, _, cx| {
                t.artifact_explorer.group_filter =
                    (t.artifact_explorer.group_filter != Some(group)).then_some(group);
                t.artifact_explorer.page_limit = ARTIFACT_PAGE_SIZE;
                cx.notify();
            }),
        ));
    }
    row.into_any_element()
}

fn render_grouped_list(
    pane: &AgentRightPane,
    page: &ArtifactCatalogPage,
    chat_id: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let mut body = v_flex()
        .id("rp-art-explorer-list")
        .flex_1()
        .min_h_0()
        .w_full()
        .p(px(8.0))
        .gap(px(10.0))
        .overflow_y_scrollbar();

    if page.sections.is_empty() {
        return body
            .child(
                super::empty_state(IconName::Search, "No artifacts match this filter.", p).child(
                    Button::new("rp-art-clear-filters")
                        .xsmall()
                        .ghost()
                        .label("Clear filters")
                        .on_click(
                            cx.listener(|t, _, win, cx| t.reset_artifact_explorer_filters(win, cx)),
                        ),
                ),
            )
            .into_any_element();
    }

    let selected_id = pane.selected_artifact_id.as_deref();
    for section in &page.sections {
        let slug = section.group.slug();
        let mut col = v_flex().w_full().gap(px(2.0)).child(
            h_flex()
                .id(SharedString::from(format!("rp-art-group-{slug}")))
                .debug_selector(move || format!("rp-art-group-{slug}"))
                .items_center()
                .justify_between()
                .px(px(6.0))
                .py(px(3.0))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            Icon::new(section.group.icon())
                                .size(px(12.0))
                                .text_color(p.text_muted),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_muted)
                                .child(section.group.label()),
                        ),
                )
                .child(pill_badge(section.total_in_group.to_string(), p)),
        );
        for art in &section.items {
            col = col.child(render_catalog_row(
                pane,
                art,
                selected_id == Some(art.id.as_str()),
                chat_id,
                p,
                cx,
            ));
        }
        body = body.child(col);
    }

    if page.remaining_count > 0 {
        let next_batch = page.remaining_count.min(ARTIFACT_PAGE_SIZE);
        let label = format!(
            "Load {next_batch} more ({} remaining)",
            page.remaining_count
        );
        body = body.child(
            h_flex().w_full().justify_center().pt(px(4.0)).child(
                Button::new("rp-art-load-more")
                    .debug_selector(|| "rp-art-load-more".into())
                    .xsmall()
                    .ghost()
                    .label(label)
                    .on_click(cx.listener(|t, _, _, cx| {
                        t.artifact_explorer.page_limit = t
                            .artifact_explorer
                            .page_limit
                            .saturating_add(ARTIFACT_PAGE_SIZE);
                        cx.notify();
                    })),
            ),
        );
    }
    let (has_more_older, loading_older) = {
        let oa = &pane.state.read(cx).overview_artifacts;
        (oa.next_older_cursor.is_some(), oa.loading_older)
    };
    if has_more_older {
        body = body.child(
            h_flex()
                .w_full()
                .justify_center()
                .pt(px(4.0))
                .child(if loading_older {
                    h_flex()
                        .debug_selector(|| "rp-art-load-older".into())
                        .h(px(24.0))
                        .px(px(10.0))
                        .gap(px(6.0))
                        .items_center()
                        .rounded(px(6.0))
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .child(crate::loading::render_spinner(
                            "rp-art-load-older-spinner",
                            crate::loading::SpinnerSize::Xs,
                            p.text_muted,
                            true,
                        ))
                        .child("Loading older artifacts…")
                        .into_any_element()
                } else {
                    Button::new("rp-art-load-older")
                        .debug_selector(|| "rp-art-load-older".into())
                        .xsmall()
                        .ghost()
                        .label("Load older artifacts")
                        .on_click(cx.listener(|t, _, _, cx| {
                            t.load_more_older_artifacts_async(cx);
                        }))
                        .into_any_element()
                }),
        );
    }
    body.into_any_element()
}
