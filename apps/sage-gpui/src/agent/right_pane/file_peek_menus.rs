//! Empty "Open file" landing and "Open ▾" dropdown menu for the right-pane file preview (`F2`, `F3`).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::resource::ResourceRef;

use crate::theme::SagePalette;

use super::AgentRightPane;

/// Returns `true` for executable or script extensions that must NOT be launched directly by a
/// one-click "Open externally" action (`A4` / S1).
pub(super) fn is_executable_or_script_path(path: &str) -> bool {
    let Some(ext) = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()) else {
        return false;
    };
    matches!(
        ext.as_str(),
        "exe"
            | "bat"
            | "cmd"
            | "ps1"
            | "psm1"
            | "psd1"
            | "msi"
            | "msp"
            | "lnk"
            | "vbs"
            | "vbe"
            | "js"
            | "jse"
            | "mjs"
            | "cjs"
            | "wsf"
            | "wsh"
            | "sh"
            | "bash"
            | "zsh"
            | "com"
            | "scr"
            | "pif"
            | "hta"
            | "jar"
            | "reg"
            | "msc"
            | "app"
            | "command"
            | "dll"
            | "cpl"
            | "dmg"
            | "pkg"
            | "appimage"
            | "run"
            | "py"
            | "rb"
            | "pl"
    )
}

pub(super) fn trigger_reveal_in_folder(
    state: &gpui::Entity<crate::state::WorkbenchState>,
    res: &ResourceRef,
    cx: &mut gpui::App,
) {
    let resolved = {
        let s = state.read(cx);
        s.active_project
            .as_ref()
            .map(|pr| s.runtime.resolve_resource_path(&pr.id, res))
    };
    let err_msg = match resolved {
        Some(Ok((path, _))) => {
            let raw = path.to_string_lossy();
            if raw.starts_with(r"\\") && !raw.starts_with(r"\\?\") {
                Some("Refusing to reveal UNC network path.".to_owned())
            } else {
                let clean = std::path::Path::new(raw.strip_prefix(r"\\?\").unwrap_or(&raw));
                let target = clean.parent().unwrap_or(clean);
                match url::Url::from_file_path(target) {
                    Ok(folder_url) => {
                        cx.open_url(folder_url.as_str());
                        None
                    }
                    Err(()) => Some("Unable to resolve local folder URL.".to_owned()),
                }
            }
        }
        Some(Err(err)) => Some(err.to_string()),
        None => Some("No active project.".into()),
    };
    if let Some(msg) = err_msg {
        state.update(cx, |s, cx| {
            s.push_toast(msg, true);
            cx.notify();
        });
    }
}

pub(super) fn trigger_external_open(
    state: &gpui::Entity<crate::state::WorkbenchState>,
    res: &ResourceRef,
    cx: &mut gpui::App,
) {
    let resolved = {
        let s = state.read(cx);
        s.active_project
            .as_ref()
            .map(|pr| s.runtime.resolve_resource_path(&pr.id, res))
    };
    let err_msg = match resolved {
        Some(Ok((path, _))) => {
            let raw = path.to_string_lossy();
            if raw.starts_with(r"\\") && !raw.starts_with(r"\\?\") {
                Some("Refusing to open UNC network path externally.".to_owned())
            } else {
                let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
                match url::Url::from_file_path(clean) {
                    Ok(file_url) => {
                        cx.open_url(file_url.as_str());
                        None
                    }
                    Err(()) => Some("Unable to resolve local file URL.".to_owned()),
                }
            }
        }
        Some(Err(err)) => Some(err.to_string()),
        None => Some("No active project.".into()),
    };
    if let Some(msg) = err_msg {
        state.update(cx, |s, cx| {
            s.push_toast(msg, true);
            cx.notify();
        });
    }
}

pub(super) fn render_open_file_empty(
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let ent = cx.entity();
    let tree_open = pane.file_tree.open;

    let top_bar = h_flex()
        .h(px(40.0))
        .flex_shrink_0()
        .items_center()
        .justify_end()
        .px(px(10.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(
            Button::new("rp-file-tree-toggle-empty")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::FolderOpen)
                .tooltip(if tree_open {
                    "Hide workspace tree"
                } else {
                    "Show workspace tree"
                })
                .when(tree_open, |b| b.text_color(p.accent))
                .on_click(move |_, _, cx| {
                    ent.update(cx, |this, cx| {
                        this.file_tree.open = !this.file_tree.open;
                        cx.notify();
                    });
                }),
        );

    let center = v_flex()
        .flex_1()
        .min_h_0()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(24.0))
        .child(
            Icon::new(IconName::FolderOpen)
                .size(px(24.0))
                .text_color(p.text_muted),
        )
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .child("Open file"),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child("Select a file from the workspace tree"),
        );

    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .child(top_bar)
        .child(center)
        .into_any_element()
}

pub(super) fn render_open_menu(
    pane: &AgentRightPane,
    res: &ResourceRef,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let ent_ed = cx.entity();
    let ent_ext = cx.entity();
    let res_ed = res.clone();
    let res_ext = res.clone();
    let st_ed = pane.state.clone();
    let st_ext = pane.state.clone();
    let hover = p.row_hover;

    v_flex()
        .id("rp-file-open-menu")
        .absolute()
        .top(px(42.0))
        .right(px(36.0))
        .w(px(176.0))
        .p(px(4.0))
        .gap(px(2.0))
        .rounded(px(9.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .id("rp-file-open-editor")
                .h(px(28.0))
                .px(px(8.0))
                .gap(px(7.0))
                .rounded(px(6.0))
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    ent_ed.update(cx, |this, _| this.file_open_menu = false);
                    let r = res_ed.clone();
                    st_ed.update(cx, |s, cx| s.open_file_tab(r, cx));
                })
                .child(
                    Icon::new(IconName::FileText)
                        .size(px(13.0))
                        .text_color(p.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_primary)
                        .child("Open in Editor"),
                ),
        )
        .child({
            let dangerous = is_executable_or_script_path(&res.relative_path);
            h_flex()
                .id("rp-file-open-external")
                .h(px(28.0))
                .px(px(8.0))
                .gap(px(7.0))
                .rounded(px(6.0))
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    ent_ext.update(cx, |this, cx| {
                        this.file_open_menu = false;
                        cx.notify();
                    });
                    if dangerous {
                        trigger_reveal_in_folder(&st_ext, &res_ext, cx);
                    } else {
                        trigger_external_open(&st_ext, &res_ext, cx);
                    }
                })
                .child(
                    Icon::new(if dangerous {
                        IconName::FolderOpen
                    } else {
                        IconName::ExternalLink
                    })
                    .size(px(13.0))
                    .text_color(p.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_primary)
                        .child(if dangerous {
                            "Reveal in folder"
                        } else {
                            "Open externally"
                        }),
                )
        })
        .into_any_element()
}
