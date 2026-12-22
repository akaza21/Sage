use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Div, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Toggled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::ItemContent;
use sage_ui_model::HarnessMark;

use super::{InboxCard, question, single_choice};
use crate::agent::{
    is_hidden_command_summary, is_plan_approval_card, render_approval_summary_body,
    render_question_url_row,
};
use crate::surface::now::model::{InboxItem, question_title};
use crate::surface::now::thread_rows::open_in_agent;
use crate::theme::{SagePalette, harness_mark};
use crate::ui::Labeled as _;

const TEXT_ARRIVES: Duration = Duration::from_millis(300);

impl InboxCard {
    fn headline(&self) -> SharedString {
        self.item.headline().into()
    }

    fn render_header(&self, palette: &SagePalette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let thread = self.item.thread();
        let device = self.state.read(cx).local_device_name();
        h_flex()
            .gap(px(9.0))
            .items_center()
            .text_size(px(12.5))
            .child(thread.status.icon(palette).size(px(15.0)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_medium()
                    .text_color(palette.text_primary)
                    .child(thread.title.clone()),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.0))
                    .items_center()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(format!("{} · {device}", thread.project)),
                    )
                    .children(
                        thread
                            .brand
                            .map(|brand| harness_mark(&HarnessMark::Brand(brand), 12.0, palette)),
                    ),
            )
            .child(open_in_agent("now-card-open", &self.state, thread, palette))
    }

    fn render_details(&self, palette: &SagePalette) -> Option<AnyElement> {
        let InboxItem::Request { request, .. } = &self.item else {
            return None;
        };
        let ItemContent::PermissionRequest {
            summary,
            reason,
            is_plan_approval,
            ..
        } = &request.item.content
        else {
            return None;
        };
        let reason = reason.as_ref().map(|reason| reason.as_str().trim());
        let is_question = question(&self.item).is_some();
        let show_summary = !is_question && !summary.as_str().trim().is_empty();
        let key = self.item.key();
        Some(
            v_flex()
                .gap(px(10.0))
                .text_size(px(13.0))
                .line_height(px(19.0))
                .text_color(palette.text_secondary)
                .children(
                    reason
                        .filter(|reason| !reason.is_empty())
                        .map(|reason| div().whitespace_normal().child(reason.to_owned())),
                )
                .when(show_summary, |details| {
                    details.child(render_approval_summary_body(
                        "now",
                        key,
                        summary.as_str(),
                        is_plan_approval_card(*is_plan_approval, summary.as_str()),
                        is_hidden_command_summary(summary.as_str()),
                        palette,
                    ))
                })
                .into_any_element(),
        )
    }

    fn render_form(&self, palette: &SagePalette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let form = question(&self.item).filter(|form| single_choice(form).is_none());
        let key = self.item.key().to_owned();
        let questions = form.map_or(&[][..], |form| form.questions.as_slice());
        let several = questions.len() > 1;
        v_flex()
            .gap(px(12.0))
            .children(
                form.and_then(|form| form.url.as_ref())
                    .map(|url| render_question_url_row("now", &key, url, palette)),
            )
            .children(questions.iter().map(|question| {
                let id = question.id.as_str().to_owned();
                let options = question.options.as_ref().map_or(&[][..], |o| o.as_slice());
                let picked = self.picked.get(&id);
                v_flex()
                    .gap(px(6.0))
                    .when(several, |column| {
                        column.child(
                            div()
                                .text_size(px(13.0))
                                .text_color(palette.text_primary)
                                .child(question_title(question)),
                        )
                    })
                    .children(options.iter().map(|option| {
                        let label = option.label.as_str().to_owned();
                        let is_picked = picked.is_some_and(|picked| picked.contains(&label));
                        let (question_id, multi) = (id.clone(), question.multi_select);
                        choice_row(
                            format!("now-option-{id}-{label}"),
                            label.clone().into(),
                            option.description.as_str().trim().to_owned().into(),
                            false,
                            palette,
                        )
                        .aria_toggled(if is_picked {
                            Toggled::True
                        } else {
                            Toggled::False
                        })
                        .children(is_picked.then(|| tick(palette.accent_text)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_option(&question_id, &label, multi, cx);
                        }))
                    }))
                    .children(self.inputs.get(&id).map(|input| {
                        let field = Input::new(input).appearance(false).bordered(false).small();
                        reply_pill(palette).child(div().flex_1().min_w_0().child(
                            if question.secret {
                                field.mask_toggle()
                            } else {
                                field
                            },
                        ))
                    }))
            }))
    }

    fn render_choices(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let hidden_command = matches!(
            &self.item,
            InboxItem::Request { request, .. } if matches!(
                &request.item.content,
                ItemContent::PermissionRequest { summary, .. }
                    if is_hidden_command_summary(summary.as_str())
            )
        );
        let numbered = self.answers_by_number();
        v_flex()
            .id("now-choices")
            .max_h(px(320.0))
            .overflow_y_scroll()
            .gap(px(6.0))
            .children(self.choices.iter().enumerate().map(|(index, choice)| {
                let primary = index == 0 && !hidden_command;
                let badge = if self.chosen == Some(index) {
                    Some(tick(if primary {
                        palette.text_inverse
                    } else {
                        palette.accent_text
                    }))
                } else {
                    (numbered && index < 9).then(|| key_badge(index + 1, primary, palette))
                };
                choice_row(
                    format!("now-choice-{}", index + 1),
                    choice.label.clone(),
                    choice.detail.clone(),
                    primary,
                    palette,
                )
                .when(
                    self.sending.is_some() && self.chosen != Some(index),
                    |row| row.opacity(0.5),
                )
                .children(badge)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(index, cx)))
            }))
    }

    fn render_reply(&self, palette: &SagePalette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let hover = palette.fill_active;
        reply_pill(palette)
            .mt(px(10.0))
            .pr(px(4.0))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.reply)
                        .appearance(false)
                        .bordered(false)
                        .small(),
                ),
            )
            .child(
                h_flex()
                    .id("now-reply-send")
                    .labeled("Send reply (Enter)")
                    .size(px(24.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(palette.row_selected)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(|this, _, window, cx| this.send_reply(window, cx)))
                    .child(
                        Icon::new(IconName::ArrowUp)
                            .size(px(13.0))
                            .text_color(palette.text_secondary),
                    ),
            )
    }
}

