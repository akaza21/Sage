//! Settings -> Editor -> Languages catalog: Wave 1 curated tools
//! (status, custom path override, SHA-256 download, remove).

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext as _, Context, Entity, ParentElement, Render, Styled, Window,
    prelude::*, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_lsp::{
    ArchiveFormat, InstallMethod, LspActivationMode, LspDownloadSpec, ServerId, ServerSpec,
    ToolKind, catalog, spec_for,
};

use super::editor_choices::{lsp_badge_meta, lsp_install_cmd};
use super::render_lsp_dl_progress;
use super::rows::input_well;
use super::sections::render_lsp_cmd_row;
use super::ui::{
    action_button, card_row, card_section, chevron_button, divider, linear_card, muted_text,
    row_title, status_badge, subtle_action_button, switch_control,
};
use crate::runtime::{LspCatalogEntry, LspRuntimeEvent, classify_lsp_event};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::toast;

pub(super) struct EditorLanguagesView {
    pub(super) state: Entity<WorkbenchState>,
    expanded: Option<ServerId>,
    path_input: Entity<InputState>,
    url_input: Entity<InputState>,
    sha_input: Entity<InputState>,
}

impl EditorLanguagesView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rt = state.read(cx).runtime.clone();
        cx.spawn(async move |this, cx| {
            let mut rx = rt.lsp().subscribe();
            while let Ok(ev) = rx.recv().await {
                let hit = classify_lsp_event(&ev).0
                    || matches!(
                        ev,
                        LspRuntimeEvent::ServerStarting { .. }
                            | LspRuntimeEvent::DownloadProgress { .. }
                            | LspRuntimeEvent::DownloadFinished { .. }
                            | LspRuntimeEvent::OverridesChanged
                    );
                if hit && this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut inp =
            |h, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(h));
        Self {
            state,
            expanded: None,
            path_input: inp("Absolute binary path override", cx),
            url_input: inp("https://github.com/<owner>/<repo>/releases/...", cx),
            sha_input: inp("Expected SHA-256 hex digest", cx),
        }
    }

    fn toggle_expand(&mut self, id: ServerId, w: &mut Window, cx: &mut Context<Self>) {
        if self.expanded == Some(id) {
            self.expanded = None;
            return cx.notify();
        }
        self.expanded = Some(id);
        let (custom, _) = self.state.read(cx).runtime.lsp().server_override(id);
        let url = match spec_for(id).install {
            InstallMethod::GithubReleaseArchive { repo, .. } => {
                format!("https://github.com/{repo}/releases/latest")
            }
            _ => String::new(),
        };
        self.path_input
            .update(cx, |i, cx| i.set_value(custom.unwrap_or_default(), w, cx));
        self.url_input.update(cx, |i, cx| i.set_value(url, w, cx));
        self.sha_input.update(cx, |i, cx| i.set_value("", w, cx));
        cx.notify();
    }

    fn start_download(&mut self, spec: &'static ServerSpec, cx: &mut Context<Self>) {
        let archive = match spec.install {
            InstallMethod::GithubReleaseArchive { archive, .. } => archive,
            _ => ArchiveFormat::Raw,
        };
        let (url, sha) = (
            self.url_input.read(cx).value().trim().to_owned(),
            self.sha_input.read(cx).value().trim().to_owned(),
        );
        if url.is_empty() || sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return toast(
                &self.state,
                "Enter an allowlisted HTTPS release URL and 64-char SHA-256 hex digest.",
                true,
                cx,
            );
        }
        let dl = LspDownloadSpec {
            server_id: spec.id,
            url,
            binary_name: spec.binary_name.to_owned(),
            expected_sha256: sha,
            expected_bytes: None,
            archive,
        };
        match self.state.read(cx).runtime.lsp().start_download(dl) {
            Ok(()) => cx.notify(),
            Err(e) => toast(&self.state, e, true, cx),
        }
    }

    fn save_path(&mut self, spec: &'static ServerSpec, enabled: bool, cx: &mut Context<Self>) {
        let raw = self.path_input.read(cx).value().trim().to_owned();
        let p = (!raw.is_empty()).then_some(raw.as_str());
        if p.is_some_and(|check| !Path::new(check).is_file()) {
            return toast(&self.state, "Binary path does not exist on disk.", true, cx);
        }
        match self
            .state
            .read(cx)
            .runtime
            .lsp()
            .set_server_override(spec.id, p, enabled)
        {
            Ok(()) => toast(
                &self.state,
                format!(
                    "Saved path for {}. Restart server to apply.",
                    spec.display_name
                ),
                false,
                cx,
            ),
            Err(e) => toast(&self.state, e, true, cx),
        }
        cx.notify();
    }

    fn render_row(
        &self,
        e: LspCatalogEntry,
        ws: Option<PathBuf>,
        mode: LspActivationMode,
        pal: SagePalette,
        mono: &gpui::SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (spec, id, en, custom) = (e.spec, e.spec.id, e.enabled, e.custom_path.clone());
        let kind = match spec.kind {
            ToolKind::Lsp => "LSP",
            ToolKind::Linter => "Linter",
            ToolKind::Both => "LSP + Linter",
        };
        let (b_txt, b_bg, b_fg) = lsp_badge_meta(&e, pal);
        let path_txt = e
            .installed_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| format!("{} not found on PATH", spec.binary_name));
        let rt = self.state.read(cx).runtime.clone();
        let start_stop = ws
            .filter(|_| {
                matches!(spec.kind, ToolKind::Lsp | ToolKind::Both)
                    && e.installed_path.is_some()
                    && en
            })
            .map(|ws| {
                let (lbl, stop) = if e.running {
                    ("Stop", true)
                } else {
                    ("Start", false)
                };
                let m = if mode.allows_on_demand() {
                    mode
                } else {
                    LspActivationMode::OnDemand
                };
                let on_act = cx.listener(move |_, _, _, cx| {
                    if stop {
                        rt.lsp().stop_server_async(ws.clone(), id);
                    } else {
                        rt.lsp().start_server_async(ws.clone(), id, m, true, false);
                    }
                    cx.notify();
                });
                subtle_action_button(format!("lsp-act-{}", id.id()), lbl, pal, on_act)
                    .into_any_element()
            });
        let cfg_btn = chevron_button(
            format!("lsp-cfg-{}", id.id()),
            if e.installed_path.is_some() {
                "Configure"
            } else {
                "Install"
            },
            self.expanded == Some(id),
            pal,
            cx.listener(move |t, _, w, cx| t.toggle_expand(id, w, cx)),
        );
        let sw_btn = switch_control(
            format!("lsp-en-{}", id.id()),
            spec.display_name,
            en,
            pal,
            cx.listener(move |t, _, _, cx| {
                let _ =
                    t.state
                        .read(cx)
                        .runtime
                        .lsp()
                        .set_server_override(id, custom.as_deref(), !en);
                cx.notify();
            }),
        );
        let title_row = h_flex()
            .gap(px(8.0))
            .child(row_title(spec.display_name, pal))
            .child(status_badge(kind, pal.row_selected, pal.text_muted))
            .child(status_badge(b_txt, b_bg, b_fg));
        let sub_lbl = format!("{} · {path_txt}", spec.languages.join(", "));
        let meta = v_flex()
            .flex_1()
            .min_w(px(200.0))
            .gap(px(2.0))
            .child(title_row)
            .child(
                muted_text(px(11.5), sub_lbl, pal)
                    .font_family(mono.clone())
                    .truncate(),
            );
        let ctrls = h_flex()
            .gap(px(8.0))
            .flex_shrink_0()
            .children(start_stop)
            .child(cfg_btn)
            .child(sw_btn);
        let header = card_row().gap(px(6.0)).child(
            h_flex()
                .w_full()
                .justify_between()
                .gap(px(10.0))
                .flex_wrap()
                .child(meta)
                .child(ctrls),
        );
        let dl = e
            .download
            .as_ref()
            .filter(|d| d.downloading || d.error.is_some())
            .map(|dl| render_lsp_dl_progress(id, dl, pal, cx.entity().downgrade()));
        let drawer = (self.expanded == Some(id)).then(|| self.render_drawer(e, pal, mono, cx));
        v_flex()
            .child(header)
            .when_some(dl, |c, p| c.child(card_row().pt_0().child(p)))
            .when_some(drawer, |c, d| c.child(d))
            .into_any_element()
    }

    fn render_drawer(
        &self,
        e: LspCatalogEntry,
        pal: SagePalette,
        mono: &gpui::SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (spec, id, en) = (e.spec, e.spec.id, e.enabled);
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
                    let _ = t
                        .state
                        .read(cx)
                        .runtime
                        .lsp()
                        .set_server_override(id, None, en);
                    t.path_input.update(cx, |i, cx| i.set_value("", w, cx));
                    cx.notify();
                }),
            )
        });
        let rm_btn = e.managed_installed.then(|| {
            action_button(
                format!("lsp-rm-{}", id.id()),
                "Remove",
                IconName::Delete,
                false,
                pal,
                cx.listener(move |t, _, _, cx| {
                    match t.state.read(cx).runtime.lsp().remove_managed_install(id) {
                        Ok(()) => toast(
                            &t.state,
                            format!("Removed managed {}.", spec.display_name),
                            false,
                            cx,
                        ),
                        Err(err) => toast(&t.state, err, true, cx),
                    }
                    cx.notify();
                }),
            )
        });
        let path_well = input_well(Input::new(&self.path_input), pal.well(), pal)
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
            render_lsp_cmd_row(cmd, pal, mono, &self.state)
        } else {
            let dl_btn = action_button(
                format!("lsp-dl-{}", id.id()),
                "Download & Verify",
                IconName::ArrowDown,
                false,
                pal,
                cx.listener(move |t, _, _, cx| t.start_download(spec, cx)),
            );
            v_flex()
                .gap(px(6.0))
                .child(muted_text(
                    px(11.5),
                    "Verified SHA-256 HTTPS download (github.com / objects.githubusercontent.com):",
                    pal,
                ))
                .child(input_well(Input::new(&self.url_input), pal.well(), pal).w_full())
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .child(input_well(Input::new(&self.sha_input), pal.well(), pal).flex_1())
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
}

impl Render for EditorLanguagesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (pal, mono) = (
            self.state.read(cx).palette(),
            cx.theme().mono_font_family.clone(),
        );
        let (ws, rt, mode) = {
            let st = self.state.read(cx);
            let pid = st.active_project.as_ref().map(|p| p.id.as_str());
            let ws = pid.and_then(|p| {
                st.repositories
                    .roots
                    .first()
                    .and_then(|r| st.runtime.project_root_path(p, &r.root_id))
            });
            (
                ws,
                st.runtime.clone(),
                st.runtime.lsp().mode_for_project(pid),
            )
        };
        let mut card = linear_card(pal);
        for (idx, spec) in catalog().iter().enumerate() {
            if idx > 0 {
                card = card.child(divider(pal));
            }
            card = card.child(self.render_row(
                rt.lsp().server_status_for(ws.as_deref(), spec.id),
                ws.clone(),
                mode,
                pal,
                &mono,
                cx,
            ));
        }
        card_section(
            "Wave 1 Language Tools",
            Some(
                "Curated zero-extension servers and linters. All servers stay idle at 0 B until activated.",
            ),
            card,
            pal,
        )
    }
}
