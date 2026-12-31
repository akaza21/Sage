//! Editor subsection (Options / Languages sub-tabs) extracted from `settings/mod.rs`.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Global, InteractiveElement as _,
    IntoElement, ParentElement, Styled, Window, px,
};
use gpui_component::{h_flex, v_flex};

use super::{SettingsView, editor_languages, rows, sections, ui};
use crate::theme::SagePalette;

#[derive(Default)]
struct EditorLanguagesHost {
    view: Option<Entity<editor_languages::EditorLanguagesView>>,
    show_languages: bool,
    open_requested: bool,
    workspace_layer: bool,
}
impl Global for EditorLanguagesHost {}

pub(crate) fn request_editor_languages_tab(cx: &mut App) {
    if !cx.has_global::<EditorLanguagesHost>() {
        cx.set_global(EditorLanguagesHost::default());
    }
    let h = cx.global_mut::<EditorLanguagesHost>();
    (h.show_languages, h.open_requested) = (true, true);
}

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
    let (show_langs, ws_layer, view) = {
        let h = cx.global_mut::<EditorLanguagesHost>();
        if std::mem::take(&mut h.open_requested) {
            h.show_languages = true;
        }
        (h.show_languages, h.workspace_layer, h.view.clone())
    };
    let lang_view = view.unwrap_or_else(|| {
        let e = cx.new(|cx| editor_languages::EditorLanguagesView::new(state.clone(), window, cx));
        cx.global_mut::<EditorLanguagesHost>().view = Some(e.clone());
        e
    });
    let pill = |id, l, on, show| {
        let click = cx.listener(move |_, _, _, cx| {
            cx.global_mut::<EditorLanguagesHost>().show_languages = show;
            cx.notify();
        });
        ui::segment_pill(id, l, None, on, ui::SegmentSize::Regular, pal, click)
    };
    let tabs = ui::segmented_bar(pal)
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
        let card = sections::render_lsp_mode_card(
            &state,
            ws_layer,
            pal,
            |ws, cx| {
                cx.global_mut::<EditorLanguagesHost>().workspace_layer = ws;
                cx.notify();
            },
            cx,
        );
        rows::page(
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