fn choice_row(
    id: String,
    label: SharedString,
    detail: SharedString,
    primary: bool,
    palette: &SagePalette,
) -> Stateful<Div> {
    let selector = id.clone();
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
    let (hover, focus) = (palette.fill_active, palette.accent);
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .min_h(px(34.0))
        .flex_shrink_0()
        .py(px(5.0))
        .pl(px(12.0))
        .pr(px(10.0))
        .gap(px(10.0))
        .items_center()
        .rounded(px(8.0))
        .bg(fill)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .focus_visible(move |s| s.border_color(focus))
        .map(|row| {
            if primary {
                row.hover(|s| s.opacity(0.92))
            } else {
                row.hover(move |s| s.bg(hover))
            }
        })
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .text_size(px(13.0))
                .text_color(text)
                .child(div().whitespace_normal().font_medium().child(label))
                .when(!detail.is_empty(), |column| {
                    column.child(
                        div()
                            .whitespace_normal()
                            .text_size(px(12.0))
                            .opacity(0.65)
                            .child(detail),
                    )
                }),
        )
}

fn key_badge(number: usize, primary: bool, palette: &SagePalette) -> AnyElement {
    let color = if primary {
        palette.text_inverse
    } else {
        palette.text_secondary
    };
    h_flex()
        .size(px(18.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .border_1()
        .border_color(color.opacity(0.35))
        .text_size(px(11.0))
        .text_color(color)
        .child(number.to_string())
        .into_any_element()
}

fn tick(color: Hsla) -> AnyElement {
    Icon::new(IconName::Check)
        .size(px(14.0))
        .flex_shrink_0()
        .text_color(color)
        .into_any_element()
}

fn reply_pill(palette: &SagePalette) -> Div {
    h_flex()
        .h(px(34.0))
        .flex_shrink_0()
        .px(px(8.0))
        .items_center()
        .rounded(px(17.0))
        .bg(palette.input_bg)
        .border_1()
        .border_color(palette.hairline_strong)
        .text_size(px(13.0))
}

impl Render for InboxCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let hover = palette.text_primary;
        let content = v_flex()
            .child(self.render_header(&palette, cx))
            .child(
                div()
                    .mt(px(10.0))
                    .whitespace_normal()
                    .text_size(px(20.0))
                    .line_height(px(28.0))
                    .font_medium()
                    .text_color(palette.text_primary)
                    .child(self.headline()),
            )
            .children(
                self.render_details(&palette)
                    .map(|details| div().mt(px(6.0)).child(details)),
            )
            .when(!self.answers_by_number(), |card| {
                card.child(div().mt(px(14.0)).child(self.render_form(&palette, cx)))
            })
            .child(div().mt(px(14.0)).child(self.render_choices(&palette, cx)))
            .when(self.takes_reply(cx), |card| {
                card.child(self.render_reply(&palette, cx))
            })
            .when(question(&self.item).is_some(), |card| {
                card.child(
                    h_flex().mt(px(10.0)).justify_end().child(
                        div()
                            .id("now-dismiss")
                            .debug_selector(|| "now-dismiss".to_owned())
                            .role(Role::Button)
                            .aria_label("Dismiss question")
                            .tab_index(0)
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .hover(move |s| s.text_color(hover))
                            .focus_visible(move |s| s.text_color(hover))
                            .child("Dismiss question")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.sending.is_none() {
                                    this.send(PermissionDecision::DENY, None, cx);
                                }
                            })),
                    ),
                )
            });
        div()
            .id(SharedString::from(format!("now-card-{}", self.item.key())))
            .debug_selector(|| "now-card".to_owned())
            .w_full()
            .pt(px(16.0))
            .px(px(22.0))
            .pb(px(18.0))
            .rounded(px(14.0))
            .bg(palette.surface_elevated)
            .border_1()
            .border_color(palette.hairline_strong)
            .child(content.with_animation(
                ("now-card-content", self.turns_in_front),
                Animation::new(TEXT_ARRIVES),
                |content, t| content.opacity(((t - 0.4) / 0.6).clamp(0.0, 1.0)),
            ))
    }
}
