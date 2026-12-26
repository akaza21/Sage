use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use gpui::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState, MoveDown, MoveUp};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_acp_protocol::contract::SageChatId;
use sage_core::time::now_millis;
use sage_ui_model::{ChatRailStatusViewModel, HarnessMark};

use super::shape::is_narrow;
use super::{Layer, Mode, Notch};
use crate::agent::{binding_brand, format_relative_age};
use crate::shell::chat_search::{ChatSearchHitRow, ChatSearchState, run_chat_search_job};
use crate::shell::chat_search_text::{
    find_case_insensitive_match_ranges, highlighted_text, render_chat_search_loading,
};
use crate::state::{WorkbenchState, open_request_attention};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::Status;

const LIST_HEIGHT: f32 = 216.0;

pub(super) struct Search {
    pub(super) input: Entity<InputState>,
    pub(super) picked: usize,
    chats: ChatSearchState,
    rows: Vec<Row>,
    rails: Rails,
    task: Option<Task<()>>,
}

pub(super) struct Row {
    pub(super) hit: ChatSearchHitRow,
    pub(super) title_matches: Vec<Range<usize>>,
    snippet_matches: Vec<Range<usize>>,
    pub(super) status: Option<Status>,
    pub(super) mark: Option<HarnessMark>,
    age: String,
}

pub(super) type Rails = HashMap<String, ChatRailStatusViewModel>;

impl Row {
    pub(super) fn all(
        hits: &[ChatSearchHitRow],
        query: &str,
        rails: &Rails,
        state: &WorkbenchState,
    ) -> Vec<Self> {
        let bindings: HashMap<_, _> = state
            .all_chat_containers()
            .flat_map(|project| &project.rail_chats)
            .filter_map(|chat| Some((chat.id.as_str(), chat.last_binding_id.as_deref()?)))
            .collect();
        let requests = state.open_requests.list();
        let done = state.settled_chat_ids();
        let now = now_millis();
        hits.iter()
            .map(|hit| Self {
                title_matches: find_case_insensitive_match_ranges(&hit.title, query),
                snippet_matches: hit
                    .snippet
                    .as_ref()
                    .map(|snippet| find_case_insensitive_match_ranges(snippet, query))
                    .unwrap_or_default(),
                status: rails.get(&hit.chat_id).map(|rail| {
                    let rail =
                        rail.with_open_request(open_request_attention(requests, &hit.chat_id));
                    Status::of_chat(Some(rail), done.contains(&hit.chat_id))
                }),
                mark: bindings.get(hit.chat_id.as_str()).map(|binding| {
                    let brand = binding_brand(binding, &state.harnesses);
                    HarnessMark::from_harness(brand, binding, Some(binding))
                }),
                age: format_relative_age(Some(hit.updated_at).filter(|at| *at > 0), now),
                hit: hit.clone(),
            })
            .collect()
    }

    pub(super) fn without_status(
        rows: &[Self],
        rails: &Rails,
    ) -> BTreeMap<String, Vec<SageChatId>> {
        let mut chats: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for hit in rows.iter().map(|row| &row.hit) {
            if !rails.contains_key(&hit.chat_id)
                && let Ok(chat) = SageChatId::parse(&hit.chat_id)
            {
                chats.entry(hit.project_id.clone()).or_default().push(chat);
            }
        }
        chats
    }
}

impl Search {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Notch>) -> Self {
        let hint = "Search threads, projects and messages";
        Self {
            input: cx.new(|cx| InputState::new(window, cx).placeholder(hint)),
            picked: 0,
            chats: ChatSearchState::new(),
            rows: Vec::new(),
            rails: Rails::new(),
            task: None,
        }
    }
}

