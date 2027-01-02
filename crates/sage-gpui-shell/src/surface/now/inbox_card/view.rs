use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Div, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Toggled, Window, canvas, div, point, prelude::FluentBuilder as _, px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_acp_store::ItemContent;

use super::choice_row::{choice_row, key_badge, reply_pill, tick};
use super::{InboxCard, form, question, reply_placeholder};
use crate::surface::now::model::InboxItem;
use crate::surface::now::thread_rows::open_in_agent;
use sage_gpui_chat::agent::{Summary, choice_replaces_text, render_question_url_row};
use sage_gpui_chat::requests::{ChoiceMark, confirm_badge};
use sage_gpui_core::theme::{SagePalette, harness_mark, ui_px};
use sage_gpui_core::ui::Labeled as _;
use sage_gpui_core::ui::{tinted_icon, words};

const TEXT_ARRIVES: Duration = Duration::from_millis(300);
const END_MARGIN: Pixels = px(76.0);

impl InboxCard {
    fn headline(&self) -> SharedString {
        self.item.headline().into()
    }

    fn render_header(
        &self,
        palette: &SagePalette,
        _cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let thread = self.item.thread();
        let device = &thread.host_name;
        h_flex()
            .gap(px(9.0))
            .items_center()
            .text_size(ui_px(12.5))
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
                    .flex_shrink_0()
                    .max_w(px(200.0))
                    .gap(px(6.0))
                    .items_center()
                    .text_size(ui_px(12.0))
                    .text_color(palette.text_muted)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(format!("{} · {device}", thread.project)),
                    )
                    .children(
                        self.item
                            .mark()
                            .map(|mark| harness_mark(&mark, 12.0, palette)),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .flex_shrink_0()
                    .justify_end()
                    .child(open_in_agent("now-card-open", &self.state, thread, palette)),
            )
    }

    fn render_details(&self, palette: &SagePalette, cx: &Context<Self>) -> Option<AnyElement> {
        let InboxItem::Request { request, .. } = &self.item else {
            return None;
        };
        let ItemContent::PermissionRequest {
            summary,
            category,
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
        Some(
            v_flex()
                .gap(px(10.0))
                .text_size(ui_px(13.0))
                .line_height(ui_px(19.0))
                .text_color(palette.text_secondary)
                .children(
                    reason
                        .filter(|reason| !reason.is_empty())
                        .map(|reason| div().whitespace_normal().child(reason.to_owned())),
                )
                .when(show_summary, |details| {
                    let summary = Summary {
                        slot_tag: "now",
                        item_id: self.item.key(),
                        text: summary.as_str(),
                        category: *category,
                        is_plan_approval: *is_plan_approval,
                        opened_height: None,
                    };
                    details.child(self.summary.render(&summary, cx.entity_id(), palette))
                })
                .into_any_element(),
        )
    }

    fn render_form(&self, palette: &SagePalette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let form = form(&self.item);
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
                        column.child(words(13.0, palette.text_primary, {
                            let asked = question.question.as_str().trim();
                            let header = question.header.as_str().trim();
                            if asked.is_empty() { header } else { asked }.to_owned()
                        }))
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
                        let unsent = choice_replaces_text(question, &self.picked);
                        let selector = format!("now-text-{id}");
                        reply_pill(palette)
                            .debug_selector(|| selector)
                            .when(unsent, |pill| pill.opacity(0.5))
                            .child(div().flex_1().min_w_0().child(if question.secret {
                                field.mask_toggle()
                            } else {
                                field
                            }))
                    }))
            }))
    }

    fn render_choices(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let suggests_first = !matches!(&self.item, InboxItem::Request { card, .. } if !card.suggests_first)
            || !self.answers_by_number();
        let numbered = self.answers_by_number() && self.shows_numbers;
        v_flex()
            .id("now-choices")
            .max_h(px(320.0))
            .overflow_y_scroll()
            .gap(px(6.0))
            .children(self.offered().enumerate().map(|(index, choice)| {
                let primary = index == 0 && suggests_first;
                let mark = ChoiceMark::of(index, self.selected, self.chosen);
                let badge = match mark {
                    ChoiceMark::Picked => Some(tick(if primary {
                        palette.text_inverse
                    } else {
                        palette.accent_text
                    })),
                    ChoiceMark::Selected => Some(
                        confirm_badge()
                            .text_color(if primary {
                                palette.text_inverse
                            } else {
                                palette.text_secondary
                            })
                            .into_any_element(),
                    ),
                    ChoiceMark::Number => {
                        (numbered && index < 9).then(|| key_badge(index + 1, primary, palette))
                    }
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
                .when(mark == ChoiceMark::Selected, |row| {
                    row.border_color(palette.accent)
                })
                .children(badge)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(index, false, cx)))
            }))
    }

    fn scroll_to_end(&self) -> impl IntoElement + use<> {
        let (page, show_end) = (self.page_scroll.clone(), self.show_end.clone());
        canvas(
            move |choices, window, cx| {
                let hidden = choices.bottom() + END_MARGIN - page.bounds().bottom();
                if show_end.take() && hidden > px(0.0) {
                    page.set_offset(page.offset() - point(px(0.0), hidden));
                    window.defer(cx, |window, _| window.refresh());
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn render_reply_note(&self, palette: &SagePalette, cx: &Context<Self>) -> Option<Div> {
        let (thread, state) = (self.item.thread(), self.state.read(cx));
        let note = state.reply_note(&thread.id, &thread.opens, self.reply_goes_to())?;
        let note = words(12.0, palette.text_muted, note).mt(px(6.0)).truncate();
        Some(note.debug_selector(|| "now-reply-note".to_owned()))
    }

    fn render_reply(&self, palette: &SagePalette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let hover = palette.fill_active;
        let name = reply_placeholder(self.state.read(cx), &self.item, self.reply_goes_to());
        reply_pill(palette)
            .debug_selector(|| "now-reply".to_owned())
            .mt(px(10.0))
            .pr(px(4.0))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.reply)
                        .aria_label(name)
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
                    .child(tinted_icon(IconName::ArrowUp, 13.0, palette.text_secondary)),
            )
    }
}

impl Render for InboxCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let hover = palette.text_primary;
        let content = v_flex()
            .child(self.render_header(&palette, cx))
            .child(
                words(20.0, palette.text_primary, self.headline())
                    .mt(px(10.0))
                    .whitespace_normal()
                    .line_height(ui_px(28.0))
                    .font_medium(),
            )
            .children(
                self.render_details(&palette, cx)
                    .map(|details| div().mt(px(6.0)).child(details)),
            )
            .when(!self.answers_by_number(), |card| {
                card.child(div().mt(px(14.0)).child(self.render_form(&palette, cx)))
            })
            .child(
                div()
                    .relative()
                    .mt(px(14.0))
                    .child(self.render_choices(&palette, cx))
                    .child(self.scroll_to_end()),
            )
            .when(self.answers_by_number(), |card| {
                card.child(self.render_reply(&palette, cx))
                    .children(self.render_reply_note(&palette, cx))
            })
            .when(question(&self.item).is_some(), |card| {
                card.child(
                    h_flex().mt(px(10.0)).justify_end().child(
                        words(12.0, palette.text_muted, "Dismiss question")
                            .id("now-dismiss")
                            .debug_selector(|| "now-dismiss".to_owned())
                            .role(Role::Button)
                            .aria_label("Dismiss question")
                            .tab_index(0)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(hover))
                            .focus_visible(move |s| s.text_color(hover))
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                    ),
                )
            });
        div()
            .id(SharedString::from(format!("now-card-{}", self.item.key())))
            .debug_selector(|| "now-card".to_owned())
            .track_focus(&self.focus)
            .on_hover(cx.listener(|this, hovered, _, _| this.hovered = *hovered))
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
