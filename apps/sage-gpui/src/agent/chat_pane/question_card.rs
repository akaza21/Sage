//! Interactive docked Question Card for `UserInputRequest` (`AskUserQuestion` and MCP elicitations),
//! supporting per-question text inputs, secret masking, `initial_text`, clickable URL elicitations,
//! and Enter-to-submit `PermissionDecision::Answer(UserInputAnswers)`.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::user_input::UserInputRequest;
use sage_acp_protocol::permissions::PermissionDecision;

use super::ChatPane;
pub use super::approval::build_user_input_answers;
use super::approval::{PermissionTarget, pending_question_for_chat, resolve_permission};
use crate::agent::resolve_slot_chat_id;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

impl ChatPane {
    pub(super) fn submit_pending_question_answer(
        &mut self,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let pending = {
            let s = self.state.read(cx);
            let chat_id = resolve_slot_chat_id(s, self.slot);
            pending_question_for_chat(s, chat_id.as_deref())
        };
        let Some((req, target)) = pending else {
            return false;
        };
        let pane = cx.entity();
        submit_question_answers(&self.state, &pane, &req, &target, win, cx);
        true
    }

    pub(super) fn sync_question_inputs(
        &mut self,
        chat_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.question_inputs.clear();
        self.question_input_subs.clear();
        let Some((req, _)) = pending_question_for_chat(self.state.read(cx), chat_id) else {
            return;
        };
        for q in req.questions.as_slice() {
            if !(q.options.is_none() || q.allows_other || q.secret) {
                continue;
            }
            let placeholder = if q.options.is_some() {
                "Other answer…"
            } else {
                "Type your answer…"
            };
            let secret = q.secret;
            let initial = q.initial_text.as_ref().map(|t| t.as_str().to_owned());
            let inp = cx.new(|cx| {
                let mut st = InputState::new(window, cx).placeholder(placeholder);
                if secret {
                    st.set_masked(true, window, cx);
                }
                if let Some(init) = initial {
                    st.set_value(init, window, cx);
                }
                st
            });
            let sub = cx.subscribe_in(&inp, window, |this, _, ev: &InputEvent, win, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_pending_question_answer(win, cx);
                }
            });
            self.question_inputs.insert(q.id.as_str().to_owned(), inp);
            self.question_input_subs.push(sub);
        }
    }
}

/// Collects per-question choices and text inputs, opens any validated elicitation URL, and submits
/// `PermissionDecision::Answer(UserInputAnswers)`. Shared by Submit button click and `Enter`.
pub(super) fn submit_question_answers(
    state: &Entity<WorkbenchState>,
    pane: &Entity<ChatPane>,
    req: &UserInputRequest,
    target: &PermissionTarget,
    win: &mut Window,
    cx: &mut App,
) {
    let (choices, texts, inputs_to_clear) = {
        let p = pane.read(cx);
        let texts: HashMap<String, String> = p
            .question_inputs
            .iter()
            .map(|(k, inp)| (k.clone(), inp.read(cx).value().to_string()))
            .collect();
        let inputs: Vec<_> = p.question_inputs.values().cloned().collect();
        (p.question_choices.clone(), texts, inputs)
    };
    match build_user_input_answers(req, &choices, &texts) {
        Ok(answers) => {
            if let Some(url) = &req.url {
                cx.open_url(url.url.as_str());
            }
            if resolve_permission(state, target, PermissionDecision::Answer(answers), cx) {
                for inp in inputs_to_clear {
                    inp.update(cx, |i, cx| i.set_value("", win, cx));
                }
            }
        }
        Err(msg) => {
            state.update(cx, |s, cx| {
                s.push_toast(msg, true);
                cx.notify();
            });
        }
    }
}

