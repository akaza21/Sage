//! Passwords & Autofill section for `SettingsView`: external CLI provider selector and
//! zero-exposure local encrypted password vault management.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, PathPromptOptions,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, input::Input, v_flex,
};
use sage_browser::{CredentialSummary, PasswordsOverview};

use super::SettingsView;
use super::passwords_rows::{render_credential_row, render_delete_all};
use super::ui::{action_button, divider, section_header, status_badge, subcard};
use crate::runtime::ExternalVaultProvider;
use crate::theme::SagePalette;

impl SettingsView {
    fn import_passwords_csv(&mut self, cx: &mut Context<Self>) {
        if self.passwords_importing {
            return;
        }
        let runtime = self.state.read(cx).runtime.clone();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Passwords CSV".into()),
        });
        self.passwords_importing = true;
        cx.notify();
        self.passwords_import_task = Some(cx.spawn(async move |this, cx| {
            let chosen = match rx.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = chosen else {
                let _ = this.update(cx, |this, cx| {
                    this.passwords_importing = false;
                    this.passwords_import_task = None;
                    cx.notify();
                });
                return;
            };
            let res = cx
                .background_executor()
                .spawn(async move {
                    let run = runtime
                        .passwords()
                        .begin_import()
                        .map_err(|e| e.to_string())?;
                    run.import(path).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.passwords_importing = false;
                this.passwords_import_task = None;
                match res {
                    Ok((c, skipped)) => {
                        this.passwords_can_delete_csv = true;
                        this.passwords_error = None;
                        this.push_pw_toast(
                            format!(
                                "Imported +{} added, {} updated, {} skipped",
                                c.added, c.updated, skipped
                            ),
                            false,
                            cx,
                        );
                        this.refresh_passwords_overview(cx);
                    }
                    Err(err) => {
                        this.passwords_error = Some(err.clone());
                        this.push_pw_toast(err, true, cx);
                        cx.notify();
                    }
                }
            });
        }));
    }

    pub(super) fn copy_credential_password(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.passwords_op_busy {
            return;
        }
        #[cfg(not(windows))]
        {
            let _ = (id, window);
            self.push_pw_toast(
                "Saved password copy is available only on Windows.",
                true,
                cx,
            );
        }
        #[cfg(windows)]
        {
            let hwnd = match window_hwnd(window) {
                Ok(h) => h,
                Err(err) => {
                    self.push_pw_toast(err, true, cx);
                    return;
                }
            };
            let runtime = self.state.read(cx).runtime.clone();
            self.passwords_op_busy = true;
            cx.notify();
            self.passwords_op_task = Some(cx.spawn(async move |this, cx| {
                let rt = runtime.clone();
                let fetched = cx
                    .background_executor()
                    .spawn(async move {
                        rt.passwords()
                            .check_readable(&id)
                            .map_err(|e| e.to_string())?;
                        sage_browser::confirm_user_for_hwnd(
                            hwnd,
                            "Sage wants to copy a saved password.",
                        )
                        .map_err(|e| e.to_string())?;
                        rt.passwords().password(&id).map_err(|e| e.to_string())
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.passwords_op_busy = false;
                    this.passwords_op_task = None;
                    match fetched {
                        Ok(secret) => {
                            let pending = runtime.passwords().pending_clear();
                            match sage_browser::copy_concealed_for_hwnd(hwnd, secret, &pending) {
                                Ok(generation) => {
                                    runtime.schedule_password_clipboard_clear(generation);
                                    this.push_pw_toast(
                                        "Password copied (clears in 30s).",
                                        false,
                                        cx,
                                    );
                                }
                                Err(err) => {
                                    this.push_pw_toast(format!("Copy failed: {err}"), true, cx);
                                }
                            }
                        }
                        Err(err) => this.push_pw_toast(err, true, cx),
                    }
                    cx.notify();
                });
            }));
        }
    }
}

#[cfg(windows)]
fn window_hwnd(window: &Window) -> Result<isize, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|_| "Window handle unavailable for password confirmation.".to_owned())?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Ok(win32.hwnd.get()),
        _ => Err("Unsupported window handle for password confirmation.".to_owned()),
    }
}

pub(super) fn render_passwords(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let local_supported = view.state.read(cx).runtime.passwords().supported();
    v_flex()
        .gap_4()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(section_header(
                    "Passwords & Autofill",
                    "Zero-exposure encrypted local vault and external CLI password managers.",
                    palette,
                ))
                .child(action_button(
                    "refresh-passwords",
                    if view.passwords_loading {
                        "Loading..."
                    } else {
                        "Refresh"
                    },
                    IconName::RefreshCw,
                    view.passwords_loading,
                    palette,
                    cx.listener(|this, _, _, cx| this.refresh_passwords_section(cx)),
                )),
        )
        .child(render_provider_card(view, local_supported, palette, cx))
        .child(render_vault_card(view, local_supported, palette, &mono, cx))
        .into_any_element()
}

