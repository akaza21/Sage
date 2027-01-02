//! Calm Linear `App Updates` card rendered inside Settings -> Appearance.

use gpui::{
    AnyElement, Context, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, div, px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};

use super::SettingsView;
use super::rows::{buttons, input_well, muted_text, rows_section, split_row};
use super::ui::{action_button, card_row, setting_row, status_badge};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::updater::{UpdateState, short_hash};

fn upd_btn(
    id: &'static str,
    label: &'static str,
    icon: IconName,
    p: SagePalette,
    f: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    action_button(id, label, icon, false, p, f).into_any_element()
}

fn state_view(
    state: &UpdateState,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> (&'static str, Hsla, Option<(String, Hsla)>, Vec<AnyElement>) {
    let check = |label, cx: &mut Context<SettingsView>| {
        upd_btn(
            "settings-updates-check",
            label,
            IconName::Search,
            p,
            cx.listener(|t: &mut SettingsView, _, _, cx| t.check_for_app_updates(cx)),
        )
    };
    let cancel = |cx: &mut Context<SettingsView>| {
        upd_btn(
            "settings-updates-cancel",
            "Cancel",
            IconName::Close,
            p,
            cx.listener(|t: &mut SettingsView, _, _, cx| t.cancel_app_update(cx)),
        )
    };
    match state {
        UpdateState::Idle => (
            "Ready",
            p.text_muted,
            None,
            vec![check("Check for updates", cx)],
        ),
        UpdateState::Checking => (
            "Checking",
            p.accent,
            None,
            vec![
                busy_button("settings-updates-checking", "Checking…", p).into_any_element(),
                cancel(cx),
            ],
        ),
        UpdateState::UpToDate => (
            "Up to date",
            p.success,
            None,
            vec![check("Check again", cx)],
        ),
        UpdateState::NoPublishedRelease => (
            "No releases yet",
            p.text_muted,
            Some((
                "No GitHub releases are published yet. You can point Local Update Folder below at a local build.".to_owned(),
                p.text_secondary,
            )),
            vec![check("Check again", cx)],
        ),
        UpdateState::Available(offer) => {
            let dl_offer = offer.clone();
            let dl = upd_btn(
                "settings-updates-download",
                "Download update",
                IconName::ArrowDown,
                p,
                cx.listener(move |t, _, _, cx| t.download_app_update(dl_offer.clone(), cx)),
            );
            let detail = format!(
                "{} ready to download (SHA-256 {}).",
                offer.label,
                short_hash(&offer.expected_sha256)
            );
            (
                "Update available",
                p.accent,
                Some((detail, p.text_secondary)),
                vec![dl, check("Recheck", cx)],
            )
        }
        UpdateState::Downloading {
            label,
            downloaded,
            total,
        } => (
            "Downloading",
            p.accent,
            Some((
                format_download_progress(label, *downloaded, *total),
                p.text_secondary,
            )),
            vec![cancel(cx)],
        ),
        UpdateState::ReadyToInstall { staged, error } => {
            let restart = upd_btn(
                "settings-updates-restart",
                "Restart to update",
                IconName::ArrowUp,
                p,
                cx.listener(|t, _, w, cx| t.restart_to_apply_update(w, cx)),
            );
            let (badge, badge_color, detail, detail_color) = if let Some(err) = error {
                ("Restart failed", p.danger, err.clone(), p.danger)
            } else {
                (
                    "Ready to restart",
                    p.success,
                    format!(
                        "{} verified (SHA-256 {}). Restart Sage to finish updating.",
                        staged.label,
                        short_hash(&staged.binary_sha256)
                    ),
                    p.text_primary,
                )
            };
            (badge, badge_color, Some((detail, detail_color)), vec![restart])
        }
        UpdateState::Applying { label } => (
            "Restarting",
            p.accent,
            Some((
                format!("Closing Sage cleanly to install {label}…"),
                p.text_secondary,
            )),
            vec![busy_button("settings-updates-applying", "Restarting…", p).into_any_element()],
        ),
        UpdateState::Error(msg) => (
            "Error",
            p.danger,
            Some((msg.clone(), p.danger)),
            vec![check("Try again", cx)],
        ),
    }
}

pub(super) fn render_updates_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let version = env!("CARGO_PKG_VERSION");
    let (badge, badge_color, detail_banner, actions) = state_view(&view.updates.state, palette, cx);
    let (badge_bg, badge_fg) = if badge_color == palette.success {
        (palette.diff_add_bg, palette.success)
    } else if badge_color == palette.accent {
        (palette.accent_surface, palette.accent_text)
    } else if badge_color == palette.danger {
        (palette.danger_surface, palette.danger)
    } else {
        (palette.row_selected, palette.text_muted)
    };
    let version_row = card_row().child(split_row(
        v_flex()
            .gap(px(4.0))
            .child(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .child(
                        div()
                            .text_size(ui_px(13.0))
                            .font_medium()
                            .text_color(palette.text_primary)
                            .child(format!("Sage v{version}")),
                    )
                    .child(status_badge(badge, badge_bg, badge_fg)),
            )
            .child(muted_text(
                px(12.0),
                "Verifies SHA-256 checksums for GitHub releases or a local build folder.",
                palette,
            )),
        buttons(actions),
    ));
    let banner_row = detail_banner.map(|(text, color)| {
        card_row().child(
            div()
                .id("settings-updates-detail")
                .text_size(ui_px(12.0))
                .text_color(color)
                .child(text),
        )
    });
    let draft = view.updates.source_dir_input.read(cx).value();
    let (trimmed, saved) = (
        draft.trim(),
        view.updates.saved_source_dir.as_deref().unwrap_or(""),
    );
    let dir_input = input_well(
        Input::new(&view.updates.source_dir_input),
        palette.well(),
        palette,
    )
    .w(px(240.0));
    let source_row = setting_row(
        "Local Update Folder",
        "Optional folder containing a staged sage-gpui binary or release archive.",
        palette,
        buttons([
            dir_input.into_any_element(),
            action_button(
                "settings-updates-dir-save",
                "Save",
                IconName::Check,
                trimmed == saved,
                palette,
                cx.listener(|t, _, _, cx| t.save_update_source_dir(cx)),
            )
            .into_any_element(),
            action_button(
                "settings-updates-dir-clear",
                "Clear",
                IconName::Close,
                trimmed.is_empty() && saved.is_empty(),
                palette,
                cx.listener(|t, _, w, cx| t.clear_update_source_dir(w, cx)),
            )
            .into_any_element(),
        ]),
    );
    let env_row = view.updates.env_override_label.as_ref().map(|label| {
        card_row().child(muted_text(
            px(12.0),
            format!("Active environment override: {label}"),
            palette,
        ))
    });
    rows_section(
        "App Updates",
        "Download verified Sage updates and restart without losing active work.",
        [Some(version_row), banner_row, Some(source_row), env_row]
            .into_iter()
            .flatten(),
        palette,
    )
    .id("settings-updates-card")
    .into_any_element()
}

fn format_download_progress(label: &str, downloaded: u64, total: Option<u64>) -> String {
    let mb = |b: u64| b as f64 / (1024.0 * 1024.0);
    match total {
        Some(t) if t > 0 => format!(
            "Downloading {label}: {:.1} / {:.1} MB ({:.0}%)",
            mb(downloaded),
            mb(t),
            ((downloaded as f64 / t as f64) * 100.0).min(100.0)
        ),
        _ => format!("Downloading {label}: {:.1} MB", mb(downloaded)),
    }
}
