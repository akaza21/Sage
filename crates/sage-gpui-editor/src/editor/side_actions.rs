use gpui::{
    Action, AnyElement, App, ClickEvent, Context, SharedString, Window, div, prelude::*, px,
};
use gpui_component::{Selectable as _, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::editor::{FindInFile, GoToLine, RunSideCommand, SaveFile};
use sage_gpui_core::popover::{PopoverDismissRegistry, anchor_from_button_bounds, bounds_tracker};
use sage_gpui_core::shell_shared::command_list::side_commands;
use sage_gpui_core::shell_shared::keybindings::{keys_of, with_keys};
use sage_gpui_core::state::{
    ActiveOverlay, EditorTab, EditorTabKind, ShownEditorSide, SideCommand,
};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{
    ContextMenu, ContextMenuItem, Labeled as _, SegmentSize, ghost_icon_button, segment_pill,
    segmented_bar,
};

use super::code_document::CodeDocument;
use super::code_tab::CodeTabView;
use super::diff_inline::{diff_commands, render_diff_buttons};
use super::image_tab::image_format_for_path;
use super::markdown_preview::is_markdown_path;
use super::review_bar::{REVIEW_CHAT_PLACES, REVIEW_SCOPES};
use super::{EditorCommand, EditorView};

const MENU_ID: &str = "editor-side-menu";
const MENU_WIDTH: f32 = 330.0;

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
        let markdown_tab = tab.and_then(|tab| match &tab.kind {
            EditorTabKind::File { resource, .. } if is_markdown_path(&resource.relative_path) => {
                Some(tab.id.clone())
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
        let button = |id: &'static str, icon, label: SharedString| {
            ghost_icon_button(id, icon, label)
                .debug_selector(move || String::from(id))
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
        let side_at = side.at;
        let md_switch = markdown_tab.map(|tab_id| {
            let is_preview = self.markdown_previews.contains(&(side_at, tab_id.clone()));
            let too_large =
                self.code_tabs
                    .get(&(side_at, tab_id.clone()))
                    .is_some_and(|(view, _)| {
                        let v = view.read(cx);
                        let d = v.document.read(cx);
                        super::markdown_preview::is_markdown_too_large_for_preview(
                            v.large_file,
                            d.text.len(),
                        ) || super::markdown_preview::is_markdown_too_large_for_preview(
                            d.large_file,
                            d.text.len(),
                        )
                    });
            let mod_key = if cfg!(target_os = "macos") {
                "Cmd"
            } else {
                "Ctrl"
            };
            let (preview_tab, code_tab) = (tab_id.clone(), tab_id);
            let preview_tip = if too_large {
                format!(
                    "Preview disabled for large Markdown files (> {} KiB)",
                    super::markdown_preview::MARKDOWN_PREVIEW_MAX_BYTES / 1024
                )
            } else {
                format!("Preview Markdown ({mod_key}+Shift+V · Alt+Click to open beside)")
            };
            let preview_pill = segment_pill(
                "editor-md-mode-preview",
                "Preview",
                None,
                is_preview && !too_large,
                SegmentSize::Compact,
                palette,
                cx.listener(move |this, click: &ClickEvent, window, cx| {
                    if too_large {
                        return;
                    }
                    if click.modifiers().alt {
                        this.open_markdown_preview_beside(side_at, preview_tab.clone(), window, cx);
                    } else {
                        this.set_markdown_preview(side_at, preview_tab.clone(), true, window, cx);
                    }
                }),
            )
            .when(too_large, |el| el.opacity(0.45).cursor_default())
            .labeled(preview_tip);
            let code_pill = segment_pill(
                "editor-md-mode-code",
                "Code",
                None,
                !is_preview || too_large,
                SegmentSize::Compact,
                palette,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.set_markdown_preview(side_at, code_tab.clone(), false, window, cx);
                }),
            )
            .labeled(format!("Edit Markdown source ({mod_key}+Shift+V)"));
            segmented_bar(palette)
                .debug_selector(|| "editor-md-mode-switch".to_owned())
                .flex_nowrap()
                .flex_shrink_0()
                .mr(px(2.0))
                .child(preview_pill)
                .child(code_pill)
        });
        h_flex()
            .min_w_0()
            .h_full()
            .px(px(6.0))
            .gap(px(2.0))
            .children(diff_buttons)
            .children(md_switch)
            .when_some(request_shown, |this, is_shown| {
                let label = if is_shown {
                    "Hide the original request"
                } else {
                    "Show the original request"
                };
                this.child(
                    button("editor-original-request", AssetIcon::Quote, label.into())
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
            .when(can_split, |this| {
                this.child(side_button(
                    "editor-split",
                    AssetIcon::SquareSplitHorizontal,
                    SideCommand::SplitRight,
                ))
            })
            .when(hides_other_side, |this| {
                this.child(side_button(
                    "editor-other-side",
                    AssetIcon::ArrowLeftRight,
                    SideCommand::FocusOther,
                ))
            })
            .when(tab.is_some(), |this| {
                this.child(
                    div()
                        .relative()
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

    fn review_rows(&self, cx: &App) -> Vec<ContextMenuItem> {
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
                let state = self.state.clone();
                let is_chosen = choice.is_chosen(state.read(cx), &session);
                ContextMenuItem::new(format!("side-menu-{label}"), label, move |_, cx| {
                    choice.choose(&state, cx);
                })
                .checked(is_chosen)
            })
            .collect()
    }

    pub(super) fn render_side_menu(
        &self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.side_menu_open {
            return None;
        }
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
                view.state
                    .update(cx, |s, cx| s.show_overlay(ActiveOverlay::GoToLine, cx));
            }),
            ("Save", Some(&SaveFile), can_save, |view, _, cx| {
                view.in_document(cx, CodeDocument::save_now);
            }),
            ("Revert", None, can_revert, |view, _, cx| {
                view.in_document(cx, |document, cx| document.ask_to_revert(true, cx));
            }),
        ];
        let file_rows = code.into_iter().flat_map(|view| {
            file_commands.map(|(label, action, enabled, run)| {
                let view = view.clone();
                ContextMenuItem::new(format!("side-menu-{label}"), label, move |window, cx| {
                    view.update(cx, |view, cx| run(view, window, cx));
                })
                .keys(action.map_or_else(String::new, |it| keys_of(it, cx)))
                .only_if(enabled)
            })
        });
        let diff = self.active_diff_view(cx);
        let commands = diff.map(|view| (diff_commands(view.read(cx)), view));
        let diff_rows = commands.into_iter().flat_map(|(commands, view)| {
            let cx: &App = cx;
            commands.into_iter().map(move |command| {
                let (view, label) = (view.clone(), command.label);
                let (keys, enabled) = (command.keys(cx), command.is_enabled);
                ContextMenuItem::new(format!("side-menu-{label}"), label, move |window, cx| {
                    view.update(cx, |view, cx| command.run(view, window, cx));
                })
                .keys(keys)
                .only_if(enabled)
            })
        });
        let state = self.state.read(cx);
        let active_side = state.active_editor_side();
        let md_tab = state.active_editor_tab_id.as_deref().and_then(|id| {
            state.editor_tabs.iter().find_map(|tab| match &tab.kind {
                EditorTabKind::File { resource, .. }
                    if tab.id == id && is_markdown_path(&resource.relative_path) =>
                {
                    Some(tab.id.clone())
                }
                _ => None,
            })
        });
        let md_rows: Vec<ContextMenuItem> = md_tab
            .map(|tab_id| {
                let is_preview = self
                    .markdown_previews
                    .contains(&(active_side, tab_id.clone()));
                let mod_key = if cfg!(target_os = "macos") {
                    "Cmd"
                } else {
                    "Ctrl"
                };
                let (view_toggle, view_beside) = (cx.weak_entity(), cx.weak_entity());
                let (id_toggle, id_beside) = (tab_id.clone(), tab_id);
                let toggle_label = if is_preview {
                    "Edit Markdown Source"
                } else {
                    "Preview Markdown"
                };
                vec![
                    ContextMenuItem::new("side-menu-md-toggle", toggle_label, move |window, cx| {
                        let _ = view_toggle.update(cx, |this, cx| {
                            this.toggle_markdown_preview(
                                active_side,
                                id_toggle.clone(),
                                window,
                                cx,
                            );
                        });
                    })
                    .keys(format!("{mod_key}+Shift+V")),
                    ContextMenuItem::new(
                        "side-menu-md-beside",
                        "Open Preview to the Side",
                        move |window, cx| {
                            let _ = view_beside.update(cx, |this, cx| {
                                this.open_markdown_preview_beside(
                                    active_side,
                                    id_beside.clone(),
                                    window,
                                    cx,
                                );
                            });
                        },
                    )
                    .keys(format!("{mod_key}+Alt+V")),
                ]
            })
            .unwrap_or_default();
        let side_rows = side_commands()
            .filter(|(command, _)| state.can_run_side_command(*command))
            .map(|(command, label)| {
                let state = self.state.clone();
                ContextMenuItem::new(format!("side-menu-{command:?}"), label, move |_, cx| {
                    state.update(cx, |st, cx| st.run_side_command(command, cx));
                })
                .keys(keys_of(&RunSideCommand(command), cx))
            });
        let groups = vec![
            md_rows
                .into_iter()
                .chain(file_rows)
                .chain(diff_rows)
                .collect(),
            self.review_rows(cx),
            side_rows.collect(),
        ];
        let at = anchor_from_button_bounds(&self.side_menu_button, window.mouse_position());
        let view = cx.weak_entity();
        let close = move |cx: &mut App| view.update(cx, Self::close_side_menu).unwrap_or(false);
        let menu = ContextMenu::new(MENU_ID, at, groups).width(MENU_WIDTH);
        Some(menu.render(palette, window, close, cx))
    }
}
