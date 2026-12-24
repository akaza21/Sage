use gpui::{Action, AnyElement, ClickEvent, Context, SharedString, Window, div, prelude::*, px};
use gpui_component::{Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::editor::{FindInFile, GoToLine, RunSideCommand, SaveFile};
use crate::popover::{
    PopoverDismissRegistry, PopoverPlacement, anchor_from_button_bounds, bounds_tracker,
    clamp_popover_rect, render_anchored_popover,
};
use crate::shell::{keys_of, side_commands, with_keys};
use crate::state::{ActiveOverlay, EditorTab, EditorTabKind, ShownEditorSide, SideCommand};
use crate::theme::SagePalette;
use crate::ui::{MenuRow, context_menu_separator, context_menu_surface, ghost_icon_button};

use super::code_tab::CodeTabView;
use super::diff_inline::{diff_commands, render_diff_buttons};
use super::image_tab::image_format_for_path;
use super::review_bar::{REVIEW_CHAT_PLACES, REVIEW_SCOPES};
use super::{EditorCommand, EditorView};

const MENU_ID: &str = "editor-side-menu";
const MENU_WIDTH: f32 = 330.0;
const MENU_HEIGHT: f32 = 330.0;

type FileCommand = fn(&mut CodeTabView, &mut Window, &mut Context<CodeTabView>);

impl EditorView {
    pub(super) fn render_side_actions(
        &self,
        side: &ShownEditorSide,
        hides_other_side: bool,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = side.active_tab_id.as_ref();
        let tab = shown.and_then(|id| side.tabs.iter().find(|tab| &tab.id == id));
        let changes = tab.and_then(|tab| match &tab.kind {
            EditorTabKind::File {
                project_id,
                resource,
                ..
            } if image_format_for_path(&resource.relative_path).is_none()
                && !resource.is_untitled() =>
            {
                Some((project_id.clone(), resource.clone()))
            }
            _ => None,
        });
        let diff = shown.and_then(|id| self.diff_tabs.get(&(side.at, id.clone())).cloned());
        let diff_buttons =
            diff.map(|view| view.update(cx, |view, cx| render_diff_buttons(view, cx)));
        let state = self.state.read(cx);
        let request_shown = state
            .editor_chat()
            .filter(|_| changes.is_some())
            .map(|(chat, _)| state.is_request_pinned(chat));
        let can_split = state.can_run_side_command(SideCommand::SplitRight);
        let button = |id, icon, label: SharedString| {
            ghost_icon_button(id, icon, label)
                .with_size(px(21.0))
                .size(px(26.0))
                .text_color(palette.text_secondary)
        };
        let side_button = |id, icon, command| {
            let label = side_commands().find(|(it, _)| *it == command);
            let label = label.map_or("", |(_, label)| label);
            button(id, icon, with_keys(label, &RunSideCommand(command), cx)).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.state
                        .update(cx, |st, cx| st.run_side_command(command, cx));
                },
            ))
        };
        h_flex()
            .min_w_0()
            .h_full()
            .px(px(6.0))
            .gap(px(2.0))
            .children(diff_buttons)
            .when_some(request_shown, |this, is_shown| {
                let label = if is_shown {
                    "Hide the original request"
                } else {
                    "Show the original request"
                };
                this.child(
                    button("editor-original-request", AssetIcon::Quote, label.into())
                        .debug_selector(|| "editor-original-request".into())
                        .selected(is_shown)
                        .on_click(|_, window, cx| {
                            let command = EditorCommand::ToggleOriginalRequest;
                            window.dispatch_action(Box::new(command), cx);
                        }),
                )
            })
            .when_some(changes, |this, (project_id, resource)| {
                this.child(
                    button(
                        "editor-open-changes",
                        AssetIcon::FileDiff,
                        "Open Changes".into(),
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            let (project_id, resource) = (project_id.clone(), resource.clone());
                            this.state.update(cx, |st, cx| {
                                st.open_diff_tab_for_project(project_id, resource, cx);
                            });
                        },
                    )),
                )
            })
            .when(
                tab.is_some_and(|tab| matches!(tab.kind, EditorTabKind::Settings)),
                |this| {
                    this.child(
                        button(
                            "editor-keyboard-shortcuts",
                            AssetIcon::Keyboard,
                            "Open Keyboard Shortcuts".into(),
                        )
                        .on_click(|_, window, cx| {
                            let command = EditorCommand::KeyboardShortcuts;
                            window.dispatch_action(Box::new(command), cx);
                        }),
                    )
                },
            )
            .when(can_split, |this| {
                this.child(
                    side_button(
                        "editor-split",
                        AssetIcon::SquareSplitHorizontal,
                        SideCommand::SplitRight,
                    )
                    .debug_selector(|| "editor-split".into()),
                )
            })
            .when(hides_other_side, |this| {
                this.child(
                    side_button(
                        "editor-other-side",
                        AssetIcon::ArrowLeftRight,
                        SideCommand::FocusOther,
                    )
                    .debug_selector(|| "editor-other-side".into()),
                )
            })
            .when(tab.is_some(), |this| {
                this.child(
                    div()
                        .relative()
                        .debug_selector(|| "editor-side-more".into())
                        .child(bounds_tracker(self.side_menu_button.clone()))
                        .child(
                            button("editor-side-more", AssetIcon::Ellipsis, "More".into())
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    let is_open = this.side_menu_open;
                                    this.side_menu_open =
                                        PopoverDismissRegistry::should_open_on_toggle(
                                            MENU_ID, is_open, window, cx,
                                        );
                                    cx.notify();
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    fn close_side_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = std::mem::take(&mut self.side_menu_open);
        if was_open {
            cx.notify();
        }
        was_open
    }

    fn review_rows(&self, palette: SagePalette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let session = state.editor_review.session.clone();
        let is_shown = state.active_editor_tab_id.as_deref() == Some(EditorTab::REVIEW_ID);
        let Some(session) = session.filter(|_| is_shown) else {
            return Vec::new();
        };
        let scopes = REVIEW_SCOPES.iter();
        let scopes = scopes.map(|(label, choice)| (*label, choice));
        let places = REVIEW_CHAT_PLACES.iter();
        let places = places.map(|(_, label, choice)| (*label, choice));
        scopes
            .chain(places)
            .map(|(label, choice)| {
                MenuRow::new(format!("side-menu-{label}"), label)
                    .checked(choice.is_chosen(self.state.read(cx), &session))
                    .build_compact(&palette)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_side_menu(cx);
                        choice.choose(&this.state, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn render_side_menu(
        &self,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.side_menu_open {
            return None;
        }
        let root = self.root_bounds.get().unwrap_or_default();
        let viewport = window.viewport_size();
        let position = clamp_popover_rect(PopoverPlacement {
            anchor: anchor_from_button_bounds(&self.side_menu_button, root.origin),
            width: MENU_WIDTH,
            height: MENU_HEIGHT,
            viewport_w: f32::from(viewport.width),
            viewport_h: f32::from(viewport.height),
            container_origin: (f32::from(root.origin.x), f32::from(root.origin.y)),
            min_left: 8.0,
            prefer_below: true,
            center_horizontally: false,
            gap_above: 2.0,
            gap_below: 2.0,
        });
        let code = self.active_code_view(cx);
        let can_save = code
            .as_ref()
            .is_some_and(|view| view.read(cx).document.read(cx).can_save());
        let can_revert = can_save && EditorCommand::RevertFile.can_run(self.state.read(cx));
        let file_commands: [(&str, Option<&dyn Action>, bool, FileCommand); 4] = [
            (
                "Find & Replace",
                Some(&FindInFile),
                true,
                CodeTabView::toggle_find,
            ),
            ("Go to Line", Some(&GoToLine), true, |view, _, cx| {
                view.open_in_notch(ActiveOverlay::GoToLine, cx);
            }),
            ("Save", Some(&SaveFile), can_save, |view, _, cx| {
                view.document
                    .update(cx, |document, cx| document.save_now(cx));
            }),
            ("Revert", None, can_revert, |view, _, cx| {
                view.document
                    .update(cx, |document, cx| document.ask_to_revert(true, cx));
            }),
        ];
        let file_rows: Vec<AnyElement> = code
            .into_iter()
            .flat_map(|view| {
                file_commands.map(|(label, action, enabled, run)| {
                    (view.clone(), label, action, enabled, run)
                })
            })
            .map(|(view, label, action, enabled, run)| {
                MenuRow::new(format!("side-menu-{label}"), label)
                    .shortcut(action.map_or_else(String::new, |it| keys_of(it, cx)))
                    .disabled(!enabled)
                    .build_compact(&palette)
                    .when(enabled, |row| {
                        row.on_click(cx.listener(move |this, _, window, cx| {
                            this.close_side_menu(cx);
                            view.update(cx, |view, cx| run(view, window, cx));
                        }))
                    })
                    .into_any_element()
            })
            .collect();
        let diff = self.active_diff_view(cx);
        let diff_rows = diff.into_iter().flat_map(|view| {
            diff_commands(view.read(cx))
                .into_iter()
                .map(move |command| (view.clone(), command))
        });
        let diff_rows: Vec<AnyElement> = diff_rows
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(view, command)| {
                MenuRow::new(format!("side-menu-{}", command.label), command.label)
                    .shortcut(command.keys(cx))
                    .disabled(!command.is_enabled)
                    .build_compact(&palette)
                    .when(command.is_enabled, |row| {
                        row.on_click(cx.listener(move |this, _, window, cx| {
                            this.close_side_menu(cx);
                            view.update(cx, |view, cx| command.run(view, window, cx));
                        }))
                    })
                    .into_any_element()
            })
            .collect();
        let file_rows: Vec<AnyElement> = file_rows.into_iter().chain(diff_rows).collect();
        let review_rows = self.review_rows(palette, cx);
        let state = self.state.read(cx);
        let side_rows = side_commands()
            .filter(|(command, _)| state.can_run_side_command(*command))
            .map(|(command, label)| {
                MenuRow::new(format!("side-menu-{command:?}"), label)
                    .shortcut(keys_of(&RunSideCommand(command), cx))
                    .build_compact(&palette)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_side_menu(cx);
                        this.state
                            .update(cx, |st, cx| st.run_side_command(command, cx));
                    }))
            });
        let card = context_menu_surface(&palette)
            .w(px(MENU_WIDTH))
            .child(
                v_flex()
                    .when(!file_rows.is_empty(), |this| {
                        this.children(file_rows)
                            .child(context_menu_separator(&palette))
                    })
                    .when(!review_rows.is_empty(), |this| {
                        this.children(review_rows)
                            .child(context_menu_separator(&palette))
                    })
                    .children(side_rows),
            )
            .into_any_element();
        let this = cx.weak_entity();
        Some(render_anchored_popover(
            MENU_ID,
            div()
                .absolute()
                .left(px(position.left))
                .top(px(position.top)),
            card,
            move |cx| this.update(cx, Self::close_side_menu).unwrap_or(false),
            cx,
        ))
    }
}