fn render_provider_card(
    view: &SettingsView,
    local_supported: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    subcard(palette)
        .gap_2()
        .child(
            v_flex()
                .gap(px(2.0))
                .child(div().text_sm().font_semibold().text_color(palette.text_primary).child("Autofill Provider"))
                .child(div().text_xs().text_color(palette.text_muted).child(
                    "Autofill injects credentials directly into the active browser page for exact \
                     matching origins only. Passwords never enter chat transcripts, ACP prompts, or logs.",
                )),
        )
        .child(divider(palette))
        .children(ExternalVaultProvider::ALL.into_iter().map(|provider| {
            let selected = view.vault_provider == provider;
            let (desc, badge, avail) = match provider {
                ExternalVaultProvider::LocalOnly => (
                    "Windows DPAPI + AES-256-GCM encrypted vault",
                    if local_supported { "Available" } else { "Windows only" },
                    local_supported,
                ),
                _ => {
                    let ok = view.cli_statuses.iter().any(|s| s.provider == provider && s.available);
                    let d = match provider {
                        ExternalVaultProvider::OnePassword => "Queries exact-origin Login items via `op`",
                        ExternalVaultProvider::Bitwarden => "Requires unlocked `BW_SESSION` environment variable",
                        ExternalVaultProvider::Rbw => "Fast local Bitwarden CLI agent (`rbw`)",
                        ExternalVaultProvider::LocalOnly => "",
                    };
                    (d, if ok { "Detected" } else { "Not installed" }, ok)
                }
            };
            h_flex()
                .id(SharedString::from(format!("vault-provider-{}", provider.id())))
                .items_center().justify_between().gap_2().px_2().py(px(6.0)).rounded(px(8.0)).cursor_pointer()
                .when(selected, |el| el.bg(palette.row_selected))
                .when(!selected, |el| el.hover(move |s| s.bg(palette.row_hover)))
                .on_click(cx.listener(move |this, _, _, cx| this.select_vault_provider(provider, cx)))
                .child(
                    h_flex().items_center().gap_2().flex_1().min_w_0()
                        .child(Icon::new(if selected { IconName::CircleCheck } else { IconName::EyeOff }).small().text_color(if selected { palette.accent } else { palette.text_muted }))
                        .child(v_flex().flex_1().min_w_0()
                            .child(div().text_xs().font_medium().text_color(palette.text_primary).child(provider.label()))
                            .child(div().text_xs().text_color(palette.text_muted).truncate().child(desc))),
                )
                .child(status_badge(
                    badge,
                    if avail { palette.accent_surface } else { palette.composer },
                    if avail { palette.accent_text } else { palette.text_muted },
                ))
        }))
        .into_any_element()
}

fn render_vault_card(
    view: &SettingsView,
    local_supported: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (count_label, total, entries): (String, u32, &[CredentialSummary]) =
        match &view.passwords_overview {
            Some(PasswordsOverview::Ready(p)) => {
                (format!("{} / {}", p.matching, p.total), p.total, &p.entries)
            }
            Some(PasswordsOverview::Unsupported) => ("Unsupported".to_owned(), 0, &[]),
            None => ("—".to_owned(), 0, &[]),
        };
    subcard(palette)
        .gap_2()
        .child(
            h_flex().items_center().justify_between().gap_2()
                .child(div().text_sm().font_semibold().text_color(palette.text_primary).child("Local Encrypted Vault"))
                .child(status_badge(count_label, palette.row_selected, palette.text_secondary)),
        )
        .child(divider(palette))
        .child(
            h_flex().items_center().flex_wrap().gap_2()
                .child(
                    h_flex().flex_1().min_w(px(180.0)).h(px(28.0)).px_2().gap(px(6.0)).items_center()
                        .rounded(px(8.0)).bg(palette.composer).border_1().border_color(palette.hairline_strong)
                        .child(Icon::new(IconName::Search).xsmall().text_color(palette.text_muted))
                        .child(div().flex_1().min_w_0().child(
                            Input::new(&view.password_search_input).small().appearance(false).bordered(false).cleanable(true),
                        )),
                )
                .child(action_button(
                    "passwords-import-csv",
                    if view.passwords_importing { "Importing..." } else { "Import CSV" },
                    IconName::FolderOpen,
                    !local_supported || view.passwords_importing || view.passwords_op_busy,
                    palette,
                    cx.listener(|this, _, _, cx| this.import_passwords_csv(cx)),
                ))
                .when(view.passwords_can_delete_csv, |el| {
                    el.child(action_button(
                        "passwords-delete-csv",
                        "Delete CSV file",
                        IconName::Delete,
                        view.passwords_op_busy,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.run_vault_op(|rt| rt.passwords().delete_imported_file().map_err(|e| e.to_string()), "Deleted imported CSV file.", true, false, cx);
                        }),
                    ))
                })
                .when(total > 0, |el| el.child(render_delete_all(view, palette, cx))),
        )
        .when_some(view.passwords_error.clone(), |el, err| el.child(div().text_xs().text_color(palette.danger).child(err)))
        .when(!local_supported, |el| {
            el.child(div().py_2().text_xs().text_color(palette.text_muted).child(
                "Local DPAPI encrypted storage is available on Windows. Use an external CLI provider above on this platform.",
            ))
        })
        .when(local_supported && entries.is_empty() && !view.passwords_loading, |el| {
            let empty_msg = if total == 0 {
                "Your local encrypted vault is empty. Import a browser CSV to add saved passwords."
            } else {
                "No saved passwords match your filter."
            };
            el.child(div().py_2().text_xs().text_color(palette.text_muted).child(empty_msg))
        })
        .children(entries.iter().enumerate().map(|(idx, entry)| {
            let confirming = view.confirm_delete_credential.as_deref() == Some(entry.id.as_str());
            render_credential_row(entry, idx, confirming, palette, mono, cx)
        }))
        .into_any_element()
}
