use std::path::PathBuf;

use gpui::{Context, Div, ParentElement, Styled, prelude::FluentBuilder, px};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_voice::{RECOMMENDED_VOICE_MODEL, VOICE_MODELS, VoiceModel, check_shared_folder};

use super::super::SettingsView;
use super::super::rows::{
    buttons, count_badge, delete_button, error_text, muted_text, row_title, split_row,
};
use super::super::ui::{action_button, card_row, format_mb, status_badge, utilization_bar};
use super::permission::VoiceModelStatus;
use super::{cancel_download, download_progress, start_download};
use sage_gpui_core::native_dialog::ask_for_path;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

pub(super) fn render_model_rows(
    view: &SettingsView,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Vec<Div> {
    let rows = VOICE_MODELS.iter();
    rows.map(|model| render_model_row(view, *model, palette, cx))
        .collect()
}

fn render_model_row(
    view: &SettingsView,
    model: VoiceModel,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Div {
    let state = view.state.read(cx);
    let voice = &state.voice_state;
    let loaded_model_id = state.runtime.voice_loaded_model_id();
    let probe = view.voice_probe.as_ref();
    let status = probe.and_then(|probe| probe.of(&model));
    let in_use = probe.and_then(|probe| probe.in_use(&view.voice_prefs.selected_model));
    let is_in_use = in_use == Some(model);
    let is_loaded_in_ram = loaded_model_id.as_deref() == Some(model.id);
    let is_recommended = model == RECOMMENDED_VOICE_MODEL;

    let title = h_flex()
        .flex_wrap()
        .min_h(px(28.0))
        .gap(px(8.0))
        .child(row_title(model.name, palette))
        .when(is_recommended, |row| {
            row.child(count_badge("Recommended", palette))
        })
        .when(is_in_use, |row| {
            row.child(status_badge("In use", palette.diff_add_bg, palette.success))
        })
        .when(is_in_use, |row| {
            let (label, bg, fg) = if is_loaded_in_ram {
                (
                    "Loaded in memory",
                    palette.accent_surface,
                    palette.accent_text,
                )
            } else {
                ("Unloaded (idle)", palette.row_selected, palette.text_muted)
            };
            row.child(status_badge(label, bg, fg))
        });
    let progress = (voice.downloading == Some(model)).then(|| {
        let (ratio, label) = download_progress(voice);
        let label = muted_text(px(12.0), label, palette)
            .font_family(cx.theme().mono_font_family.clone())
            .text_color(palette.text_secondary)
            .truncate();
        let bar = utilization_bar(ratio, palette.text_muted, palette);
        v_flex().gap(px(6.0)).child(label).child(bar)
    });
    let origin = format!(
        "{} by {} · {} languages · {}",
        model.full_name,
        model.maker,
        model.languages.len(),
        format_mb(model.total_bytes())
    );
    let languages = format!("Languages: {}.", model.languages.join(", "));
    let files = status.filter(|_| progress.is_none()).and_then(files_text);

    card_row()
        .gap(px(6.0))
        .child(split_row(
            title,
            model_buttons(view, model, status, is_in_use, palette, cx),
        ))
        .child(muted_text(px(12.0), origin, palette).text_color(palette.text_secondary))
        .child(muted_text(px(12.0), model.measured, palette))
        .child(muted_text(px(12.0), languages, palette))
        .children(
            files
                .map(|text| muted_text(px(12.0), text, palette).text_color(palette.text_secondary)),
        )
        .children(progress)
}

fn files_text(status: &VoiceModelStatus) -> Option<String> {
    let place = match status.is_from_folder {
        true => "In your model folder",
        false => "On this device",
    };
    let missing = format_mb(status.download_bytes);
    if status.is_ready {
        Some(format!("{place}."))
    } else if status.has_all_files {
        Some(format!(
            "{place}. Sage still needs its speech engine ({missing})."
        ))
    } else {
        let text = "Some files are missing or out of date. Download them to dictate.";
        status.has_own_files.then(|| text.to_owned())
    }
}

fn model_buttons(
    view: &SettingsView,
    model: VoiceModel,
    status: Option<&VoiceModelStatus>,
    is_in_use: bool,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Div {
    let downloading = view.state.read(cx).voice_state.downloading;
    if downloading == Some(model) {
        return buttons([action_button(
            format!("voice-cancel-{}", model.id),
            "Cancel",
            IconName::Close,
            false,
            palette,
            cx.listener(|this, _, _, cx| cancel_download(&this.state, cx)),
        )]);
    }
    let Some(status) = status else {
        return buttons(None::<Div>);
    };
    let is_busy = view.voice_loading || downloading.is_some();
    let main = if !status.is_ready {
        Some(action_button(
            format!("voice-download-{}", model.id),
            format!("Download ({})", format_mb(status.download_bytes)),
            IconName::ArrowDown,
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
                    this.state.read(cx).runtime.release_idle_voice_worker();
                    let id = model.id.to_owned();
                    this.change_voice_prefs("voice model", |p| p.selected_model = id, cx);
                }),
            )
        })
    };
    let delete = (status.has_own_files && downloading.is_none()).then(|| {
        delete_button(
            view,
            format!("voice-delete-{}", model.id),
            ("Delete", format!("Delete {}?", model.name)),
            view.voice_loading,
            palette,
            cx,
            move |this, cx| this.delete_voice_model(model, cx),
        )
    });
    buttons(None::<Div>).children(main).children(delete)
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
        match view.voice_folder_checking {
            true => "Checking…",
            false => "Choose folder…",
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
    let detail = "Already have one of these models? Choose its folder and Sage uses it without another download. Sage checks the files and never changes or deletes them.";
    let state = folder.zip(found).map(|(folder, found)| {
        let path = muted_text(px(12.0), folder.clone(), palette)
            .font_family(cx.theme().mono_font_family.clone())
            .text_color(palette.text_secondary)
            .truncate();
        let text = match found.is_empty() {
            true => error_text("Sage can't find a usable model there right now.", palette),
            false => muted_text(px(12.0), format!("Has {found}."), palette)
                .text_color(palette.text_secondary),
        };
        v_flex().min_w_0().gap(px(2.0)).child(path).child(text)
    });
    let refused = view.voice_folder_error.clone();

    card_row()
        .gap(px(6.0))
        .child(split_row(
            row_title("Model folder on this device", palette),
            buttons([choose].into_iter().chain(stop)),
        ))
        .child(muted_text(px(12.0), detail, palette))
        .children(state)
        .children(refused.map(|reason| error_text(reason, palette)))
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
