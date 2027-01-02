use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Point, ScrollHandle, SharedString, Styled, Task, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::Scrollbar;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_host_protocol::id::HostId;

use sage_gpui_core::loading::loading_line;
use sage_gpui_core::popover::{filter_chip, popover_menu_row_shell};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{
    KeyboardStop as _, follow_keyboard, ghost_icon_button, tinted_icon, words,
};

use super::artifact_catalog::{
    ARTIFACT_PAGE_SIZE, ArtifactCatalogPage, ArtifactGroup, build_artifact_catalog_page,
};
use super::artifact_list::{artifact_badge, artifact_row_icon, opens_artifact};
use super::artifact_model::{ARTIFACT_HEADER_HEIGHT_PX, ArtifactOrigin};
use super::artifacts::ChatArtifact;
use super::popovers::pill_badge;
use super::{AgentRightPane, empty_state};

pub(super) struct ArtifactExplorerState {
    pub(super) open: bool,
    pub(super) search_input: Entity<InputState>,
    pub(super) group_filter: Option<ArtifactGroup>,
    pub(super) page_limit: usize,
    pub(super) tab_scroll: ScrollHandle,
    list_scroll: ScrollHandle,
    pub(super) last_revealed_tab: Cell<Option<u64>>,
    pub(super) last_focused_tab: RefCell<Option<FocusHandle>>,
    pending_clear_search: bool,
    pub(super) db_search_key: Option<(HostId, String, String, u64, String)>,
    pub(super) db_search_hits: HashSet<String>,
    pub(super) db_search_task: Option<Task<()>>,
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
            tab_scroll: ScrollHandle::new(),
            list_scroll: ScrollHandle::new(),
            last_revealed_tab: Cell::new(None),
            last_focused_tab: RefCell::new(None),
            pending_clear_search: false,
            db_search_key: None,
            db_search_hits: HashSet::new(),
            db_search_task: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.open = false;
        self.show_group(None);
        self.last_revealed_tab.take();
        self.pending_clear_search = true;
        self.db_search_key = None;
        self.db_search_hits.clear();
        self.db_search_task = None;
    }

    pub(super) fn show_group(&mut self, group: Option<ArtifactGroup>) {
        self.group_filter = group;
        self.list_scroll.set_offset(Point::default());
        self.page_limit = ARTIFACT_PAGE_SIZE;
    }

    pub(super) fn flush_pending_clear(
        &mut self,
        window: &mut Window,
        cx: &mut Context<AgentRightPane>,
    ) {
        if std::mem::take(&mut self.pending_clear_search) {
            self.search_input
                .update(cx, |i, cx| i.set_value("", window, cx));
        }
    }
}

impl AgentRightPane {
    fn clear_artifact_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.artifact_explorer.show_group(None);
        self.artifact_explorer.pending_clear_search = true;
        self.artifact_explorer.flush_pending_clear(window, cx);
        cx.notify();
    }
}

fn small_button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Button {
    let id = id.into();
    Button::new(id.clone())
        .debug_selector(move || id.to_string())
        .xsmall()
        .ghost()
        .label(label)
}

