//! Optional Onboarding Step 3: background multi-harness session history import.

use gpui::{Context, Div, InteractiveElement as _, ParentElement as _, Styled as _, div, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};

use super::{OnboardingView, Step, headline};
use crate::settings::import_sessions_panel::render_import_rows;
use crate::settings::rows::{buttons, muted_text, rows_card, split_row};
use crate::settings::ui::{action_button, subtle_action_button};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::first_click;

impl OnboardingView {
    pub(super) fn render_import(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let (scanning, running, selected_count) = {
            let import = &self.state.read(cx).session_import;
            (
                import.scanning,
                import.is_running(),
                import.selected_importable_count(),
            )
        };
        let title = v_flex()
            .flex_1()
            .min_w(px(220.0))
            .gap(px(2.0))
            .child(headline(15.0, "Import existing sessions (optional)", palette))
            .child(muted_text(
                px(12.0),
                "Bring past Claude Code, Codex, Antigravity, and Pi conversations into Sage. Imported chats start in Done and open immediately when you follow up.",
                palette,
            ));
        let rescan = if scanning {
            busy_button("onboard-import-rescan", "Scanning…", palette)
        } else {
            action_button(
                "onboard-import-rescan",
                "Rescan",
                IconName::RefreshCw,
                running,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |s, cx| s.scan_importable_sessions(cx));
                }),
            )
        };
        let rows = render_import_rows(&self.state, "onboard-import", palette, cx);
        let list = rows_card(rows, palette)
            .id("onboard-import-list")
            .debug_selector(|| "onboard-import-list".to_owned())
            .max_h(px(280.0))
            .overflow_y_scrollbar();

        let import_label = if running {
            "Importing in background…".to_owned()
        } else if selected_count > 0 {
            format!("Import {selected_count} in background")
        } else {
            "Import in background".to_owned()
        };
        let import_btn = Button::new("onboard-import-start")
            .debug_selector(|| "onboard-import-start".to_owned())
            .primary()
            .small()
            .h(px(28.0))
            .disabled(running || selected_count == 0)
            .icon(IconName::ArrowDown)
            .label(import_label)
            .on_click(first_click(cx.listener(|this, _, _, cx| {
                let started = this.state.update(cx, |s, cx| s.start_session_import(cx));
                if started {
                    this.set_step(Step::Launch, cx);
                }
            })));
        let skip_btn = subtle_action_button(
            "onboard-import-skip",
            "Skip for now",
            palette,
            cx.listener(|this, _, _, cx| this.set_step(Step::Launch, cx)),
        );
        let action_bar = h_flex()
            .w_full()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w(px(180.0)).child(muted_text(
                px(11.5),
                "Importing runs in the background — click Import and keep going right away.",
                palette,
            )))
            .child(h_flex().gap(px(8.0)).child(skip_btn).child(import_btn));

        v_flex()
            .gap(px(14.0))
            .child(split_row(title, buttons([rescan])))
            .child(list)
            .child(action_bar)
    }
}
