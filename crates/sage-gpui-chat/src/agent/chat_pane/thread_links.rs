//! Links under the last reply between a thread's main chat and its side threads.

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px, transparent_black,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, Labeled as _};

pub(super) fn render_thread_links(
    chat_id: &str,
    entity: &Entity<WorkbenchState>,
    state: &WorkbenchState,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let row = state.thread_of_chat(chat_id)?;
    let link = |icon: Icon, chat_id: &str, title: String| {
        let host_id = row.host_id_for_chat(chat_id);
        let project_id = row.project_id_for_chat(chat_id);
        thread_link(
            icon,
            host_id,
            project_id,
            chat_id,
            title.into(),
            entity,
            palette,
        )
    };
    let main_chat_id = row.thread.thread_id.as_str();
    let returns_there = state
        .return_thread
        .as_ref()
        .is_some_and(|back| back.target_chat_id == chat_id && back.chat_id == main_chat_id);
    let links: Vec<_> = if returns_there {
        return None;
    } else if chat_id != main_chat_id {
        let back = format!("Back to {}", state.shown_chat_title(main_chat_id));
        vec![link(Icon::new(IconName::Undo2), main_chat_id, back)]
    } else if state.sidebar_open() {
        return None;
    } else {
        let side_chats = row.side_chats.iter().map(|side| {
            let title = state.shown_chat_title(&side.chat_id);
            link(Icon::new(AssetIcon::CornerDownRight), &side.chat_id, title)
        });
        side_chats.collect()
    };
    (!links.is_empty()).then(|| {
        h_flex()
            .flex_wrap()
            .gap_x(px(6.0))
            .children(links)
            .into_any_element()
    })
}

fn thread_link(
    icon: Icon,
    host_id: sage_host_protocol::id::HostId,
    project_id: &str,
    chat_id: &str,
    title: SharedString,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let selector = format!("thread-link-{chat_id}");
    let (hover, focus) = (palette.row_hover, palette.accent);
    let (state, project_id, chat_id) = (state.clone(), project_id.to_owned(), chat_id.to_owned());
    h_flex()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .h(px(32.0))
        .max_w_full()
        .px(px(6.0))
        .gap(px(7.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .tab_index(0)
        .show_when_reached()
        .hover(move |link| link.bg(hover))
        .focus_visible(move |link| link.border_color(focus))
        .text_size(ui_px(13.0))
        .font_medium()
        .text_color(palette.accent_text)
        .labeled(title.clone())
        .on_click(move |_, _, cx| {
            state.update(cx, |state, cx| {
                state.open_chat_of_host(host_id, &project_id, chat_id.clone(), cx);
            });
        })
        .child(icon.size(px(13.0)).flex_shrink_0())
        .child(div().min_w_0().truncate().child(title))
        .into_any_element()
}
