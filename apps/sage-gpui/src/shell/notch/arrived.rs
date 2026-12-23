use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, Context, Div, Font, FontWeight, InteractiveElement as _,
    ParentElement as _, Role, Stateful, StatefulInteractiveElement as _, Styled as _, TextRun,
    Window, div, font, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::permissions::PermissionDecision;

use super::content::{quiet_button, text_button, tick};
use super::shape::is_narrow;
use super::{Layer, Mode, Notch};
use crate::requests::{RequestCard, RequestChoice};
use crate::theme::{MONO_FONT_FAMILY, SagePalette, harness_mark};
use crate::ui::Status;

const MAX_LINE_BYTES: usize = 400;

impl Notch {
    pub(super) fn render_header(
        &self,
        layer: &Layer,
        card: &RequestCard,
        width: f32,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_open = layer.mode == Mode::Open;
        let place = match &card.project {
            Some(project) => format!("{project} · This PC"),
            None => "This PC".to_owned(),
        };
        let accent = palette.accent_text;
        h_flex()
            .h(px(30.0))
            .mt(px(5.0))
            .pl(px(18.0))
            .pr(px(14.0))
            .gap(px(8.0))
            .child(render_status(layer.seq, palette))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .font_medium()
                    .text_color(palette.text_primary)
                    .child(card.title.clone()),
            )
            .child(
                div()
                    .min_w(px(40.0))
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(place),
            )
            .child(harness_mark(&card.mark, 12.0, palette))
            .child(div().flex_1())
            .when(is_open, |header| {
                let text = if is_narrow(width) {
                    "Open"
                } else {
                    "Open in Agent"
                };
                header.child(
                    h_flex()
                        .id("notch-open-in-agent")
                        .flex_shrink_0()
                        .gap(px(5.0))
                        .px(px(6.0))
                        .h(px(24.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(|link| link.bg(accent.opacity(0.12)))
                        .text_size(px(12.0))
                        .font_medium()
                        .text_color(accent)
                        .role(Role::Button)
                        .aria_label("Open in Agent")
                        .on_click(cx.listener(|this, _, window, cx| this.open_in_agent(window, cx)))
                        .child(text)
                        .child(Icon::new(AssetIcon::ArrowUpRight).size(px(12.0))),
                )
            })
            .child(
                quiet_button("notch-later", IconName::Close, "Later (Escape)", palette)
                    .size(px(22.0))
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
    }

    pub(super) fn render_arrived(
        &self,
        seq: u64,
        card: &RequestCard,
        width: f32,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let narrow = is_narrow(width);
        let is_cut = is_cut(card, width, window);
        let last = card.choices.len().saturating_sub(1);
        let buttons = card
            .choices
            .iter()
            .enumerate()
            .filter(|(index, _)| *index == 0 || *index == last)
            .filter(|(_, choice)| !is_cut || !allows(choice))
            .map(|(index, choice)| self.render_answer(seq, index, choice, card, palette, cx))
            .collect::<Vec<_>>();
        let mut lines = card.context.lines();
        let mut context = lines.next().unwrap_or_default().to_owned();
        if lines.next().is_some() {
            context.push_str(" …");
        }
        let details = if is_cut {
            text_button("notch-details", "Show all", palette)
        } else {
            quiet_button(
                "notch-details",
                IconName::ChevronDown,
                "Show details",
                palette,
            )
        }
        .debug_selector(|| "notch-details".into())
        .on_click(cx.listener(|this, _, window, cx| this.show_details(window, cx)));
        let answers = h_flex()
            .gap(px(8.0))
            .flex_shrink_0()
            .max_w(relative(if narrow { 1.0 } else { 0.6 }))
            .children(buttons)
            .child(details);
        let question = div()
            .min_w_0()
            .when(!narrow, |question| question.flex_1())
            .text_size(px(14.0))
            .line_height(px(20.0))
            .font_medium()
            .text_color(palette.text_primary)
            .line_clamp(if narrow { 2 } else { 1 })
            .text_ellipsis()
            .child(card.question.clone());
        let context = (!context.is_empty()).then(|| {
            div()
                .truncate()
                .text_size(px(12.0))
                .line_height(px(19.0))
                .text_color(palette.text_secondary)
                .when(card.context_is_code, |text| {
                    text.font_family(MONO_FONT_FAMILY)
                })
                .child(context)
        });
        let rows = v_flex().mt(px(3.0)).pl(px(18.0)).pr(px(14.0)).pb(px(13.0));
        if narrow {
            return rows
                .child(question)
                .children(context)
                .child(answers.mt(px(8.0)));
        }
        let first_row = h_flex().min_h(px(34.0)).gap(px(8.0));
        rows.child(first_row.child(question).child(answers))
            .children(context)
    }

    pub(super) fn render_answer(
        &self,
        seq: u64,
        index: usize,
        choice: &RequestChoice,
        card: &RequestCard,
        palette: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let picked = seq == self.layer.seq && self.picked == Some(index);
        let primary = index == 0 && card.suggests_first;
        choice_surface(
            h_flex().id(("notch-answer", index)),
            choice,
            primary,
            palette,
        )
        .debug_selector(move || format!("notch-answer-{index}"))
        .min_w_0()
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(6.0))
        .rounded(px(7.0))
        .text_size(px(12.5))
        .when(picked, |button| {
            button.opacity(0.7).child(tick(primary, palette))
        })
        .child(div().min_w_0().truncate().child(choice.label.clone()))
        .on_click(cx.listener(move |this, _, window, cx| this.choose(seq, index, window, cx)))
    }
}

fn render_status(seq: u64, palette: &SagePalette) -> Div {
    let color = palette.warning;
    div()
        .relative()
        .flex_shrink_0()
        .size(px(15.0))
        .child(
            div()
                .absolute()
                .rounded_full()
                .border_1()
                .border_color(color)
                .with_animation(
                    ("notch-ring", seq),
                    Animation::new(Duration::from_millis(850)),
                    |ring, time| {
                        let time = ((time - 0.176) / 0.824).clamp(0.0, 1.0);
                        ring.inset(px(-9.0 * time)).opacity(0.8 * (1.0 - time))
                    },
                ),
        )
        .child(Status::NeedsInput.icon(palette).size(px(15.0)))
}

pub(super) fn choice_surface(
    button: Stateful<Div>,
    choice: &RequestChoice,
    primary: bool,
    palette: &SagePalette,
) -> Stateful<Div> {
    let (fill, text, border) = if primary {
        (
            palette.text_primary,
            palette.text_inverse,
            palette.text_primary,
        )
    } else {
        (
            palette.row_selected,
            palette.text_primary,
            palette.hairline_strong,
        )
    };
    let focus = palette.accent;
    button
        .border_1()
        .border_color(border)
        .bg(fill)
        .text_color(text)
        .font_medium()
        .cursor_pointer()
        .hover(move |button| button.bg(fill.opacity(0.88)))
        .tab_index(0)
        .focus_visible(move |button| button.border_color(focus))
        .role(Role::Button)
        .aria_label(choice.label.clone())
}

fn allows(choice: &RequestChoice) -> bool {
    matches!(
        choice.decision,
        PermissionDecision::AllowOnce | PermissionDecision::AllowAlways(_)
    )
}

fn is_cut(card: &RequestCard, width: f32, window: &Window) -> bool {
    let text_font = window.text_style().font();
    let medium = Font {
        weight: FontWeight::MEDIUM,
        ..text_font.clone()
    };
    let context_font = if card.context_is_code {
        font(MONO_FONT_FAMILY)
    } else {
        text_font
    };
    let room = width - 36.0;
    let answers = [card.choices.first(), card.choices.last()]
        .into_iter()
        .flatten()
        .map(|choice| line_width(&choice.label, 13.0, &medium, window) + 30.0)
        .sum::<f32>()
        + 80.0;
    let question_room = if is_narrow(width) {
        room
    } else {
        room - answers.min(room * 0.6) - 8.0
    };
    line_width(&card.question, 14.0, &medium, window) > question_room
        || line_width(&card.context, 12.0, &context_font, window) > room
}

fn line_width(text: &str, size: f32, font: &Font, window: &Window) -> f32 {
    if text.len() > MAX_LINE_BYTES || text.contains(['\n', '\r']) {
        return f32::INFINITY;
    }
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        ..TextRun::default()
    };
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), px(size), &[run], None);
    f32::from(line.width())
}
