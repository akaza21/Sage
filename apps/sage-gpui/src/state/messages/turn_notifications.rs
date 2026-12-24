use std::collections::HashMap;

use gpui::Context;
use sage_domain::project::BootstrapSnapshot;

use super::{MessageAction, ToastMessage};
use crate::shell::display_chat_title;
use crate::shell::tray::TrayController;
use crate::state::WorkbenchState;

impl WorkbenchState {
    pub(in crate::state) fn notify_finished_turns(
        &mut self,
        snapshot: &BootstrapSnapshot,
        cx: &mut Context<Self>,
    ) {
        let is_away = cx.active_window().is_none();
        let on_screen = if is_away {
            Vec::new()
        } else {
            self.chats_on_screen()
        };
        let known: HashMap<&str, Option<i64>> = self
            .all_chat_containers()
            .flat_map(|project| &project.rail_chats)
            .map(|chat| (chat.id.as_str(), chat.finished_at))
            .collect();
        let projects = snapshot.projects.iter().chain(&snapshot.unscoped_chats);
        let finished: Vec<_> = projects
            .flat_map(|project| project.rail_chats.iter().map(|chat| (&project.id, chat)))
            .filter(|(_, chat)| {
                let before = known.get(chat.id.as_str());
                before.is_some_and(|before| chat.finished_at > *before)
                    && !on_screen.contains(&chat.id)
            })
            .collect();
        for (project_id, chat) in finished {
            let notice = format!(
                "Agent finished a turn in {}",
                display_chat_title(&chat.title)
            );
            if is_away && let Some(tray) = cx.try_global::<TrayController>() {
                tray.0.notify(&notice);
            }
            self.drop_turn_notice(&chat.id);
            let id = self.add_message(notice, false, false);
            let (project_id, chat_id) = (project_id.clone(), chat.id.clone());
            self.async_refresh.notified_chat = Some((project_id.clone(), chat_id.clone()));
            let open = MessageAction::OpenChat {
                project_id,
                chat_id,
            };
            self.set_message_action(id, open);
        }
    }

    pub fn open_notified_chat(&mut self, cx: &mut Context<Self>) {
        if let Some((project_id, chat_id)) = self.async_refresh.notified_chat.take() {
            self.open_chat_in_agent(&project_id, chat_id, cx);
        }
    }

    pub(crate) fn drop_turn_notice(&mut self, chat_id: &str) {
        let is_other = |message: &ToastMessage| !matches!(&message.action, Some(MessageAction::OpenChat { chat_id: id, .. }) if id == chat_id);
        self.message_list.messages.retain(is_other);
        self.toasts.retain(is_other);
    }
}
