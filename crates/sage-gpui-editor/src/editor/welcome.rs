//! The Welcome page: start something, open a recent folder, choose what opens at the start.

use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, Role, SharedString, Stateful, accesskit::Toggled,
    div, prelude::*, px, relative,
};
use gpui_component::{Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::EditorView;
use super::menu_commands::EditorCommand;
use sage_gpui_core::shell_shared::keybindings::CloneRepository;
use sage_gpui_core::state::{WorkbenchState, prompt_open_project_folder};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{check_mark, words};

pub(super) fn render_welcome(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let shown = state.read(cx);
    let has_folder = shown.active_repo_project().is_some();
    let at_start = shown.shows_welcome_at_start();
    let recent: Vec<_> = shown
        .recent_folders()
        .into_iter()
        .map(|project| {
            let folder = project.clone();
            let path = project.parent_path.clone();
            let open = cx.listener(move |editor, _: &ClickEvent, _, cx| {
                editor
                    .state
                    .update(cx, |state, cx| state.open_recent_folder(&folder, cx));
            });
            let key = SharedString::from(format!("welcome-recent-{}", project.id));
            h_flex()
                .w_full()
                .h(px(26.0))
                .gap(px(12.0))
                .child(
                    link(key, project.name.clone().into(), palette, None)
                        .flex_shrink_0()
                        .max_w(relative(0.6))
                        .on_click(open),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(ui_px(13.0))
                        .text_color(palette.text_muted)
                        .children(path),
                )
        })
        .collect();

    let folder = state.clone();
    let start = column("Start", palette)
        .when(has_folder, |start| {
            start.child(
                start_link(
                    "welcome-new-file",
                    AssetIcon::FilePlus,
                    "New File…",
                    palette,
                )
                .on_click(cx.listener(|editor, _, window, cx| {
                    editor.run_command(EditorCommand::NewFile, window, cx);
                })),
            )
        })
        .child(
            start_link(
                "welcome-open-folder",
                AssetIcon::FolderOpen,
                "Open Folder…",
                palette,
            )
            .on_click(move |_, _, cx| prompt_open_project_folder(folder.clone(), cx)),
        )
        .child(
            start_link(
                "welcome-clone",
                AssetIcon::GitBranch,
                "Clone Git Repository…",
                palette,
            )
            .on_click(|_, window, cx| window.dispatch_action(Box::new(CloneRepository), cx)),
        );
    let columns = h_flex()
        .items_start()
        .flex_wrap()
        .gap_x(px(60.0))
        .gap_y(px(26.0))
        .child(start)
        .when(!recent.is_empty(), |columns| {
            columns.child(column("Recent", palette).children(recent))
        });

    let startup_box = h_flex()
        .id("welcome-at-start")
        .debug_selector(|| "welcome-at-start".to_owned())
        .role(Role::CheckBox)
        .aria_label("Show welcome page on startup")
        .aria_toggled(if at_start {
            Toggled::True
        } else {
            Toggled::False
        })
        .tab_index(0)
        .mt(px(54.0))
        .mx_auto()
        .px(px(6.0))
        .gap(px(9.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .focus_visible(move |choice| choice.bg(palette.row_selected))
        .text_size(ui_px(13.0))
        .line_height(ui_px(18.0))
        .text_color(palette.text_body)
        .child(check_mark(at_start, palette))
        .child("Show welcome page on startup")
        .on_click(cx.listener(|editor, _, _, cx| {
            editor
                .state
                .update(cx, |state, cx| state.toggle_welcome_at_start(cx));
        }));

    div()
        .id("editor-welcome")
        .size_full()
        .overflow_y_scroll()
        .bg(palette.card)
        .child(
            v_flex()
                .w_full()
                .max_w(px(760.0))
                .mx_auto()
                .pt(px(96.0))
                .px(px(30.0))
                .pb(px(30.0))
                .text_color(palette.text_primary)
                .child(
                    div()
                        .text_size(ui_px(35.0))
                        .line_height(ui_px(42.0))
                        .font_medium()
                        .child("Sage"),
                )
                .child(
                    words(
                        18.0,
                        palette.text_secondary,
                        "Editing, side by side with your agents",
                    )
                    .mt(px(10.0))
                    .mb(px(44.0))
                    .line_height(ui_px(26.0)),
                )
                .child(columns)
                .child(startup_box),
        )
        .into_any_element()
}

fn column(title: &'static str, palette: SagePalette) -> Div {
    v_flex().flex_1().min_w(px(240.0)).items_start().child(
        words(19.5, palette.text_primary, title)
            .mb(px(10.0))
            .line_height(ui_px(28.0))
            .font_medium(),
    )
}

fn start_link(
    id: &'static str,
    icon: AssetIcon,
    label: &'static str,
    palette: SagePalette,
) -> Stateful<Div> {
    let icon = Icon::new(icon).size(px(16.0));
    link(id, label.into(), palette, Some(icon))
}

fn link(
    id: impl Into<SharedString>,
    label: SharedString,
    palette: SagePalette,
    icon: Option<Icon>,
) -> Stateful<Div> {
    let id = id.into();
    h_flex()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .h(px(26.0))
        .gap(px(8.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .text_size(ui_px(13.0))
        .text_color(palette.accent_text)
        .hover(|link| link.underline())
        .focus_visible(move |link| link.bg(palette.row_selected))
        .children(icon)
        .child(div().min_w_0().truncate().child(label))
}
