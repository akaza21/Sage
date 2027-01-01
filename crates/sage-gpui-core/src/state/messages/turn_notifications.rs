use std::collections::HashMap;

use gpui::{AppContext as _, Context};
use sage_acp_protocol::contract::SageChatId;
use sage_domain::project::{AgentRailChat, BootstrapSnapshot};
use sage_ui_model::{RailSessionStatus, project_chat_rail_status};

use super::{MessageAction, ToastMessage};
use crate::shell_shared::tray::TrayController;
use crate::state::WorkbenchState;
use sage_domain::chat::display_chat_title;

impl WorkbenchState {
    pub(in crate::state) fn notify_finished_turns(
        &mut self,
        snapshot: &BootstrapSnapshot,
        cx: &Context<Self>,
    ) {
        self.notify_finished_turns_for_host(self.active_host_id(), snapshot, cx);
    }

    pub(in crate::state) fn notify_finished_turns_for_host(
        &mut self,
        host_id: sage_host_protocol::id::HostId,
        snapshot: &BootstrapSnapshot,
        cx: &Context<Self>,
    ) {
        let known: HashMap<&str, Option<i64>> = if host_id == self.active_host_id() {
            self.all_chat_containers()
                .flat_map(|project| &project.rail_chats)
                .map(|chat| (chat.id.as_str(), chat.finished_at))
                .collect()
        } else {
            self.hosts
                .workspaces
                .get(&host_id)
                .into_iter()
                .flat_map(|ws| ws.projects.iter().chain(&ws.unscoped_chats))
                .flat_map(|project| &project.rail_chats)
                .map(|chat| (chat.id.as_str(), chat.finished_at))
                .collect()
        };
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
        let mut threads: HashMap<String, Vec<String>> = HashMap::new();
        for (project_id, chat) in &finished {
            let row = self.thread_of_chat(&chat.id);
            let thread_id = row.map_or(&chat.id, |row| &row.thread.thread_id);
            let of_project = threads.entry(project_id.clone()).or_default();
            of_project.push(thread_id.clone());
        }
        let runtime = self.runtime.clone();
        cx.spawn(async move |state, cx| {
            let ends = if host_id.is_local() {
                let rails = cx.background_spawn(async move { runtime.load_rail_statuses(chats) });
                rails.await
            } else {
                let mut ends = HashMap::new();
                for (project_id, threads) in threads {
                    let members =
                        runtime.load_thread_members_on_host(host_id, &project_id, threads);
                    ends.extend(members.await.unwrap_or_default().iter().map(|member| {
                        let turn = member.status.latest_turn.as_ref();
                        let chat_id = member.status.chat_id.as_str().to_owned();
                        (chat_id, Some(project_chat_rail_status(turn)))
                    }));
                }
                ends
            };
            let _ = state.update(cx, |state, cx| {
                for (project_id, chat) in finished {
                    let end = ends.get(&chat.id).and_then(|rail| Some((*rail)?.status));
                    state.notify_finished_turn(host_id, project_id, chat, end, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn notify_finished_turn(
        &mut self,
        host_id: sage_host_protocol::id::HostId,
        project_id: String,
        chat: AgentRailChat,
        end: Option<RailSessionStatus>,
        cx: &mut Context<Self>,
    ) {
        let is_away = cx.active_window().is_none();
        if !is_away && host_id == self.active_host_id() && self.chats_on_screen().contains(&chat.id)
        {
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

    pub fn drop_turn_notice(&mut self, chat_id: &str) {
        let is_other = |message: &ToastMessage| !matches!(&message.action, Some(MessageAction::OpenChat { chat_id: id, .. }) if id == chat_id);
        self.message_list.messages.retain(is_other);
        self.toasts.retain(is_other);
    }
}