pub(super) fn render_docked_question_card(
    pane_ref: &ChatPane,
    item_id: &str,
    heading: String,
    req: &UserInputRequest,
    target: PermissionTarget,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    let wb = &pane_ref.state;
    let hover_bg = palette.row_hover;

    let mut body = v_flex()
        .id(SharedString::from(format!("q-body-{slot_tag}-{item_id}")))
        .max_h(px(360.0))
        .overflow_y_scrollbar()
        .gap(px(10.0));
    if let Some(url) = &req.url {
        let url_open = url.url.as_str().to_owned();
        body = body.child(
            h_flex()
                .id(SharedString::from(format!("q-url-{slot_tag}-{item_id}")))
                .px(px(10.0))
                .py(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(8.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.hairline)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url_open);
                })
                .child(
                    Icon::new(IconName::Globe)
                        .size(px(13.0))
                        .text_color(palette.accent_text),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(12.0))
                        .text_color(palette.accent_text)
                        .child(format!(
                            "External link ({}): {}",
                            url.host.as_str(),
                            url.url.as_str()
                        )),
                ),
        );
    }

    for (q_idx, q) in req.questions.as_slice().iter().enumerate() {
        let picked = pane_ref
            .question_choices
            .get(q.id.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut q_col = v_flex().gap(px(5.0));
        if !q.header.as_str().trim().is_empty() {
            q_col = q_col.child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_secondary)
                    .child(q.header.as_str().to_owned()),
            );
        }
        if !q.question.as_str().trim().is_empty() {
            q_col = q_col.child(
                div()
                    .whitespace_normal()
                    .text_size(px(12.5))
                    .text_color(palette.text_primary)
                    .child(q.question.as_str().to_owned()),
            );
        }
        if let Some(opts) = &q.options {
            let mut opt_col = v_flex().gap(px(4.0));
            for (o_idx, opt) in opts.as_slice().iter().enumerate() {
                let lbl = opt.label.as_str().to_owned();
                let is_sel = picked.iter().any(|p| p == &lbl);
                let sel_pane = pane.clone();
                let qid = q.id.as_str().to_owned();
                let multi = q.multi_select;
                let pick_lbl = lbl.clone();
                opt_col = opt_col.child(
                    h_flex()
                        .id(SharedString::from(format!(
                            "q-opt-{slot_tag}-{item_id}-{q_idx}-{o_idx}"
                        )))
                        .min_h(px(30.0))
                        .px(px(10.0))
                        .py(px(5.0))
                        .gap(px(8.0))
                        .items_center()
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .when(is_sel, |d| {
                            d.bg(palette.accent_surface)
                                .border_1()
                                .border_color(palette.accent)
                        })
                        .when(!is_sel, |d| d.hover(move |s| s.bg(hover_bg)))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            sel_pane.update(cx, |this, cx| {
                                let entry = this.question_choices.entry(qid.clone()).or_default();
                                if multi {
                                    if let Some(pos) = entry.iter().position(|x| x == &pick_lbl) {
                                        entry.remove(pos);
                                    } else {
                                        entry.push(pick_lbl.clone());
                                    }
                                } else {
                                    entry.clear();
                                    entry.push(pick_lbl.clone());
                                }
                                cx.notify();
                            });
                        })
                        .child(
                            Icon::new(if is_sel {
                                IconName::Check
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(12.0))
                            .text_color(if is_sel {
                                palette.accent_text
                            } else {
                                palette.text_dim
                            }),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(palette.text_primary)
                                        .child(lbl),
                                )
                                .when(!opt.description.as_str().trim().is_empty(), |d| {
                                    d.child(
                                        div()
                                            .whitespace_normal()
                                            .text_size(px(11.0))
                                            .text_color(palette.text_muted)
                                            .child(opt.description.as_str().to_owned()),
                                    )
                                }),
                        ),
                );
            }
            q_col = q_col.child(opt_col);
        }
        if let Some(q_inp) = pane_ref.question_inputs.get(q.id.as_str()) {
            let input_el = if q.secret {
                Input::new(q_inp)
                    .appearance(false)
                    .bordered(false)
                    .mask_toggle()
                    .xsmall()
            } else {
                Input::new(q_inp).appearance(false).bordered(false).xsmall()
            };
            q_col = q_col.child(
                h_flex()
                    .px(px(10.0))
                    .h(px(34.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(palette.card)
                    .border_1()
                    .border_color(palette.hairline)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().flex_1().min_w_0().child(input_el)),
            );
        }
        body = body.child(q_col);
    }

    let (deny_st, deny_tgt) = (wb.clone(), target.clone());
    let (ans_st, ans_tgt, ans_pane, ans_req) = (wb.clone(), target, pane.clone(), req.clone());
    let has_text_input = req
        .questions
        .as_slice()
        .iter()
        .any(|q| q.options.is_none() || q.allows_other || q.secret);
    let submit_label = if req.url.is_some() && req.questions.as_slice().is_empty() {
        "Open link"
    } else if has_text_input {
        "Submit answer ↵"
    } else {
        "Submit answer"
    };

    v_flex()
        .id(SharedString::from(format!("question-{slot_tag}-{item_id}")))
        .w_full()
        .max_w(px(768.0))
        .mx_auto()
        .px(px(20.0))
        .pb(px(4.0))
        .child(
            v_flex()
                .p(px(14.0))
                .gap(px(10.0))
                .rounded(px(16.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .shadow_md()
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            Icon::new(AssetIcon::MessageSquare)
                                .size(px(15.0))
                                .text_color(palette.accent_text),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(heading),
                        ),
                )
                .child(body)
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(8.0))
                        .pt(px(2.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("q-deny-{slot_tag}-{item_id}")))
                                .h(px(28.0))
                                .px(px(12.0))
                                .rounded(px(8.0))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .text_color(palette.text_secondary)
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    resolve_permission(
                                        &deny_st,
                                        &deny_tgt,
                                        PermissionDecision::DENY,
                                        cx,
                                    );
                                })
                                .child("Dismiss"),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("q-submit-{slot_tag}-{item_id}")))
                                .h(px(28.0))
                                .px(px(14.0))
                                .rounded(px(8.0))
                                .bg(palette.accent)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_inverse)
                                .on_click(move |_, win, cx| {
                                    cx.stop_propagation();
                                    submit_question_answers(
                                        &ans_st, &ans_pane, &ans_req, &ans_tgt, win, cx,
                                    );
                                })
                                .child(submit_label),
                        ),
                ),
        )
        .into_any_element()
}