pub(super) fn render_artifact_explorer(
    pane: &mut AgentRightPane,
    artifacts: &[std::sync::Arc<ChatArtifact>],
    has_previewable: bool,
    p: &SagePalette,
    cx: &mut Context<AgentRightPane>,
) -> AnyElement {
    let query = pane.artifact_explorer.search_input.read(cx).value();
    pane.sync_explorer_db_search(&query, cx);
    let pane: &AgentRightPane = pane;
    let explorer = &pane.artifact_explorer;
    let db_hits = (!query.trim().is_empty()).then_some(&explorer.db_search_hits);
    let page = build_artifact_catalog_page(
        artifacts,
        explorer.group_filter,
        &query,
        explorer.page_limit,
        db_hits,
    );
    let header = h_flex()
        .w_full()
        .h(px(ARTIFACT_HEADER_HEIGHT_PX))
        .flex_shrink_0()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .border_b_1()
        .border_color(p.hairline)
        .bg(p.subcard)
        .child(
            h_flex()
                .gap(px(6.0))
                .child(words(12.5, p.text_primary, "Artifacts").font_weight(FontWeight::MEDIUM))
                .child(pill_badge(artifacts.len().to_string(), p)),
        )
        .when(has_previewable, |row| {
            row.child(
                small_button("rp-art-explorer-close", "Preview").on_click(cx.listener(
                    |t, _, _, cx| {
                        t.artifact_explorer.open = false;
                        cx.notify();
                    },
                )),
            )
        });
    let search = h_flex()
        .debug_selector(|| "rp-art-search".into())
        .w_full()
        .flex_shrink_0()
        .gap(px(6.0))
        .px(px(10.0))
        .pt(px(8.0))
        .pb(px(4.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&explorer.search_input).xsmall()),
        )
        .when(!query.trim().is_empty(), |row| {
            row.child(
                ghost_icon_button("rp-art-search-clear", IconName::Close, "Clear search")
                    .debug_selector(|| "rp-art-search-clear".into())
                    .on_click(cx.listener(|t, _, window, cx| t.clear_artifact_filters(window, cx))),
            )
        });
    v_flex()
        .id("rp-art-explorer")
        .debug_selector(|| "rp-art-explorer".into())
        .flex_1()
        .min_h_0()
        .w_full()
        .child(header)
        .child(search)
        .child(render_filter_chips(explorer.group_filter, &page, p, cx))
        .child(render_grouped_list(pane, &page, p, cx))
        .into_any_element()
}

