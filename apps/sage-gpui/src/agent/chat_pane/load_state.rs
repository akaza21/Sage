//! Delayed loading skeleton and load-failure retry card for `ChatPane` (`P2-5`).

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Styled as _, px,
};
use gpui_component::v_flex;

use super::ChatPane;
use crate::loading::{
    DelayedPhase, DelayedStatus, RetryCallback, render_delayed_loading_box, render_load_error_box,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

/// Returns `Some(element)` when `ChatPane` should render a load error or delayed first-load
/// skeleton instead of a loaded transcript or empty draft, else falls back to `render_draft_view`.
pub(super) fn render_unloaded_chat_body(
    pane: &mut ChatPane,
    chat_id: Option<&str>,
    active_pid: Option<&str>,
    draft: &super::draft::DraftViewProps,
    palette: SagePalette,
    cx: &mut Context<ChatPane>,
) -> AnyElement {
    maybe_render_chat_load_state(pane, chat_id, active_pid, palette, cx).unwrap_or_else(|| {
        super::draft::render_draft_view(draft, &pane.state, &pane.composer, &palette, cx)
    })
}

fn maybe_render_chat_load_state(
    pane: &mut ChatPane,
    chat_id: Option<&str>,
    active_pid: Option<&str>,
    palette: SagePalette,
    cx: &mut Context<ChatPane>,
) -> Option<AnyElement> {
    let (load_err, load_started, has_page) = {
        let s = pane.state.read(cx);
        (
            chat_id.and_then(|cid| s.chat_load_errors.get(cid).cloned()),
            chat_id.and_then(|cid| s.chat_load_started_at.get(cid).copied()),
            chat_id.is_some_and(|cid| s.chat_pages.contains_key(cid)),
        )
    };
    let loading = load_err.is_none() && chat_id.is_some() && !has_page;
    if loading {
        if pane.chat_load_delay_task.is_none() {
            pane.chat_load_delay_task = Some(crate::loading::schedule_delayed_repaint(cx, |p| {
                p.chat_load_delay_task.is_some()
            }));
        }
    } else {
        pane.chat_load_delay_task = None;
    }
    let retry_pair = active_pid
        .map(str::to_owned)
        .zip(chat_id.map(str::to_owned));
    let make_retry = |clear_err: bool| -> Option<RetryCallback> {
        retry_pair.clone().map(|(pid, cid)| {
            let st: Entity<WorkbenchState> = pane.state.clone();
            Box::new(move |cx: &mut App| {
                let (p, c) = (pid.clone(), cid.clone());
                st.update(cx, |s, cx| {
                    if clear_err {
                        s.chat_load_errors.remove(&c);
                    }
                    s.reload_chat_page(&p, &c);
                    cx.notify();
                });
            }) as RetryCallback
        })
    };
    if let Some(err) = load_err {
        return Some(wrap_with_composer(
            &pane.composer,
            "chat-load-error",
            true,
            render_load_error_box(
                "chat-err",
                format!("Couldn't load chat: {err}"),
                palette,
                make_retry(true),
            ),
        ));
    }
    if loading {
        let phase =
            load_started.map_or(DelayedPhase::Active, |t| DelayedStatus::phase(t.elapsed()));
        return Some(wrap_with_composer(
            &pane.composer,
            "chat-loading-skeleton",
            phase != DelayedPhase::Hidden,
            render_delayed_loading_box(
                "chat-loading-skeleton",
                4,
                phase,
                palette,
                make_retry(false),
            ),
        ));
    }
    None
}

fn wrap_with_composer(
    composer: &Entity<crate::agent::composer::ComposerView>,
    selector: &'static str,
    attach_selector: bool,
    inner: AnyElement,
) -> AnyElement {
    v_flex()
        .flex_1()
        .min_h_0()
        .size_full()
        .child(
            v_flex()
                .when(attach_selector, |el| {
                    el.debug_selector(move || selector.to_owned())
                })
                .flex_1()
                .min_h_0()
                .w_full()
                .max_w(px(744.0))
                .mx_auto()
                .px(px(24.0))
                .py(px(28.0))
                .child(inner),
        )
        .child(composer.clone())
        .into_any_element()
}
