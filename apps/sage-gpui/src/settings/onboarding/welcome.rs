use gpui::{Context, Div, ParentElement as _, Styled as _, px};
use gpui_component::{IconName, h_flex, v_flex};

use super::{OnboardingView, headline, icon_title};
use crate::settings::appearance_actions::save_curated_theme;
use crate::settings::curated_themes::{active_curated_theme_id, render_curated_theme_grid};
use crate::settings::rows::muted_text;
use crate::settings::ui::{card_row, card_section, card_surface, linear_card};
use crate::theme::{SagePalette, sage_mark_icon};

const CAPABILITIES: [(&str, &str, IconName); 4] = [
    (
        "Multiple Coding Agents",
        "Run Claude Code, Codex, Antigravity, Pi, OpenCode, or custom agents side by side.",
        IconName::Bot,
    ),
    (
        "Fast Local Storage",
        "Native desktop speed with local chat history stored on your device.",
        IconName::Cpu,
    ),
    (
        "Editor & Source Control",
        "Switch to Editor mode for Explorer, Search, Git diffs, and the integrated terminal.",
        IconName::File,
    ),
    (
        "Offline Voice & Live Preview",
        "On-device voice dictation and on-demand Browser Preview.",
        IconName::Mic,
    ),
];

impl OnboardingView {
    pub(super) fn render_welcome(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let accent = &self.ui_appearance.dark_theme.accent;
        let active = active_curated_theme_id(state.theme, state.dark_preset, accent);
        let (view, picking) = (cx.weak_entity(), cx.weak_entity());
        let themes = render_curated_theme_grid(
            "ob-theme",
            active,
            self.theme_grid_cols,
            palette,
            move |columns, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.theme_grid_cols = columns;
                    cx.notify();
                });
            },
            move |theme, window, cx| {
                let _ = picking.update(cx, |this, cx| {
                    save_curated_theme(&this.state, theme, &mut this.ui_appearance, window, cx);
                    cx.notify();
                });
            },
        );
        v_flex()
            .gap(px(18.0))
            .child(render_hero(palette))
            .child(render_capabilities(palette))
            .child(card_section(
                "Choose a Theme",
                Some("Previewed live across the workbench — you can switch anytime in Settings."),
                linear_card(palette).child(card_row().child(themes)),
                palette,
            ))
    }
}

fn render_hero(palette: SagePalette) -> Div {
    let detail = "Run coding agents side by side, inspect diffs, edit code, and keep every session stored locally.";
    h_flex()
        .gap(px(14.0))
        .child(
            h_flex()
                .size(px(42.0))
                .rounded(px(10.0))
                .bg(card_surface(palette))
                .border_1()
                .border_color(palette.hairline_strong)
                .justify_center()
                .flex_shrink_0()
                .child(sage_mark_icon(22.0, palette.accent)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(3.0))
                .child(headline(
                    18.0,
                    "Your local-first AI coding workbench",
                    palette,
                ))
                .child(muted_text(px(12.5), detail, palette).line_height(px(18.0))),
        )
}

fn render_capabilities(palette: SagePalette) -> Div {
    let cards = CAPABILITIES.map(|(title, detail, icon)| {
        linear_card(palette)
            .flex_1()
            .min_w(px(260.0))
            .p(px(14.0))
            .gap(px(6.0))
            .child(icon_title(icon, title, palette))
            .child(muted_text(px(12.0), detail, palette).line_height(px(17.0)))
    });
    h_flex()
        .w_full()
        .items_stretch()
        .flex_wrap()
        .gap(px(10.0))
        .children(cards)
}