impl Notch {
    pub(super) fn start_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.rails.clear();
        self.search.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.show(Mode::Search, None, window, cx);
        self.find(cx);
    }

    pub(super) fn end_search(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.overlay = None;
            cx.notify();
        });
    }

    pub(super) fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.input.read(cx).value().to_string();
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        let host_id = state.active_host_id();
        let projects = state.all_chat_containers().cloned().collect();
        let job = self
            .search
            .chats
            .begin_refresh(runtime.clone(), host_id, projects, query);
        self.pick(0, cx);
        self.prepare_rows(cx);
        self.search.task = Some(cx.spawn(async move |this, cx| {
            if let Some(job) = job {
                let search_gen = job.search_gen;
                let hits = cx
                    .background_spawn(async move { run_chat_search_job(job) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.search.chats.apply_results(search_gen, hits) {
                        this.prepare_rows(cx);
                    }
                });
            }
            let Ok(chats) = this.update(cx, |this, _| {
                Row::without_status(&this.search.rows, &this.search.rails)
            }) else {
                return;
            };
            let rails = cx
                .background_spawn(async move { runtime.load_rail_statuses(chats) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.search.rails.extend(rails);
                this.prepare_rows(cx);
            });
        }));
    }

    pub(super) fn prepare_rows(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let search = &mut self.search;
        let picked = search.rows.get(search.picked).filter(|_| search.picked > 0);
        let picked = picked.map(|row| row.hit.chat_id.clone());
        let (hits, query) = (search.chats.results(), search.chats.query());
        search.rows = Row::all(hits, query, &search.rails, state);
        let place = picked
            .and_then(|id| search.rows.iter().position(|row| row.hit.chat_id == id))
            .unwrap_or(0);
        if std::mem::replace(&mut search.picked, place) != place {
            self.layer.text.scroll.scroll_to_item(place);
        }
        cx.notify();
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.search.picked = index;
        self.layer.text.scroll.scroll_to_item(index);
        cx.notify();
    }

    fn move_pick(&mut self, down: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let count = self.search.rows.len();
        if count > 0 {
            let step = if down { 1 } else { count - 1 };
            self.pick((self.search.picked + step) % count, cx);
        }
    }

    pub(super) fn jump_to_picked(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.search.rows.get(self.search.picked) {
            let (project, chat) = (row.hit.project_id.clone(), row.hit.chat_id.clone());
            self.jump(&project, chat, cx);
        }
    }

    fn jump(&self, project: &str, chat: String, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.overlay = None;
            state.open_chat_in_agent(project, chat, cx);
            cx.notify();
        });
    }

    pub(super) fn render_search(
        &self,
        layer: &Layer,
        width: f32,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let current = layer.seq == self.layer.seq;
        let field = h_flex()
            .h(px(48.0))
            .mx(px(6.0))
            .pl(px(12.0))
            .pr(px(9.0))
            .gap(px(8.0))
            .border_b_1()
            .border_color(palette.hairline)
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_pick(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_pick(true, cx)))
            .child(
                Icon::new(IconName::Search)
                    .size(px(15.0))
                    .text_color(palette.text_secondary),
            )
            .child(div().flex_1().min_w_0().when(current, |field| {
                field.child(
                    Input::new(&self.search.input)
                        .small()
                        .appearance(false)
                        .p_0(),
                )
            }))
            .child(
                h_flex()
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .text_size(px(11.0))
                    .text_color(palette.text_secondary)
                    .child("Esc"),
            );
        let search = &self.search;
        let query = search.chats.query().trim();
        let line = |text: String| {
            h_flex()
                .h(px(28.0))
                .px(px(10.0))
                .text_size(px(12.0))
                .font_medium()
                .text_color(palette.text_muted)
                .child(div().truncate().child(text))
        };
        let height = f32::from(window.viewport_size().height) - 160.0;
        let rows = search
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| self.render_row(index, row, width, palette, cx));
        let list = div().relative().child(
            v_flex()
                .id(("notch-found", layer.seq))
                .max_h(px(LIST_HEIGHT.min(height.max(72.0))))
                .overflow_y_scroll()
                .track_scroll(&layer.text.scroll)
                .children(rows),
        );
        let scrollbar =
            Scrollbar::vertical(&layer.text.scroll).id(("notch-found-scrollbar", layer.seq));
        let found = v_flex()
            .px(px(6.0))
            .pt(px(4.0))
            .pb(px(8.0))
            .when(query.is_empty() && !search.rows.is_empty(), |found| {
                found.child(line("Recent threads".to_owned()))
            })
            .child(list.child(div().absolute().inset_0().child(scrollbar)))
            .when(search.chats.is_pending(), |found| {
                found.child(render_chat_search_loading(palette))
            })
            .when(
                search.rows.is_empty() && !search.chats.is_pending(),
                |found| {
                    found.child(line(if query.is_empty() {
                        "No threads yet.".to_owned()
                    } else {
                        format!("Nothing matches “{query}”.")
                    }))
                },
            );
        vec![field, found]
    }

    fn render_row(
        &self,
        index: usize,
        row: &Row,
        width: f32,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let hit = &row.hit;
        let (project, chat) = (hit.project_id.clone(), hit.chat_id.clone());
        let picked = index == self.search.picked;
        let (selected, hover) = (palette.row_selected, palette.fill_soft);
        let status = row.status.map(|status| status.icon(palette));
        let mark = row
            .mark
            .as_ref()
            .map(|mark| harness_mark(mark, 14.0, palette));
        h_flex()
            .id(SharedString::from(format!("found-{}", hit.chat_id)))
            .debug_selector(move || format!("notch-found-{index}"))
            .flex_shrink_0()
            .w_full()
            .min_h(px(36.0))
            .px(px(10.0))
            .gap(px(10.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .hover(move |row| row.bg(hover))
            .when(picked, |row| row.bg(selected))
            .role(Role::Button)
            .aria_label(format!("{}, {}", hit.title, hit.project_name))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.jump(&project, chat.clone(), cx);
            }))
            .child(div().flex_shrink_0().size(px(14.0)).children(status))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(hit.snippet.is_some(), |text| text.py(px(5.0)))
                    .child(
                        h_flex()
                            .gap(px(5.0))
                            .text_size(px(13.5))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(palette.text_primary)
                                    .child(highlighted_text(
                                        &hit.title,
                                        &row.title_matches,
                                        palette,
                                    )),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .max_w(px(width * 0.35))
                                    .truncate()
                                    .text_color(palette.text_muted)
                                    .child(hit.project_name.clone()),
                            ),
                    )
                    .children(hit.snippet.as_ref().map(|snippet| {
                        div()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child(highlighted_text(snippet, &row.snippet_matches, palette))
                    })),
            )
            .child(div().flex_shrink_0().size(px(14.0)).children(mark))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .justify_end()
                    .w(px(if is_narrow(width) { 32.0 } else { 62.0 }))
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(row.age.clone()),
            )
    }
}
