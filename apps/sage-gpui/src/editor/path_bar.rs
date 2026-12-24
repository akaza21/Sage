use gpui::{AnyElement, Context, Entity, MouseButton, Role, Task, Window, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;
use sage_workbench_store::EditorValue;

use crate::file_icons::render_file_icon;
use crate::popover::{
    BoundsCell, PopoverDismissRegistry, PopoverPlacement, anchor_from_button_bounds,
    bounds_tracker, clamp_popover_rect, render_anchored_popover,
};
use crate::shell::with_keys;
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, MenuRow, context_menu_surface, menu_caption};

use super::GoToSymbol;
use super::symbols::DocumentSymbol;

const MENU_WIDTH: f32 = 260.0;
const MENU_HEIGHT: f32 = 320.0;

struct PathMenu {
    part: usize,
    folder: String,
    entries: Option<Result<Vec<WorkspaceEntry>, String>>,
    _load: Task<()>,
}

pub(super) struct PathBar {
    state: Entity<WorkbenchState>,
    project_id: String,
    resource: ResourceRef,
    symbol: Option<Option<DocumentSymbol>>,
    menu: Option<PathMenu>,
    bar_bounds: BoundsCell,
    part_bounds: Vec<BoundsCell>,
}

impl PathBar {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        project_id: String,
        resource: ResourceRef,
    ) -> Self {
        let parts = resource.shown_path().split('/').count();
        Self {
            state,
            project_id,
            resource,
            symbol: None,
            menu: None,
            bar_bounds: BoundsCell::default(),
            part_bounds: (0..parts).map(|_| BoundsCell::default()).collect(),
        }
    }

    pub(super) fn show_symbol(
        &mut self,
        symbol: Option<Option<DocumentSymbol>>,
        cx: &mut Context<Self>,
    ) {
        if self.symbol != symbol {
            self.symbol = symbol;
            cx.notify();
        }
    }

    fn render_symbol(&self, palette: SagePalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let symbol = self.symbol.as_ref()?;
        let name = symbol.as_ref().map_or("…", |symbol| &symbol.name);
        let part = h_flex()
            .id("path-symbol")
            .debug_selector(|| format!("path-symbol-{name}"))
            .labeled(with_keys("Go to Symbol", &GoToSymbol, cx))
            .min_w_0()
            .h(px(20.0))
            .px(px(3.0))
            .gap(px(4.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(move |style| style.text_color(palette.text_primary))
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| {
                    state.overlay = Some(ActiveOverlay::GoToSymbol);
                    cx.notify();
                });
            }))
            .children(symbol.as_ref().map(|symbol| {
                Icon::new(symbol.icon())
                    .size(px(13.0))
                    .flex_shrink_0()
                    .text_color(palette.accent_text)
            }))
            .child(div().min_w_0().truncate().child(name.to_owned()));
        Some(part.into_any_element())
    }

    fn menu_id(cx: &Context<Self>) -> String {
        format!("path-menu-{}", cx.entity_id())
    }

    fn toggle_menu(&mut self, part: usize, window: &Window, cx: &mut Context<Self>) {
        let is_open = self.menu.as_ref().is_some_and(|menu| menu.part == part);
        self.menu = None;
        if PopoverDismissRegistry::should_open_on_toggle(&Self::menu_id(cx), is_open, window, cx) {
            let path = &self.resource.relative_path;
            let folder: Vec<&str> = path.split('/').take(part).collect();
            self.show_folder(part, folder.join("/"), cx);
        }
        cx.notify();
    }

    fn show_folder(&mut self, part: usize, folder: String, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let (project_id, root_id) = (self.project_id.clone(), self.resource.root_id.clone());
        let listed = folder.clone();
        let load = cx.spawn(async move |this, cx| {
            let entries = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .list_directory(&project_id, &root_id, &listed)
                        .map(|listing| listing.entries)
                        .map_err(|err| err.public_message())
                })
                .await;
            let _ = this.update(cx, |bar, cx| {
                if let Some(menu) = &mut bar.menu {
                    menu.entries = Some(entries);
                    cx.notify();
                }
            });
        });
        self.menu = Some(PathMenu {
            part,
            folder,
            entries: None,
            _load: load,
        });
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = self.menu.take().is_some();
        if was_open {
            cx.notify();
        }
        was_open
    }

    fn choose(&mut self, part: usize, entry: &WorkspaceEntry, cx: &mut Context<Self>) {
        if entry.kind == "directory" {
            return self.show_folder(part, entry.resource.relative_path.clone(), cx);
        }
        PopoverDismissRegistry::unregister(&Self::menu_id(cx), cx);
        self.close_menu(cx);
        let (project_id, resource) = (self.project_id.clone(), entry.resource.clone());
        self.state.update(cx, |state, cx| {
            state.open_file_tab_for_project(project_id, resource, cx);
        });
    }

    fn render_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let palette = self.state.read(cx).palette();
        let part = menu.part;
        let bar = self.bar_bounds.get().unwrap_or_default();
        let viewport = window.viewport_size();
        let position = clamp_popover_rect(PopoverPlacement {
            anchor: anchor_from_button_bounds(self.part_bounds.get(part)?, bar.origin),
            width: MENU_WIDTH,
            height: MENU_HEIGHT,
            viewport_w: f32::from(viewport.width),
            viewport_h: f32::from(viewport.height),
            container_origin: (f32::from(bar.origin.x), f32::from(bar.origin.y)),
            min_left: 0.0,
            prefer_below: true,
            center_horizontally: false,
            gap_above: 2.0,
            gap_below: 2.0,
        });
        let up = (!menu.folder.is_empty()).then(|| {
            let parent = menu
                .folder
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent);
            let parent = parent.to_owned();
            MenuRow::new("path-menu-up", "..")
                .icon(IconName::ArrowUp)
                .build_compact(&palette)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_folder(part, parent.clone(), cx);
                }))
        });
        let open_path = &self.resource.relative_path;
        let rows = match &menu.entries {
            None => vec![menu_caption("Loading…", &palette).into_any_element()],
            Some(Err(err)) => vec![
                menu_caption(format!("Could not read this folder: {err}"), &palette)
                    .whitespace_normal()
                    .into_any_element(),
            ],
            Some(Ok(entries)) if entries.is_empty() => {
                vec![menu_caption("This folder is empty", &palette).into_any_element()]
            }
            Some(Ok(entries)) => entries
                .iter()
                .map(|entry| self.render_entry(part, entry, open_path, palette, cx))
                .collect(),
        };
        let card = context_menu_surface(&palette).w(px(MENU_WIDTH)).child(
            v_flex()
                .max_h(px(MENU_HEIGHT))
                .children(up)
                .children(rows)
                .overflow_y_scrollbar(),
        );
        let this = cx.weak_entity();
        Some(render_anchored_popover(
            Self::menu_id(cx),
            div()
                .absolute()
                .left(px(position.left))
                .top(px(position.top)),
            card.into_any_element(),
            move |cx| this.update(cx, Self::close_menu).unwrap_or(false),
            cx,
        ))
    }

    fn render_entry(
        &self,
        part: usize,
        entry: &WorkspaceEntry,
        open_path: &str,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = &entry.resource.relative_path;
        let is_folder = entry.kind == "directory";
        let is_on_path = path == open_path || open_path.starts_with(&format!("{path}/"));
        let row = MenuRow::new(format!("path-menu-{path}"), entry.name.clone())
            .icon(if is_folder {
                IconName::Folder
            } else {
                IconName::File
            })
            .color(if is_on_path {
                palette.accent_text
            } else {
                palette.text_body
            });
        let entry = entry.clone();
        row.build_compact(&palette)
            .on_click(cx.listener(move |this, _, _, cx| this.choose(part, &entry, cx)))
            .into_any_element()
    }
}

