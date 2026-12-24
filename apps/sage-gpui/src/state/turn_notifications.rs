use std::collections::HashMap;

use gpui::Context;
use sage_domain::project::BootstrapSnapshot;

use super::WorkbenchState;
use super::messages::MessageAction;
use crate::shell::tray::TrayController;

impl WorkbenchState {
    pub(super) fn notify_finished_turns(
        &mut self,
        snapshot: &BootstrapSnapshot,
        cx: &mut Context<Self>,
    ) {
        let is_away = cx.active_window().is_none();
        let on_screen = if is_away {
            Vec::new()
        } else {
            self.shown_chat_ids()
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
            let notice = format!("Agent finished a turn in {}", chat.title);
            if is_away && let Some(tray) = cx.try_global::<TrayController>() {
                tray.0.notify(&notice);
            }
            let id = self.add_message(notice, false, false);
            let open = MessageAction::OpenChat {
                project_id: project_id.clone(),
                chat_id: chat.id.clone(),
            };
            self.set_message_action(id, open.clone());
            self.async_refresh.notified_chat = Some((id, open));
        }
    }

    pub fn open_notified_chat(&mut self, cx: &mut Context<Self>) {
        if let Some((id, open)) = self.async_refresh.notified_chat.take() {
            self.run_message_action(id, &open, cx);
        }
    }
}
