//! Passwords & Autofill section for `SettingsView`: external CLI provider selector and
//! zero-exposure local encrypted password vault management in Linear card grammar.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, PathPromptOptions, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_browser::{CredentialSummary, PasswordsOverview};

use super::SettingsView;
use super::passwords_rows::{render_credential_row, render_delete_all, render_provider_card};
use super::ui::{
    action_button, card_row, divider, icon_action_button, linear_card, page_header_with_actions,
    search_box, status_badge, subsection_header_with_right,
};
use crate::loading::render_list_skeleton;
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
        .gap(px(24.0))
        .child(page_header_with_actions(
            "Passwords & Autofill",
            "Zero-exposure encrypted local vault and external CLI password managers.",
            palette,
            icon_action_button(
                "refresh-passwords",
                IconName::RefreshCw,
                view.passwords_loading,
                palette,
                cx.listener(|this, _, _, cx| this.refresh_passwords_section(cx)),
            )
            .tooltip({
                let msg = if view.passwords_loading {
                    "Refreshing saved passwords…"
                } else {
                    "Refresh saved passwords"
                };
                move |window, cx| Tooltip::new(msg).build(window, cx)
            }),
        ))
        .child(render_provider_card(view, local_supported, palette, cx))
        .child(render_vault_card(view, local_supported, palette, &mono, cx))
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

    let mut card = linear_card(palette)
        .child(
            card_row().gap(px(10.0)).child(
                h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .child(search_box(&view.password_search_input, palette)),
                    )
                    .child(action_button(
                        "passwords-import-csv",
                        if view.passwords_importing {
                            "Importing…"
                        } else {
                            "Import CSV"
                        },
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
                                this.run_vault_op(
                                    |rt| {
                                        rt.passwords()
                                            .delete_imported_file()
                                            .map_err(|e| e.to_string())
                                    },
                                    "Deleted imported CSV file.",
                                    true,
                                    false,
                                    cx,
                                );
                            }),
                        ))
                    })
                    .when(total > 0, |el| el.child(render_delete_all(view, palette, cx))),
            ),
        )
        .when_some(view.passwords_error.clone(), |el, err| {
            el.child(divider(palette)).child(
                card_row().child(div().text_size(px(12.0)).text_color(palette.danger).child(err)),
            )
        })
        .when(!local_supported, |el| {
            el.child(divider(palette)).child(
                card_row().child(
                    div().text_size(px(12.5)).text_color(palette.text_muted).child(
                        "Local DPAPI encrypted storage is available on Windows. Use an external CLI provider above on this platform.",
                    ),
                ),
            )
        })
        .when(
            local_supported && entries.is_empty() && view.passwords_loading,
            |el| {
                el.child(divider(palette))
                    .child(card_row().child(render_list_skeleton(
                        "passwords-vault-skeleton",
                        3,
                        palette,
                        true,
                    )))
            },
        )
        .when(
            local_supported && entries.is_empty() && !view.passwords_loading,
            |el| {
                let empty_msg = if total == 0 {
                    "Your local encrypted vault is empty. Import a browser CSV to add saved passwords."
                } else {
                    "No saved passwords match your filter."
                };
                el.child(divider(palette)).child(
                    card_row().child(
                        div()
                            .text_size(px(12.5))
                            .text_color(palette.text_muted)
                            .child(empty_msg),
                    ),
                )
            },
        );

    for (idx, entry) in entries.iter().enumerate() {
        let confirming = view.confirm_delete_credential.as_deref() == Some(entry.id.as_str());
        card = card.child(divider(palette)).child(render_credential_row(
            entry, idx, confirming, palette, mono, cx,
        ));
    }

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.0))
        .child(subsection_header_with_right(
            "Local Encrypted Vault",
            Some("Import, search, or copy saved credentials with OS confirmation.".into()),
            status_badge(count_label, palette.row_selected, palette.text_secondary),
            palette,
        ))
        .child(card)
        .into_any_element()
}
