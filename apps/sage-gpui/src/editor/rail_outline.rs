use std::ops::Range;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, EventEmitter, Role, ScrollStrategy,
    SharedString, Subscription, Task, UniformListScrollHandle, Window, div, prelude::*, px,
    uniform_list,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::resource::ResourceRef;

use super::code_document::CodeDocument;
use super::code_tab::{CodeTabEvent, CodeTabView};
use super::rail_rows::{notice_text, pane_header};
use super::symbols::{DocumentSymbol, document_symbols};
use crate::loading::render_list_skeleton;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::ghost_icon_button;

const TYPING_PAUSE: Duration = Duration::from_millis(250);

pub(super) struct JumpToLine(pub(super) usize);

pub(super) type OpenFile = (String, ResourceRef);

pub(super) struct Outline {
    state: Entity<WorkbenchState>,
    open: bool,
    file: Option<OpenFile>,
    code: Option<Entity<CodeTabView>>,
    document: Option<Entity<CodeDocument>>,
    git_revision: u64,
    read_text: Option<SharedString>,
    symbols: Vec<DocumentSymbol>,
    current: Option<usize>,
    scroll: UniformListScrollHandle,
    task: Option<Task<()>>,
    _subscriptions: [Option<Subscription>; 2],
}

impl EventEmitter<JumpToLine> for Outline {}

impl Outline {
    pub(super) fn new(state: Entity<WorkbenchState>) -> Self {
        Self {
            state,
            open: false,
            file: None,
            code: None,
            document: None,
            git_revision: 0,
            read_text: None,
            symbols: Vec::new(),
            current: None,
            scroll: UniformListScrollHandle::new(),
            task: None,
            _subscriptions: [None, None],
        }
    }

    pub(super) fn follow(
        &mut self,
        file: Option<OpenFile>,
        code: Option<Entity<CodeTabView>>,
        document: Option<Entity<CodeDocument>>,
        git_revision: u64,
        cx: &mut Context<Self>,
    ) {
        let is_same_file = self.file == file;
        if is_same_file
            && self.code == code
            && self.document == document
            && (document.is_some() || self.git_revision == git_revision)
        {
            return;
        }
        if !is_same_file {
            self.symbols.clear();
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            (self.read_text, self.task) = (None, None);
        }
        self._subscriptions = [
            code.as_ref().map(|code| {
                cx.subscribe(code, |this, _, event, cx| {
                    if matches!(event, CodeTabEvent::CursorChanged) {
                        this.follow_cursor(cx);
                    }
                })
            }),
            document
                .as_ref()
                .map(|document| cx.observe(document, |this, _, cx| this.read_symbols(cx))),
        ];
        (self.file, self.code) = (file, code);
        (self.document, self.git_revision) = (document, git_revision);
        self.follow_cursor(cx);
        self.read_symbols(cx);
    }

    fn follow_cursor(&mut self, cx: &mut Context<Self>) {
        let line = self
            .code
            .as_ref()
            .map(|code| code.read(cx).cursor_line_col().0);
        let current = line.and_then(|line| {
            let after = self.symbols.partition_point(|symbol| symbol.line <= line);
            after.checked_sub(1)
        });
        if self.current != current {
            self.current = current;
            if let Some(row) = current {
                self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn read_symbols(&mut self, cx: &mut Context<Self>) {
        let Some((project, file)) = self.file.clone().filter(|_| self.open) else {
            if self.task.take().is_some() {
                self.read_text = None;
            }
            return;
        };
        let text = self.document.as_ref().map(|document| document.read(cx));
        if text.is_some_and(|it| it.loading || self.read_text.as_ref() == Some(&it.text)) {
            return;
        }
        let text = text.map(|document| document.text.clone());
        let is_typing = self.read_text.is_some();
        self.read_text = text.clone();
        let runtime = self.state.read(cx).runtime.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            if is_typing {
                cx.background_executor().timer(TYPING_PAUSE).await;
            }
            let symbols = cx
                .background_spawn(async move {
                    let text = text.or_else(|| {
                        let read = runtime.read_text_file(&project, &file).ok()?;
                        Some(read.content.into())
                    });
                    document_symbols(&text.unwrap_or_default(), &file.relative_path)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                (this.symbols, this.task) = (symbols, None);
                this.follow_cursor(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_symbol(
        &self,
        index: usize,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let symbol = &self.symbols[index];
        let line = symbol.line;
        let is_current = self.current == Some(index);
        h_flex()
            .id(("outline-sym", line))
            .debug_selector(move || {
                let mark = if is_current { "-current" } else { "" };
                format!("outline-sym-L{line}{mark}")
            })
            .role(Role::Button)
            .aria_label(format!("{} {}, line {line}", symbol.kind, symbol.name))
            .h(px(22.0))
            .w_full()
            .pl(px(24.0 + 14.0 * symbol.depth as f32))
            .pr(px(8.0))
            .gap(px(6.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(move |row| row.bg(palette.row_hover))
            .when(is_current, |row| row.bg(palette.row_selected))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(JumpToLine(line))))
            .child(
                Icon::new(symbol.icon())
                    .size(px(13.0))
                    .flex_shrink_0()
                    .text_color(palette.accent_text),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .text_color(palette.text_primary)
                    .child(symbol.name.clone()),
            )
            .into_any_element()
    }

    fn render_body(&self, palette: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let is_reading = self.task.is_some()
            || self
                .document
                .as_ref()
                .is_some_and(|document| document.read(cx).loading);
        match &self.file {
            _ if !self.symbols.is_empty() => {
                let rows = cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .map(|index| this.render_symbol(index, palette, cx))
                        .collect::<Vec<_>>()
                });
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list("rail-outline-rows", self.symbols.len(), rows)
                            .size_full()
                            .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll))
                    .into_any_element()
            }
            None => notice_text(
                "The active editor cannot provide outline information.".into(),
                palette.text_muted,
            ),
            Some(_) if is_reading => {
                render_list_skeleton("outline-loading-skeleton", 5, palette, true)
                    .into_any_element()
            }
            Some((_, file)) => notice_text(
                format!("No symbols found in document ‘{}’", file_name(file)),
                palette.text_muted,
            ),
        }
    }
}

impl Render for Outline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let open = self.open;
        pane_below_tree(open, palette)
            .child(
                h_flex()
                    .child(
                        pane_header("rail-pane-outline", "Outline", open, palette)
                            .mx_0()
                            .flex_1()
                            .min_w_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open = !this.open;
                                this.read_symbols(cx);
                                cx.notify();
                            })),
                    )
                    .when(open, |header| {
                        header.child(
                            ghost_icon_button(
                                "rail-outline-refresh",
                                AssetIcon::RefreshCw,
                                "Refresh outline",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.read_text = None;
                                this.read_symbols(cx);
                            })),
                        )
                    }),
            )
            .when(open, |pane| pane.child(self.render_body(palette, cx)))
    }
}

pub(super) fn pane_below_tree(open: bool, palette: SagePalette) -> Div {
    v_flex()
        .min_h_0()
        .mx(px(4.0))
        .pt(px(2.0))
        .border_t_1()
        .border_color(palette.hairline)
        .when(open, |pane| {
            pane.flex_grow(1.0).flex_basis(px(0.0)).pb(px(4.0))
        })
}

pub(super) fn file_name(file: &ResourceRef) -> &str {
    let path = file.relative_path.as_str();
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}
