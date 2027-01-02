//! Unified overlay popovers (`ContextMenu` dropdowns for Harnesses & Voice) and
//! the `Options | Languages` Editor section host for `SettingsView`.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Global, IntoElement as _, ParentElement as _,
    Styled as _, Window, prelude::*, px,
};
use gpui_component::{h_flex, v_flex};
use sage_domain::harness::ModelOption;
use sage_workbench_store::EditorValue;

use super::SettingsView;
use super::editor_choices::LSP_MODES;
use super::editor_languages::EditorLanguagesView;
use super::rows::{muted_text, page};
use super::ui::{
    SegmentSize, card_row, card_section, divider, linear_card, segment_pill, segmented_bar,
    setting_row, subtle_action_button,
};
use super::voice::IDLE_UNLOAD_OPTIONS;
use sage_gpui_chat::agent::cap_effort;
use sage_gpui_core::popover::closing;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{ContextMenu, ContextMenuItem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsPopover {
    HarnessModel,
    HarnessEffort,
    VoiceInputDevice,
    VoiceIdleUnload,
}

pub(super) fn render_settings_popover(
    view: &SettingsView,
    palette: SagePalette,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Option<AnyElement> {
    let (kind, anchor) = view.open_popover?;
    let entity = cx.entity();
    let (id, width, groups) = match kind {
        SettingsPopover::HarnessModel => {
            let expected = view.effective_default_harness_id(cx);
            if view.harness_models_for != expected {
                return None;
            }
            let models = &view.harness_models;
            let active = ModelOption::launched(models, view.configured_default_model_id.as_deref())
                .map(|m| m.id.as_str());
            let items: Vec<_> = models
                .iter()
                .take(80)
                .map(|model| {
                    let mid = model.id.clone();
                    let target = entity.clone();
                    let chosen = active == Some(model.id.as_str());
                    let suffix = model
                        .context_window
                        .map(|t| format!("{}k", t / 1_000))
                        .unwrap_or_default();
                    ContextMenuItem::new(
                        format!("hc-model-opt-{}", model.id),
                        model.name.clone(),
                        move |_, cx| {
                            target
                                .update(cx, |this, cx| this.select_default_model(mid.clone(), cx));
                        },
                    )
                    .checked(chosen)
                    .keys(suffix)
                })
                .collect();
            if items.is_empty() {
                return None;
            }
            ("settings-harness-model-menu", 260.0, vec![items])
        }
        SettingsPopover::HarnessEffort => {
            let expected = view.effective_default_harness_id(cx);
            if view.harness_models_for != expected {
                return None;
            }
            let launched = ModelOption::launched(
                &view.harness_models,
                view.configured_default_model_id.as_deref(),
            );
            let levels = launched
                .and_then(|m| m.effort_levels.as_ref())
                .filter(|v| !v.is_empty())?;
            let current = view.configured_default_effort.as_deref();
            let mut items = Vec::with_capacity(levels.len() + 1);
            let target_def = entity.clone();
            items.push(
                ContextMenuItem::new("hc-effort-opt-default", "Default", move |_, cx| {
                    target_def.update(cx, |this, cx| this.select_default_effort(None, cx));
                })
                .checked(current.is_none()),
            );
            for level in levels {
                let lv = level.clone();
                let target = entity.clone();
                let chosen = current == Some(level.as_str());
                items.push(
                    ContextMenuItem::new(
                        format!("hc-effort-opt-{level}"),
                        cap_effort(level),
                        move |_, cx| {
                            target.update(cx, |this, cx| {
                                this.select_default_effort(Some(lv.clone()), cx);
                            });
                        },
                    )
                    .checked(chosen),
                );
            }
            ("settings-harness-effort-menu", 200.0, vec![items])
        }
        SettingsPopover::VoiceInputDevice => {
            let current = view.voice_prefs.input_device_id.as_deref();
            let mut items = Vec::with_capacity(view.voice_devices.len() + 1);
            let target_sys = entity.clone();
            items.push(
                ContextMenuItem::new("voice-dev-default", "System Default", move |_, cx| {
                    target_sys.update(cx, |this, cx| {
                        this.change_voice_prefs("microphone", |p| p.input_device_id = None, cx);
                    });
                })
                .checked(current.is_none()),
            );
            for (idx, dev) in view.voice_devices.iter().take(12).enumerate() {
                let did = dev.id.clone();
                let target = entity.clone();
                let label = if dev.is_default {
                    format!("{} (default)", dev.name)
                } else {
                    dev.name.clone()
                };
                items.push(
                    ContextMenuItem::new(format!("voice-dev-{idx}"), label, move |_, cx| {
                        target.update(cx, |this, cx| {
                            let chosen = Some(did.clone());
                            this.change_voice_prefs(
                                "microphone",
                                |p| p.input_device_id = chosen,
                                cx,
                            );
                        });
                    })
                    .checked(current == Some(dev.id.as_str())),
                );
            }
            ("settings-voice-device-menu", 240.0, vec![items])
        }
        SettingsPopover::VoiceIdleUnload => {
            let current = view.voice_prefs.idle_unload_secs;
            let items: Vec<_> = IDLE_UNLOAD_OPTIONS
                .into_iter()
                .map(|(id, label, secs)| {
                    let target = entity.clone();
                    ContextMenuItem::new(id, label, move |_, cx| {
                        target.update(cx, |this, cx| {
                            this.change_voice_prefs(
                                "voice settings",
                                |p| p.idle_unload_secs = secs,
                                cx,
                            );
                        });
                    })
                    .checked(current == secs)
                })
                .collect();
            ("settings-voice-idle-menu", 180.0, vec![items])
        }
    };
    let menu = ContextMenu::new(id, anchor, groups).width(width);
    let close = closing(&entity, |this| this.open_popover.take().is_some());
    Some(menu.render(palette, window, close, cx))
}

#[derive(Default)]
struct EditorLanguagesHost {
    view: Option<Entity<EditorLanguagesView>>,
    show_languages: bool,
    workspace_layer: bool,
}
impl Global for EditorLanguagesHost {}

pub(super) fn render_editor_section(
    settings: &SettingsView,
    options_body: AnyElement,
    pal: SagePalette,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    if !cx.has_global::<EditorLanguagesHost>() {
        cx.set_global(EditorLanguagesHost::default());
    }
    let state = settings.state.clone();
    let requested = sage_gpui_core::workbench_shared::take_editor_languages_tab_request(cx);
    let (show_langs, ws_layer, view) = {
        let h = cx.global_mut::<EditorLanguagesHost>();
        if requested {
            h.show_languages = true;
        }
        (h.show_languages, h.workspace_layer, h.view.clone())
    };
    let pill = |id, l, on, show| {
        let click = cx.listener(move |_, _, _, cx| {
            cx.global_mut::<EditorLanguagesHost>().show_languages = show;
            cx.notify();
        });
        segment_pill(id, l, None, on, SegmentSize::Regular, pal, click)
    };
    let tabs = segmented_bar(pal)
        .child(pill(
            "settings-editor-subtab-options",
            "Options",
            !show_langs,
            false,
        ))
        .child(pill(
            "settings-editor-subtab-languages",
            "Languages",
            show_langs,
            true,
        ));
    let body = if show_langs {
        let lang_view = view.unwrap_or_else(|| {
            let e = cx.new(|cx| EditorLanguagesView::new(state.clone(), window, cx));
            cx.global_mut::<EditorLanguagesHost>().view = Some(e.clone());
            e
        });
        let card = render_lsp_mode_card(
            &state,
            ws_layer,
            pal,
            |ws, cx| {
                cx.global_mut::<EditorLanguagesHost>().workspace_layer = ws;
                cx.notify();
            },
            cx,
        );
        page(
            "Languages",
            "Native LSP servers, on-save linters, integrity-checked downloads, and path overrides.",
            pal,
        )
        .debug_selector(|| "settings-editor-languages-page".to_owned())
        .child(card)
        .child(lang_view)
        .into_any_element()
    } else {
        options_body
    };
    v_flex()
        .w_full()
        .gap(px(16.0))
        .child(h_flex().justify_start().child(tabs))
        .child(body)
        .into_any_element()
}

fn render_lsp_mode_card(
    state: &Entity<WorkbenchState>,
    ws_layer: bool,
    palette: SagePalette,
    on_layer: impl Fn(bool, &mut Context<SettingsView>) + Copy + 'static,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    macro_rules! seg {
        ($id:expr, $l:expr, $on:expr, $f:expr) => {
            segment_pill($id, $l, None, $on, SegmentSize::Regular, palette, $f)
        };
    }
    let st = state.read(cx);
    let project_name = st
        .active_repo_project()
        .and_then(|_| st.active_project.as_ref().map(|p| p.name.clone()));
    let has_p = st.active_repo_project().is_some();
    let ws_label = project_name
        .map(|name| format!("{name} (Workspace)"))
        .unwrap_or_else(|| "Workspace".to_owned());
    let map = if ws_layer && has_p {
        &st.editor_settings
    } else {
        &st.editor_setting_layers.user
    };
    let mode = match map.get("editor.lsp.mode") {
        Some(EditorValue::Text(v)) => *v,
        _ => "onDemand",
    };
    let over = st
        .editor_setting_layers
        .project
        .contains_key("editor.lsp.mode");
    let lay_u = cx.listener(move |_, _, _, cx| on_layer(false, cx));
    let lay_p = cx.listener(move |_, _, _, cx| on_layer(true, cx));
    let layers = segmented_bar(palette)
        .child(seg!("lsp-layer-user", "User", !ws_layer || !has_p, lay_u))
        .when(has_p, |b| {
            b.child(seg!("lsp-layer-project", ws_label, ws_layer, lay_p))
        });
    let modes = segmented_bar(palette).children(LSP_MODES.map(|(id, l, v)| {
        let pick = cx.listener(move |t, _, _, cx| {
            t.state.update(cx, |s, cx| {
                let j = serde_json::Value::String(v.into());
                if ws_layer && s.active_repo_project().is_some() {
                    s.save_project_editor_setting("editor.lsp.mode", Some(&j), cx);
                } else {
                    s.save_user_editor_setting("editor.lsp.mode", j, cx);
                }
            });
            cx.notify();
        });
        seg!(id, l, mode == v, pick)
    }));
    let card = linear_card(palette)
        .child(setting_row(
            "Scope",
            "Apply globally or to the active workspace.",
            palette,
            layers,
        ))
        .child(divider(palette))
        .child(setting_row(
            "Activation Mode",
            "On demand stays at 0 B idle until you start a server or opt in a build-running linter; Auto starts on open.",
            palette,
            modes,
        ))
        .when(ws_layer && over, |c| {
            let rst = subtle_action_button(
                "lsp-mode-reset",
                "Follow User Setting",
                palette,
                cx.listener(|t, _, _, cx| {
                    t.state.update(cx, |s, cx| {
                        s.save_project_editor_setting("editor.lsp.mode", None, cx)
                    });
                    cx.notify();
                }),
            );
            c.child(divider(palette)).child(
                card_row().child(
                    h_flex()
                        .justify_between()
                        .child(muted_text(
                            px(12.0),
                            "Workspace overrides user LSP mode.",
                            palette,
                        ))
                        .child(rst),
                ),
            )
        });
    card_section(
        "Language Server Policy",
        Some("Control when native servers and linters run."),
        card,
        palette,
    )
    .into_any_element()
}
