//! Delayed loading skeleton and load-failure retry card for `ChatPane` (`P2-5`).

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Styled as _, px,
};
use gpui_component::v_flex;

use super::ChatPane;
use crate::agent::widgets::conversation_column;
use sage_gpui_core::loading::{
    DelayedPhase, RetryCallback, render_delayed_loading_box_with_key, render_load_error_box,
};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;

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
    maybe_render_chat_load_state(pane, chat_id, active_pid, palette, cx)
        .unwrap_or_else(|| super::draft::render_draft_view(draft, &pane.composer, &palette, cx))
}

fn maybe_render_chat_load_state(
    pane: &mut ChatPane,
    chat_id: Option<&str>,
    active_pid: Option<&str>,
    palette: SagePalette,
    cx: &mut Context<ChatPane>,
) -> Option<AnyElement> {
    if pane.state.read(cx).has_pending_visible_chat_loads() {
        pane.state
            .update(cx, |s, cx| s.flush_pending_chat_loads(cx));
    }
    let (load_err, has_page) = {
        let s = pane.state.read(cx);
        (
            chat_id.and_then(|cid| s.chat_load_errors.get(cid).cloned()),
            chat_id.is_some_and(|cid| s.chat_pages.contains_key(cid)),
        )
    };
    let loading = load_err.is_none() && chat_id.is_some() && !has_page;
    let phase = pane
        .chat_load_delay
        .sync(loading, chat_id, cx, |p| &mut p.chat_load_delay);
    let retry_pair = active_pid
        .map(str::to_owned)
        .zip(chat_id.map(str::to_owned));
    let make_retry = || -> Option<RetryCallback> {
        retry_pair.clone().map(|(pid, cid)| {
            let st: Entity<WorkbenchState> = pane.state.clone();
            Box::new(move |cx: &mut App| {
                let (p, c) = (pid.clone(), cid.clone());
                st.update(cx, |s, cx| {
                    s.retry_chat_page(&p, &c, cx);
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
                format!("Could not load chat: {err}"),
                palette,
                make_retry(),
            ),
        ));
    }
    if loading {
        let anim_key = format!("chat-loading-skeleton-{}", pane.slot.tag());
        return Some(wrap_with_composer(
            &pane.composer,
            "chat-loading-skeleton",
            phase != DelayedPhase::Hidden,
            render_delayed_loading_box_with_key(
                "chat-loading-skeleton",
                anim_key,
                4,
                phase,
                palette,
                make_retry(),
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
            conversation_column()
                .flex()
                .flex_col()
                .when(attach_selector, |el| {
                    el.debug_selector(move || selector.to_owned())
                })
                .flex_1()
                .min_h_0()
                .py(px(28.0))
                .child(inner),
        )
        .child(composer.clone())
        .into_any_element()
}
