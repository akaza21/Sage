use std::path::PathBuf;

use gpui::{App, Entity, Global, Window, prelude::*};
use sage_lsp::{LspActivationMode, ServerId};

use sage_gpui_core::popover::PopoverAnchor;
use sage_gpui_core::runtime::{BackendRuntime, LspCatalogEntry};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{ContextMenu, ContextMenuItem};

#[derive(Default)]
pub(in crate::editor) struct LspStatusMenuGlobal(
    pub(in crate::editor) Option<(ServerId, PathBuf, PopoverAnchor)>,
);
impl Global for LspStatusMenuGlobal {}

#[derive(IntoElement)]
pub(in crate::editor) struct LspStatusMenuOverlay {
    pub(in crate::editor) state: Entity<WorkbenchState>,
    pub(in crate::editor) entry: LspCatalogEntry,
    pub(in crate::editor) ws: PathBuf,
    pub(in crate::editor) mode: LspActivationMode,
    pub(in crate::editor) anchor: PopoverAnchor,
    pub(in crate::editor) palette: SagePalette,
}

impl RenderOnce for LspStatusMenuOverlay {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (rt, id, name) = (
            self.state.read(cx).runtime.clone(),
            self.entry.spec.id,
            self.entry.spec.display_name,
        );
        rt.lsp().refresh_installed_for(&self.ws, id);
        let installed = !self.entry.is_missing();
        let (ws, mode, st_ent) = (self.ws, self.mode, self.state);
        let item = |key: &'static str,
                    lbl: String,
                    f: fn(
            &Entity<WorkbenchState>,
            &BackendRuntime,
            PathBuf,
            ServerId,
            LspActivationMode,
            &mut App,
        )| {
            let (rt, ws, st) = (rt.clone(), ws.clone(), st_ent.clone());
            ContextMenuItem::new(key, lbl, move |_, cx| {
                f(&st, &rt, ws.clone(), id, mode, cx);
                st.update(cx, |_, cx| cx.notify());
            })
        };
        let mut primary = Vec::new();
        if self.entry.offers_install() {
            primary.push(item(
                "lsp-install",
                format!("Install {name}"),
                |st, rt, _, i, _, cx| {
                    if let Err(err) = rt.lsp().start_curated_install(i) {
                        st.update(cx, |s, _| s.push_toast(err.public_message(), true));
                    }
                },
            ));
        }
        if self.entry.is_installing() {
            primary.push(item(
                "lsp-cancel-install",
                "Cancel Install".to_owned(),
                |_, rt, _, i, _, _| rt.lsp().cancel_download(i),
            ));
        }
        if !self.entry.running
            && !self.entry.is_installing()
            && !self.entry.starting
            && !self.entry.is_removing
            && installed
            && mode.allows_on_demand()
        {
            primary.push(item(
                "lsp-start",
                format!("Start {name}"),
                |_, rt, w, i, m, _| {
                    rt.lsp().start_server_async(w, i, m, true, false);
                },
            ));
        }
        if self.entry.running {
            primary.push(item(
                "lsp-restart",
                format!("Restart {name}"),
                |_, rt, w, i, m, _| {
                    rt.lsp().start_server_async(w, i, m, true, true);
                },
            ));
            primary.push(item(
                "lsp-stop",
                format!("Stop {name}"),
                |_, rt, w, i, _, _| {
                    rt.lsp().stop_server_async(w, i);
                },
            ));
        }
        if self.entry.spec.requires_project_opt_in && installed && mode.allows_on_demand() {
            let (key, label) = if self.entry.project_opted_in {
                ("lsp-limit", "Stop Running Project Code")
            } else {
                ("lsp-allow", "Let It Run Project Code")
            };
            primary.push(item(key, label.to_owned(), |_, rt, w, i, _, _| {
                let is_allowed = rt.lsp().is_project_tool_enabled(&w, i);
                rt.lsp().set_project_tool_enabled(w, i, !is_allowed);
            }));
        }
        let cfg_label = if installed {
            "Language Settings…"
        } else {
            "Install / Configure…"
        };
        let cfg_state = st_ent.clone();
        let secondary = vec![ContextMenuItem::new(
            "lsp-settings",
            cfg_label,
            move |_, cx| {
                sage_gpui_core::workbench_shared::request_editor_languages_tab(cx);
                cfg_state.update(cx, |s, cx| s.open_editor_languages_settings(cx));
            },
        )];
        let groups = if primary.is_empty() {
            vec![secondary]
        } else {
            vec![primary, secondary]
        };
        ContextMenu::new("editor-status-lsp-menu", self.anchor, groups)
            .width(210.0)
            .render(
                self.palette,
                window,
                move |cx| {
                    if cx.has_global::<LspStatusMenuGlobal>() {
                        cx.global_mut::<LspStatusMenuGlobal>().0 = None;
                    }
                    st_ent.update(cx, |_, cx| cx.notify());
                    true
                },
                cx,
            )
    }
}

pub(in crate::editor) fn format_rss(bytes: Option<u64>) -> String {
    let Some(b) = bytes else {
        return "running".into();
    };
    let mb = b as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}
