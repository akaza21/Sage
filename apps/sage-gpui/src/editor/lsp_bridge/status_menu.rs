use std::path::PathBuf;

use gpui::{App, Entity, Global, Window, prelude::*};
use sage_lsp::{InstallMethod, LspActivationMode, ServerId, spec_for};

use crate::popover::PopoverAnchor;
use crate::runtime::{BackendRuntime, LspCatalogEntry};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{ContextMenu, ContextMenuItem};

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
        let installed = self.entry.installed_path.is_some();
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
        if !installed
            && matches!(
                spec_for(id).install,
                InstallMethod::GithubReleaseArchive { .. }
            )
        {
            primary.push(item(
                "lsp-install",
                format!("Install {name}"),
                |st, rt, _, i, _, cx| {
                    if let Err(err) = rt.lsp().start_curated_install(i) {
                        st.update(cx, |s, _| s.push_toast(err, true));
                    }
                },
            ));
        }
        if !self.entry.running && !self.entry.starting && installed && mode.allows_on_demand() {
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
                crate::settings::request_editor_languages_tab(cx);
                cfg_state.update(cx, |s, cx| {
                    s.open_settings_section(SettingsSection::Editor, cx)
                });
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