fn render_filter_chips(
    active: Option<ArtifactGroup>,
    page: &ArtifactCatalogPage<'_>,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    let total = page.group_counts.iter().map(|(_, count)| count).sum();
    let groups = page.group_counts.iter().map(|&(group, count)| {
        let (slug, label, _) = group.look();
        (Some(group), slug, label, count)
    });
    let chips = std::iter::once((None, "all", "All", total))
        .chain(groups)
        .filter(|(group, _, _, count)| group.is_none() || *count > 0 || *group == active)
        .map(|(group, slug, label, count)| {
            filter_chip(
                SharedString::from(format!("rp-art-chip-{slug}")),
                format!("{label} ({count})"),
                active == group,
                true,
                p,
                cx.listener(move |t, _, _, cx| {
                    let shown = t.artifact_explorer.group_filter;
                    t.artifact_explorer
                        .show_group(group.filter(|_| group != shown));
                    cx.notify();
                }),
            )
        });
    h_flex()
        .w_full()
        .flex_shrink_0()
        .flex_wrap()
        .gap(px(4.0))
        .px(px(10.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(p.hairline)
        .children(chips)
}

fn render_grouped_list(
    pane: &AgentRightPane,
    page: &ArtifactCatalogPage<'_>,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let body = v_flex().w_full().flex_shrink_0().p(px(8.0)).gap(px(10.0));
    if page.sections.is_empty() {
        let clear = small_button("rp-art-clear-filters", "Clear filters")
            .on_click(cx.listener(|t, _, window, cx| t.clear_artifact_filters(window, cx)));
        let empty = empty_state(IconName::Search, "No artifacts match this filter.", p);
        return body.flex_1().child(empty.child(clear)).into_any_element();
    }
    let state = pane.state.read(cx);
    let chat_id = state.active_chat_id.as_deref().unwrap_or_default();
    let sections = page.sections.iter().map(|section| {
        let (slug, label, icon) = section.group.look();
        let title = h_flex()
            .debug_selector(move || format!("rp-art-group-{slug}"))
            .justify_between()
            .px(px(6.0))
            .py(px(3.0))
            .child(
                h_flex()
                    .gap(px(5.0))
                    .child(tinted_icon(icon, 12.0, p.text_muted))
                    .child(words(11.0, p.text_muted, label).font_weight(FontWeight::SEMIBOLD)),
            )
            .child(pill_badge(section.total.to_string(), p));
        let rows = section.items.iter();
        v_flex()
            .w_full()
            .gap(px(2.0))
            .child(title)
            .children(rows.map(|art| render_catalog_row(pane, art, chat_id, p, cx)))
    });
    let footer = || h_flex().w_full().justify_center().pt(px(4.0));
    let more = (page.remaining > 0).then(|| {
        let next = page.remaining.min(ARTIFACT_PAGE_SIZE);
        let label = format!("Load {next} more ({} remaining)", page.remaining);
        footer().child(
            small_button("rp-art-load-more", label).on_click(cx.listener(|t, _, _, cx| {
                t.artifact_explorer.page_limit += ARTIFACT_PAGE_SIZE;
                cx.notify();
            })),
        )
    });
    let older = &state.overview_artifacts;
    let older = older.next_older_cursor.is_some().then(|| {
        footer().child(if older.loading_older {
            loading_line("rp-art-load-older-spinner", "Loading older artifacts…", p)
                .debug_selector(|| "rp-art-load-older".into())
                .h(px(24.0))
                .px(px(10.0))
                .into_any_element()
        } else {
            small_button("rp-art-load-older", "Load older artifacts")
                .on_click(cx.listener(|t, _, _, cx| {
                    t.state
                        .update(cx, |s, cx| s.load_more_older_artifacts_async(cx));
                }))
                .into_any_element()
        })
    });
    let body = body.children(sections).children(more).children(older);
    let scroll = &pane.artifact_explorer.list_scroll;
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(follow_keyboard(
            v_flex().size_full().child(body),
            "rp-art-explorer-list",
            scroll,
        ))
        .child(Scrollbar::vertical(scroll))
        .into_any_element()
}

fn render_catalog_row(
    pane: &AgentRightPane,
    art: &ChatArtifact,
    chat_id: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement + use<> {
    let id = format!("rp-art-row-{}", art.id);
    let turn = art.origin_turn.as_ref();
    let (selector, subtitle) = match &art.origin {
        ArtifactOrigin::WorkspaceFile {
            resource, turn_num, ..
        } => {
            let path = &resource.relative_path;
            (
                format!("rp-art-row-file-{path}"),
                Some(format!("Edited in turn {turn_num} · {path}")),
            )
        }
        _ => (id.clone(), art.summary.clone()),
    };
    let is_file = matches!(art.origin, ArtifactOrigin::WorkspaceFile { .. });
    let notes = pane.open_comments_on(&art.id);
    let jump = turn.filter(|_| !is_file).map(|(turn_id, _)| {
        let (chat, turn) = (chat_id.to_owned(), turn_id.clone());
        let (anchor, state) = (art.origin_anchor.clone(), pane.state.clone());
        small_button(format!("rp-art-jump-{}", art.id), "Jump to message").on_click(
            move |_, _, cx| {
                cx.stop_propagation();
                state.update(cx, |s, cx| {
                    s.jump_to_chat_turn(chat.clone(), turn.clone(), anchor.clone(), cx);
                });
            },
        )
    });
    let selected = pane.selected_artifact_id.as_ref() == Some(&art.id);
    let row = popover_menu_row_shell(SharedString::from(id), p)
        .debug_selector(move || selector.clone())
        .h_auto()
        .py(px(6.0))
        .w_full()
        .when(selected, |d| d.bg(p.row_selected))
        .button_stop(art.title.clone(), p);
    opens_artifact(row, art, p, cx)
        .child(artifact_row_icon(art, 13.0, true, p))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(art.title.clone()),
                )
                .children(subtitle.map(|it| words(10.5, p.text_muted, it).min_w_0().truncate())),
        )
        .children(artifact_badge(art, p))
        .when(notes > 0, |row| row.child(pill_badge(notes.to_string(), p)))
        .children(jump)
}
