//! Settings > Browser Downloads card (`BP-8`, `BROWSER-PARITY-SPEC.md` d9/d10).

use std::time::Duration;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, PathPromptOptions,
    SharedString, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, h_flex, v_flex};
use sage_browser::{
    DownloadDeadline, admit_download_folder_before, default_downloads_dir, is_unc_download_path,
};

use super::SettingsView;
use super::ui::{action_button, card_section, divider, linear_card, setting_row, switch_control};
use crate::native_dialog::acquire_native_dialog_guard;
use crate::theme::SagePalette;
use crate::ui::toast;

pub(super) fn render_browser_downloads_section(
    view: &SettingsView,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let custom_dir = view.browser_prefs.download_dir.clone();
    let ask_download = view.browser_prefs.ask_download;
    let display_dir = custom_dir.clone().unwrap_or_else(|| {
        default_downloads_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "System Downloads".to_owned())
    });

    let card = linear_card(palette)
        .child(setting_row(
            "Location",
            "Folder where browser downloads are saved. Network and UNC paths are blocked.",
            palette,
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .max_w(px(240.0))
                        .truncate()
                        .font_family(mono.clone())
                        .text_size(px(11.5))
                        .text_color(palette.text_secondary)
                        .child(display_dir),
                )
                .child(
                    div()
                        .debug_selector(|| "browser-download-dir-change".into())
                        .child(action_button(
                            "browser-download-dir-change",
                            "Change…",
                            IconName::FolderOpen,
                            false,
                            palette,
                            cx.listener(|this, _, _, cx| this.pick_browser_download_folder(cx)),
                        )),
                )
                .when(custom_dir.is_some(), |d| {
                    d.child(
                        div()
                            .debug_selector(|| "browser-download-dir-reset".into())
                            .child(action_button(
                                "browser-download-dir-reset",
                                "Reset",
                                IconName::RefreshCw,
                                false,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.update_browser_prefs(|p| p.download_dir = None, cx);
                                }),
                            )),
                    )
                }),
        ))
        .child(divider(palette))
        .child(setting_row(
            "Ask where to save each file",
            "Open the system Save dialog before saving a downloaded file.",
            palette,
            div()
                .debug_selector(|| "browser-ask-download".into())
                .child(switch_control(
                    "browser-ask-download",
                    ask_download,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.update_browser_prefs(|p| p.ask_download = !ask_download, cx);
                    }),
                )),
        ));

    v_flex()
        .w_full()
        .child(card_section(
            "Downloads",
            Some("Choose where files downloaded in the in-app browser are stored."),
            card,
            palette,
        ))
        .into_any_element()
}

impl SettingsView {
    pub(super) fn pick_browser_download_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose download folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let _guard = acquire_native_dialog_guard();
            let picked = match rx.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = picked else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if is_unc_download_path(&path) {
                    toast(
                        &this.state,
                        "Network or UNC download folders are not allowed.".to_owned(),
                        true,
                        cx,
                    );
                    return;
                }
                let deadline = DownloadDeadline::after(Duration::from_secs(3));
                let Some(admitted) = admit_download_folder_before(&path, deadline) else {
                    toast(
                        &this.state,
                        "Selected folder is not writable or not allowed.".to_owned(),
                        true,
                        cx,
                    );
                    return;
                };
                this.update_browser_prefs(
                    |p| p.download_dir = Some(admitted.display().to_string()),
                    cx,
                );
            });
        })
        .detach();
    }
}