impl Render for PathBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let palette = state.palette();
        if state.editor_settings.get("breadcrumbs.enabled") == Some(&EditorValue::Bool(false)) {
            return div().w_full().into_any_element();
        }
        let root = state
            .has_multiple_roots()
            .then(|| state.root_display_name(&self.resource.root_id))
            .flatten()
            .map(str::to_owned);
        let path = self.resource.shown_path().to_owned();
        let last = self.part_bounds.len() - 1;
        let chevron = || {
            Icon::new(IconName::ChevronRight)
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(palette.text_dim)
        };
        let mut parts = path.split('/').enumerate().map(|(part, name)| {
            let name = name.to_owned();
            let label = format!("Files next to {name}");
            h_flex()
                .when(part < last, |this| this.min_w(px(16.0)))
                .when(part == last, |this| this.flex_shrink_0().max_w_full())
                .gap(px(2.0))
                .when(part > 0 || root.is_some(), |this| this.child(chevron()))
                .child(
                    h_flex()
                        .id(("path-part", part))
                        .debug_selector(move || format!("path-part-{part}"))
                        .role(Role::Button)
                        .aria_label(label)
                        .relative()
                        .min_w_0()
                        .h(px(20.0))
                        .px(px(3.0))
                        .gap(px(4.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(move |style| style.text_color(palette.text_primary))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_menu(part, window, cx);
                        }))
                        .child(bounds_tracker(self.part_bounds[part].clone()))
                        .when(part == last, |this| {
                            this.child(render_file_icon(&path, 12.0, &palette))
                        })
                        .child(div().min_w_0().truncate().child(name)),
                )
        });
        h_flex()
            .relative()
            .h(px(22.0))
            .w_full()
            .flex_shrink_0()
            .px(px(12.0))
            .gap(px(2.0))
            .bg(palette.card)
            .text_size(px(12.0))
            .text_color(palette.text_muted)
            .child(bounds_tracker(self.bar_bounds.clone()))
            .child(
                h_flex()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(px(2.0))
                    .children(root.clone().map(|name| div().truncate().child(name)))
                    .children(parts.by_ref().take(last)),
            )
            .children(parts)
            .children(self.render_symbol(palette, cx).map(|symbol| {
                h_flex()
                    .min_w(px(16.0))
                    .gap(px(2.0))
                    .child(chevron())
                    .child(symbol)
            }))
            .children(self.render_menu(window, cx))
            .into_any_element()
    }
}
