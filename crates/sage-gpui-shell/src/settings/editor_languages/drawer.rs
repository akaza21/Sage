use gpui::{AnyElement, Context, Entity, ParentElement, Styled, WeakEntity, prelude::*, px};
use gpui_component::input::Input;
use gpui_component::{IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_lsp::{InstallMethod, ServerId, ServerSpec};

use super::{EditorLanguagesView, shown_root};
use crate::settings::editor_choices::lsp_install_cmd;
use crate::settings::rows::{error_text, input_well};
use crate::settings::ui::{
    action_button, card_row, muted_text, subtle_action_button, utilization_bar,
};
use sage_gpui_core::runtime::{LspCatalogEntry, LspDownloadState};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::toast;

impl EditorLanguagesView {
    fn remove_install(&mut self, spec: &'static ServerSpec, cx: &mut Context<Self>) {
        let lsp = self.state.read(cx).runtime.lsp().clone();
        if !lsp.begin_removal(spec.id) {
            return;
        }
        cx.notify();
        let removal = cx.background_spawn(async move { lsp.finish_removal(spec.id) });
        let state = self.state.clone();
        cx.spawn(async move |_, cx| {
            let removed = removal.await;
            let is_error = removed.is_err();
            let words = removed.map_or_else(
                |err| err.public_message(),
                |()| format!("Removed managed {}.", spec.display_name),
            );
            cx.update(|cx| {
                let shown = state.read(cx);
                let project = shown_root(shown);
                let lsp = shown.runtime.lsp();
                lsp.refresh_installed_async(project.as_deref());
                toast(&state, words, is_error, cx);
            });
        })
        .detach();
    }
}

pub(super) fn render_drawer(
    view: &EditorLanguagesView,
    e: LspCatalogEntry,
    pal: SagePalette,
    mono: &gpui::SharedString,
    cx: &mut Context<EditorLanguagesView>,
) -> AnyElement {
    let (spec, id, en) = (e.spec, e.spec.id, e.enabled);
    let downloading = e.is_installing();
    let save_btn = action_button(
        format!("lsp-save-path-{}", id.id()),
        "Save Path",
        IconName::Check,
        false,
        pal,
        cx.listener(move |t, _, _, cx| t.save_path(spec, en, cx)),
    );
    let clr_btn = e.custom_path.is_some().then(|| {
        subtle_action_button(
            format!("lsp-clr-{}", id.id()),
            "Clear",
            pal,
            cx.listener(move |t, _, w, cx| {
                let lsp = t.state.read(cx).runtime.lsp().clone();
                let res = if en {
                    lsp.clear_server_override(id)
                } else {
                    lsp.set_server_override(id, None, en)
                };
                if let Err(err) = res {
                    toast(&t.state, err.public_message(), true, cx);
                }
                t.path_input.update(cx, |i, cx| i.set_value("", w, cx));
                cx.notify();
            }),
        )
    });
    let rm_btn = e.managed_installed.then(|| {
        action_button(
            format!("lsp-rm-{}", id.id()),
            "Remove",
            AssetIcon::Trash,
            e.is_removing || downloading,
            pal,
            cx.listener(move |t, _, _, cx| t.remove_install(spec, cx)),
        )
    });
    let path_well = input_well(Input::new(&view.path_input), pal.well(), pal)
        .flex_1()
        .min_w(px(220.0));
    let path_row = h_flex()
        .gap(px(6.0))
        .flex_wrap()
        .child(path_well)
        .child(save_btn)
        .children(clr_btn)
        .children(rm_btn);
    let install = if let Some(cmd) = lsp_install_cmd(&spec.install) {
        render_lsp_cmd_row(cmd, pal, mono, &view.state)
    } else {
        let curated_btn =
            matches!(spec.install, InstallMethod::GithubReleaseArchive { .. }).then(|| {
                action_button(
                    format!("lsp-auto-dl-{}", id.id()),
                    "Install Latest (Checksum-Checked)",
                    IconName::ArrowDown,
                    downloading || e.is_removing,
                    pal,
                    cx.listener(move |t, _, _, cx| t.start_curated_install(id, cx)),
                )
            });
        let dl_btn = action_button(
            format!("lsp-dl-{}", id.id()),
            "Download & Check SHA-256",
            IconName::ArrowDown,
            downloading || e.is_removing,
            pal,
            cx.listener(move |t, _, _, cx| t.start_download(spec, cx)),
        );
        v_flex()
            .gap(px(6.0))
            .children(curated_btn.map(|b| h_flex().gap(px(6.0)).child(b)))
            .child(muted_text(
                px(11.5),
                "Optional custom release URL & 64-char SHA-256 (github.com / objects.githubusercontent.com):",
                pal,
            ))
            .child(input_well(Input::new(&view.url_input), pal.well(), pal).w_full())
            .child(
                h_flex()
                    .gap(px(6.0))
                    .child(input_well(Input::new(&view.sha_input), pal.well(), pal).flex_1())
                    .child(dl_btn),
            )
            .into_any_element()
    };
    card_row()
        .bg(pal.subcard)
        .gap(px(10.0))
        .child(path_row)
        .child(install)
        .into_any_element()
}

fn render_lsp_cmd_row(
    cmd: String,
    pal: SagePalette,
    mono: &gpui::SharedString,
    state: &Entity<WorkbenchState>,
) -> AnyElement {
    let (st, text) = (state.clone(), cmd.clone());
    let lbl = gpui::div()
        .flex_1()
        .min_w_0()
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(5.0))
        .bg(pal.well())
        .text_size(ui_px(11.5))
        .font_family(mono.clone())
        .text_color(pal.text_secondary)
        .truncate()
        .child(cmd);
    let copy = action_button(
        "lsp-copy-cmd",
        "Copy",
        IconName::Copy,
        false,
        pal,
        move |_, _, cx| {
            sage_gpui_core::ui::copy_and_toast(&st, text.clone(), "Copied install command", cx)
        },
    );
    h_flex()
        .gap(px(8.0))
        .justify_between()
        .child(lbl)
        .child(copy)
        .into_any_element()
}

pub(super) fn render_lsp_dl_progress(
    id: ServerId,
    dl: &LspDownloadState,
    pal: SagePalette,
    view: WeakEntity<EditorLanguagesView>,
) -> AnyElement {
    let p = dl.progress.as_ref();
    let ratio = p
        .and_then(|p| {
            p.total_bytes
                .filter(|t| *t > 0)
                .map(|t| (p.bytes_downloaded as f32 / t as f32).clamp(0.0, 1.0))
        })
        .unwrap_or(0.1);
    let msg = p
        .and_then(|p| p.message.clone())
        .unwrap_or_else(|| "Downloading archive…".into());
    let mut col = v_flex().gap(px(4.0));
    if dl.downloading {
        let btn = subtle_action_button(
            format!("lsp-cancel-dl-{}", id.id()),
            "Cancel",
            pal,
            move |_, _, cx| {
                let _ = view.update(cx, |t, cx| {
                    t.state.read(cx).runtime.lsp().cancel_download(id);
                    cx.notify();
                });
            },
        );
        col = col
            .child(
                h_flex()
                    .justify_between()
                    .child(muted_text(px(11.5), msg, pal))
                    .child(btn),
            )
            .child(utilization_bar(ratio, pal.accent, pal));
    }
    col.children(dl.error.clone().map(|e| error_text(e, pal)))
        .into_any_element()
}
