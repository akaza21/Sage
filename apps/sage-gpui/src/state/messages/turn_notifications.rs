use std::collections::HashMap;

use gpui::{AppContext as _, Context};
use sage_acp_protocol::contract::SageChatId;
use sage_domain::project::{AgentRailChat, BootstrapSnapshot};
use sage_ui_model::RailSessionStatus;

use super::{MessageAction, ToastMessage};
use crate::shell::display_chat_title;
use crate::shell::tray::TrayController;
use crate::state::WorkbenchState;

impl WorkbenchState {
    pub(in crate::state) fn notify_finished_turns(
        &mut self,
        snapshot: &BootstrapSnapshot,
        cx: &Context<Self>,
    ) {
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
            })
            .map(|(project_id, chat)| (project_id.clone(), chat.clone()))
            .collect();
        if finished.is_empty() {
            return;
        }
        let chats: Vec<_> = finished
            .iter()
            .filter_map(|(project_id, chat)| {
                Some((project_id.clone(), vec![SageChatId::parse(&chat.id).ok()?]))
            })
            .collect();
        let runtime = self.runtime.clone();
        cx.spawn(async move |state, cx| {
            let ends = cx
                .background_spawn(async move { runtime.load_rail_statuses(chats) })
                .await;
            let _ = state.update(cx, |state, cx| {
                for (project_id, chat) in finished {
                    let end = ends.get(&chat.id).map(|rail| rail.status);
                    state.notify_finished_turn(project_id, chat, end, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn notify_finished_turn(
        &mut self,
        project_id: String,
        chat: AgentRailChat,
        end: Option<RailSessionStatus>,
        cx: &mut Context<Self>,
    ) {
        let is_away = cx.active_window().is_none();
        if !is_away && self.chats_on_screen().contains(&chat.id) {
            return;
        }
        let title = display_chat_title(&chat.title);
        let notice = match end {
            Some(RailSessionStatus::Failed) => format!("The turn in {title} failed"),
            Some(RailSessionStatus::Interrupted | RailSessionStatus::Idle) => {
                format!("The turn in {title} was stopped")
            }
            _ => format!("Agent finished a turn in {title}"),
        };
        if is_away && let Some(tray) = cx.try_global::<TrayController>() {
            tray.0.notify(&notice);
        }
        self.drop_turn_notice(&chat.id);
        let failed = end == Some(RailSessionStatus::Failed);
        let id = self.add_message(notice, failed, false);
        self.async_refresh.notified_chat = Some((project_id.clone(), chat.id.clone()));
        let open = MessageAction::OpenChat {
            project_id,
            chat_id: chat.id,
        };
        self.set_message_action(id, open);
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
