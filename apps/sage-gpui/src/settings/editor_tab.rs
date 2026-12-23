use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::{IconName, h_flex, scroll::Scrollbar, v_flex};

use super::editor_options::EditorOptions;
use crate::state::{SettingsSection, WorkbenchState};
use crate::ui::action_button;

pub struct EditorSettingsTab {
    state: Entity<WorkbenchState>,
    options: Entity<EditorOptions>,
    scroll: ScrollHandle,
}

impl EditorSettingsTab {
    pub fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        Self {
            options: cx.new(|cx| EditorOptions::new(state.clone(), cx)),
            state,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for EditorSettingsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let state = self.state.clone();
        let sage_settings = action_button(
            "editor-sage-settings",
            "Sage Settings",
            IconName::ArrowRight,
            false,
            palette,
            move |_, _, cx| {
                state.update(cx, |s, cx| {
                    s.open_settings_section(SettingsSection::Appearance, cx);
                });
            },
        );
        div()
            .relative()
            .size_full()
            .text_color(palette.text_primary)
            .child(
                v_flex()
                    .id("editor-settings-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(836.0))
                            .mx_auto()
                            .px(px(32.0))
                            .py(px(22.0))
                            .gap(px(12.0))
                            .child(
                                h_flex().justify_end().child(
                                    div()
                                        .debug_selector(|| "editor-sage-settings".to_owned())
                                        .child(sage_settings),
                                ),
                            )
                            .child(self.options.clone()),
                    ),
            )
            .child(Scrollbar::vertical(&self.scroll))
    }
}
