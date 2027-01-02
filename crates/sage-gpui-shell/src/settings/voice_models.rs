use std::path::PathBuf;

use gpui::{Context, Div, IntoElement as _, ParentElement, Styled, prelude::FluentBuilder, px};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_voice::{RECOMMENDED_VOICE_MODEL, VOICE_MODELS, VoiceModel, check_shared_folder};

use super::super::SettingsView;
use super::super::rows::{
    buttons, count_badge, delete_button, error_text, muted_text, row_title, split_row,
};
use super::super::ui::{
    action_button, card_row, chevron_button, format_mb, icon_badge, status_badge, utilization_bar,
};
use super::permission::VoiceModelStatus;
use super::{cancel_download, download_progress, start_download};
use sage_gpui_core::native_dialog::ask_for_path;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::theme_icons::voice_model_brand_icon;
use sage_gpui_core::ui::{toast, words};

/// 28x28 rounded brand badge shared by Settings -> Voice and Onboarding -> Launch.
pub(in crate::settings) fn voice_model_mark_tile(model: VoiceModel, palette: SagePalette) -> Div {
    h_flex()
        .size(px(28.0))
        .rounded(px(7.0))
        .bg(palette.well())
        .border_1()
        .border_color(palette.hairline)
        .justify_center()
        .flex_shrink_0()
        .child(voice_model_brand_icon(model.id, 16.0, palette.is_dark))
}

/// Compact summary line (`14 languages · 496 MB`) with optional amber `Incomplete` indicator.
pub(in crate::settings) fn voice_model_meta_line(
    model: VoiceModel,
    incomplete: bool,
    palette: SagePalette,
) -> Div {
    let base = format!(
        "{} languages · {}",
        model.languages.len(),
        format_mb(model.total_bytes())
    );
    h_flex()
        .flex_wrap()
        .gap(px(4.0))
        .child(muted_text(px(12.0), base, palette))
        .when(incomplete, |row| {
            row.child(words(12.0, palette.warning, "· Incomplete"))
        })
}

