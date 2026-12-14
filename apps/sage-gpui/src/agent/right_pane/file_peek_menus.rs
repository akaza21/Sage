//! Empty "Open file" landing and "Open ▾" dropdown menu for the right-pane file preview (`F2`, `F3`).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::resource::ResourceRef;

use crate::theme::SagePalette;

use super::AgentRightPane;

/// Fail-closed allow-list of non-executable document, media, config, and source-code extensions
/// permitted for one-click "Open externally" (`A4` / `A5`). Everything else — including scripts,
/// executables, macro-enabled Office files (`.docm`/`.xlsm`/`.pptm`), installers (`.appx`/`.msix`),
/// `.py`/`.pyw`/`.dll`/`.url`/`.jar`/`.scr`/`.com`/`.hta`/`.wsf`/`.reg`, unknown extensions, and
/// extension-less files — falls back to "Reveal in folder".
pub fn is_safe_external_open_path(path: &str) -> bool {
    let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let Some((stem, ext)) = file_name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() {
        return false;
    }
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "txt"
            | "md"
            | "markdown"
            | "mdx"
            | "rst"
            | "adoc"
            | "log"
            | "csv"
            | "tsv"
            | "json"
            | "jsonc"
            | "jsonl"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "xml"
            | "css"
            | "scss"
            | "less"
            | "sql"
            | "graphql"
            | "gql"
            | "proto"
            | "rs"
            | "go"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "cxx"
            | "java"
            | "kt"
            | "kts"
            | "swift"
            | "cs"
            | "fs"
            | "ts"
            | "tsx"
            | "jsx"
            | "vue"
            | "svelte"
            | "dart"
            | "zig"
            | "nim"
            | "lua"
            | "ex"
            | "exs"
            | "erl"
            | "hs"
            | "ml"
            | "clj"
            | "scala"
            | "r"
            | "tf"
            | "hcl"
            | "nix"
            | "lock"
            | "diff"
            | "patch"
            | "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "ico"
            | "avif"
            | "tif"
            | "tiff"
            | "mp3"
            | "wav"
            | "ogg"
            | "flac"
            | "m4a"
            | "mp4"
            | "webm"
            | "mov"
            | "mkv"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "rtf"
            | "epub"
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
    cx: &mut Context<AgentRightPane>,
) -> AnyElement {
    let ent_ed = cx.entity();
    let ent_ext = cx.entity();
    let ent_dismiss = cx.entity();
    let res_ed = res.clone();
    let res_ext = res.clone();
    let st_ed = pane.state.clone();
    let st_ext = pane.state.clone();
    let hover = p.row_hover;

    let card =
        crate::popover::popover_surface(p)
            .w(px(176.0))
            .p(px(4.0))
            .gap(px(2.0))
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
                let safe_open = is_safe_external_open_path(&res.relative_path);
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
                        if safe_open {
                            trigger_external_open(&st_ext, &res_ext, cx);
                        } else {
                            trigger_reveal_in_folder(&st_ext, &res_ext, cx);
                        }
                    })
                    .child(
                        Icon::new(if safe_open {
                            IconName::ExternalLink
                        } else {
                            IconName::FolderOpen
                        })
                        .size(px(13.0))
                        .text_color(p.text_muted),
                    )
                    .child(div().text_size(px(12.0)).text_color(p.text_primary).child(
                        if safe_open {
                            "Open externally"
                        } else {
                            "Reveal in folder"
                        },
                    ))
            })
            .into_any_element();

    let anchor = div().absolute().top(px(42.0)).right(px(36.0));
    crate::popover::render_anchored_popover(
        "rp-file-open-menu",
        anchor,
        card,
        move |cx| {
            ent_dismiss.update(cx, |this, cx| {
                if std::mem::take(&mut this.file_open_menu) {
                    cx.notify();
                    true
                } else {
                    false
                }
            })
        },
        cx,
    )
}