pub(super) fn render_model_rows(
    view: &SettingsView,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Vec<Div> {
    VOICE_MODELS
        .iter()
        .map(|model| render_model_row(view, *model, palette, cx))
        .collect()
}

fn render_model_row(
    view: &SettingsView,
    model: VoiceModel,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Div {
    let voice = &view.state.read(cx).voice_state;
    let probe = view.voice_probe.as_ref();
    let status = probe.and_then(|probe| probe.of(&model));
    let in_use = probe.and_then(|probe| probe.in_use(&view.voice_prefs.selected_model));
    let is_in_use = in_use == Some(model);
    let is_recommended = model == RECOMMENDED_VOICE_MODEL;
    let is_incomplete = status.is_some_and(|s| !s.is_ready && s.has_own_files);
    let details_open = view.expanded_voice_model_id == Some(model.id);

    let title_line = h_flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(row_title(model.name, palette))
        .when(is_in_use, |row| {
            row.child(status_badge(
                "In use",
                palette.accent_surface,
                palette.accent_text,
            ))
        })
        .when(is_recommended && !is_in_use, |row| {
            row.child(count_badge("Recommended", palette))
        });

    let left = h_flex()
        .flex_1()
        .min_w(px(210.0))
        .items_center()
        .gap(px(12.0))
        .child(voice_model_mark_tile(model, palette))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(title_line)
                .child(voice_model_meta_line(model, is_incomplete, palette)),
        );

    let progress = (voice.downloading == Some(model)).then(|| {
        let (ratio, label) = download_progress(voice);
        let label = muted_text(px(12.0), label, palette)
            .font_family(cx.theme().mono_font_family.clone())
            .text_color(palette.text_secondary)
            .truncate();
        let bar = utilization_bar(ratio, palette.accent, palette);
        v_flex().pl(px(40.0)).gap(px(6.0)).child(label).child(bar)
    });

    let details_panel = details_open.then(|| {
        let origin = format!("{} by {}", model.full_name, model.maker);
        let languages = format!("Languages: {}.", model.languages.join(", "));
        let files = status.filter(|_| progress.is_none()).and_then(files_text);
        let delete = status
            .filter(|s| s.has_own_files && voice.downloading.is_none())
            .map(|_| {
                delete_button(
                    view,
                    format!("voice-delete-{}", model.id),
                    ("Delete model", format!("Delete {}?", model.name)),
                    view.voice_loading,
                    palette,
                    cx,
                    move |this, cx| this.delete_voice_model(model, cx),
                )
            });
        gpui::div().w_full().pl(px(40.0)).pt(px(4.0)).child(
            v_flex()
                .w_full()
                .p(px(12.0))
                .gap(px(6.0))
                .rounded(px(8.0))
                .bg(palette.well())
                .border_1()
                .border_color(palette.hairline)
                .child(muted_text(px(12.0), origin, palette).text_color(palette.text_secondary))
                .child(muted_text(px(12.0), model.measured, palette))
                .child(muted_text(px(12.0), languages, palette))
                .children(files.map(|text| {
                    muted_text(px(12.0), text, palette).text_color(palette.text_secondary)
                }))
                .when_some(delete, |col, btn| {
                    col.child(h_flex().pt(px(4.0)).child(btn))
                }),
        )
    });

    card_row()
        .gap(px(8.0))
        .child(split_row(
            left,
            model_buttons(
                view,
                model,
                status,
                is_in_use,
                is_incomplete,
                details_open,
                palette,
                cx,
            ),
        ))
        .children(progress)
        .children(details_panel)
}

fn files_text(status: &VoiceModelStatus) -> Option<String> {
    let place = if status.is_from_folder {
        "In your model folder"
    } else {
        "On this device"
    };
    let missing = format_mb(status.download_bytes);
    if status.is_ready {
        Some(format!("{place}."))
    } else if status.has_all_files {
        Some(format!(
            "{place}. Sage still needs its speech engine ({missing})."
        ))
    } else {
        let text = "Some files are missing or out of date. Repair to finish downloading.";
        status.has_own_files.then(|| text.to_owned())
    }
}

#[expect(clippy::too_many_arguments, reason = "UI row builder parameters")]
fn model_buttons(
    view: &SettingsView,
    model: VoiceModel,
    status: Option<&VoiceModelStatus>,
    is_in_use: bool,
    is_incomplete: bool,
    details_open: bool,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Div {
    let downloading = view.state.read(cx).voice_state.downloading;
    let details_btn = chevron_button(
        format!("voice-details-{}", model.id),
        if details_open { "Hide" } else { "Details" },
        details_open,
        palette,
        cx.listener(move |this, _, _, cx| {
            this.expanded_voice_model_id = (!details_open).then_some(model.id);
            cx.notify();
        }),
    );

    if downloading == Some(model) {
        return buttons([
            action_button(
                format!("voice-cancel-{}", model.id),
                "Cancel",
                IconName::Close,
                false,
                palette,
                cx.listener(|this, _, _, cx| cancel_download(&this.state, cx)),
            )
            .into_any_element(),
            details_btn.into_any_element(),
        ]);
    }
    let Some(status) = status else {
        return buttons([details_btn]);
    };
    let is_busy = view.voice_loading || downloading.is_some();
    let main = if !status.is_ready {
        let label = if is_incomplete {
            "Repair".to_owned()
        } else {
            format!("Download ({})", format_mb(status.download_bytes))
        };
        let icon = if is_incomplete {
            IconName::RefreshCw
        } else {
            IconName::ArrowDown
        };
        Some(action_button(
            format!("voice-download-{}", model.id),
            label,
            icon,
            is_busy,
            palette,
            cx.listener(move |this, _, _, cx| start_download(&this.state, model, cx)),
        ))
    } else {
        (!is_in_use).then(|| {
            action_button(
                format!("voice-use-{}", model.id),
                "Use",
                IconName::Check,
                false,
                palette,
                cx.listener(move |this, _, _, cx| {
                    let id = model.id.to_owned();
                    this.change_voice_prefs("voice model", |p| p.selected_model = id, cx);
                }),
            )
        })
    };
    buttons(None::<Div>).children(main).child(details_btn)
}

pub(super) fn render_folder_row(
    view: &SettingsView,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Div {
    let folder = view.voice_prefs.model_folder.as_ref();
    let found = (view.voice_probe.as_ref()).map(|probe| {
        let names = probe.in_folder.iter().map(|model| model.name);
        names.collect::<Vec<_>>().join(" and ")
    });
    let choose = action_button(
        "voice-choose-folder",
        if view.voice_folder_checking {
            "Checking…"
        } else {
            "Choose folder…"
        },
        IconName::FolderOpen,
        view.voice_folder_checking,
        palette,
        cx.listener(|this, _, _, cx| this.choose_voice_folder(cx)),
    );
    let stop = folder.map(|_| {
        action_button(
            "voice-forget-folder",
            "Stop using",
            IconName::Close,
            view.voice_folder_checking,
            palette,
            cx.listener(|this, _, _, cx| {
                this.voice_folder_error = None;
                this.save_voice_folder(None, cx);
            }),
        )
    });
    let detail = "Point Sage to a folder with Cohere Nano or Parakeet model files.";
    let state = folder.zip(found).map(|(folder, found)| {
        let path = muted_text(px(12.0), folder.clone(), palette)
            .font_family(cx.theme().mono_font_family.clone())
            .text_color(palette.text_secondary)
            .truncate();
        let text = if found.is_empty() {
            error_text("Sage can't find a usable model there right now.", palette)
        } else {
            muted_text(px(12.0), format!("Has {found}."), palette)
                .text_color(palette.text_secondary)
        };
        v_flex()
            .pl(px(40.0))
            .min_w_0()
            .gap(px(2.0))
            .child(path)
            .child(text)
    });
    let refused = view.voice_folder_error.clone();

    let left = h_flex()
        .flex_1()
        .min_w(px(210.0))
        .items_center()
        .gap(px(12.0))
        .child(icon_badge(IconName::FolderOpen, palette))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(row_title("Use a local model", palette))
                .child(muted_text(px(12.0), detail, palette)),
        );

    card_row()
        .gap(px(6.0))
        .child(split_row(left, buttons([choose].into_iter().chain(stop))))
        .children(state)
        .children(refused.map(|reason| error_text(reason, palette).pl(px(40.0))))
}

impl SettingsView {
    fn choose_voice_folder(&mut self, cx: &mut Context<Self>) {
        let picked = ask_for_path(true, "Choose voice model folder".into(), cx);
        self.voice_folder_task = Some(cx.spawn(async move |this, cx| {
            let folder = match picked.await {
                Ok(Some(folder)) => folder,
                Ok(None) => return,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        toast(&this.state, error.public_message(), true, cx)
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.voice_folder_checking = true;
                this.voice_folder_error = None;
                cx.notify();
            });
            let Ok(own) = this.read_with(cx, |this, cx| {
                let runtime = &this.state.read(cx).runtime;
                runtime.voice_paths(&this.voice_prefs)
            }) else {
                return;
            };
            let checking = cx.background_executor().spawn(async move {
                check_shared_folder(&folder, own.root()).map_err(|error| error.to_string())?;
                path_text(folder)
            });
            let checked = checking.await;
            let _ = this.update(cx, |this, cx| {
                this.voice_folder_checking = false;
                match checked {
                    Ok(folder) => this.save_voice_folder(Some(folder), cx),
                    Err(reason) => this.voice_folder_error = Some(reason),
                }
                cx.notify();
            });
        }));
    }

    fn save_voice_folder(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        self.change_voice_prefs("voice model folder", |p| p.model_folder = folder, cx);
        let runtime = self.state.read(cx).runtime.clone();
        runtime.release_voice_folder(&self.voice_prefs);
        self.voice_loading = false;
        self.refresh_voice_status(cx);
    }

    fn delete_voice_model(&mut self, model: VoiceModel, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.delete_voice_model(model) {
            Ok(()) => {
                toast(&self.state, format!("Deleted {}.", model.name), false, cx);
                self.voice_loading = false;
                self.refresh_voice_status(cx);
            }
            Err(err) => toast(&self.state, err.public_message(), true, cx),
        }
    }
}

fn path_text(folder: PathBuf) -> Result<String, String> {
    let text = folder.into_os_string().into_string();
    text.map_err(|_| "Sage can't save this folder name. Rename the folder and try again.".into())
}
