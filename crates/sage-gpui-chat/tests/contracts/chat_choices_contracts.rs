//! Which agent, model and access a chat uses, and what happens to messages that wait in it.

use std::collections::HashMap;

use gpui::{AppContext as _, Entity, TestAppContext};
use sage_acp_protocol::access_mode::SessionAccessMode::{
    self, AcceptEdits, Ask, Auto, FullAccess, Plan, ReadOnly, WorkspaceWrite,
};
use sage_acp_protocol::contract::{
    BoundedVec, ClientIntentId, EntityRevision, ProjectionRevision, RequiredText, RuntimeEpoch,
    SafeText, SageAgentSessionId, SageChatId, SageProjectId,
};
use sage_acp_protocol::intent::user_input::{UserInputOption, UserInputQuestion, UserInputRequest};
use sage_acp_protocol::intent::{BindingId, PermissionOptionKind};
use sage_acp_protocol::lifecycle::{Residency, SessionState};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_config::{ConfigId, ConfigMutation, ConfigValue};
use sage_acp_store::{
    PENDING_CAPABILITIES_JSON, SessionProjection, StartSessionCommand,
    record_session_config_choice, start_session,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_gpui_chat::agent::{build_approval_options, build_user_input_answers};
use sage_gpui_core::runtime::{BackendEvent, BackendRuntime, SessionReusePlan, plan_session_reuse};
use sage_gpui_core::state::selection_access::repeated_access_mode;
use sage_gpui_core::state::{
    NEW_THREAD_KEY, PendingSendSnapshot, UnsentPrompt, WorkbenchState,
    resolve_default_agent_harness, resolve_harness_access_mode, resolve_harness_id_for_binding,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::NewChatDefaults;

use crate::project_with_chat::ProjectWithChat;

fn agents(runtime: &BackendRuntime) -> Vec<HarnessDefinition> {
    let mut agents = runtime.harness_definitions();
    for agent in &mut agents {
        agent.install_state = "available".into();
        if let Some(binding) = &agent.binding_id {
            agent.access_modes = sage_acp_core::admitted_modes(binding, true, Ok(()));
        }
    }
    agents
}

fn workbench(runtime: &BackendRuntime, cx: &mut TestAppContext) -> Entity<WorkbenchState> {
    let mut state = WorkbenchState::new(runtime.clone());
    state.harnesses = agents(runtime);
    cx.new(|_| state)
}

fn start_with(
    runtime: &BackendRuntime,
    project: &str,
    chat: &str,
    binding: &str,
) -> SageAgentSessionId {
    let page = runtime.load_chat_page(project, chat).unwrap();
    let command = StartSessionCommand {
        project_id: page.project_id,
        chat_id: page.chat_id,
        expected_projection_revision: page.projection_revision,
        client_intent_id: ClientIntentId::new(),
        binding_id: BindingId::new("bindingId", binding).unwrap(),
        binding_digest: "a".repeat(64),
        harness_version: None,
        model_id: None,
        now_millis: 100,
    };
    let mut connection = runtime.engine().database().write_connection().unwrap();
    start_session(&mut connection, command).unwrap().session_id
}

fn access_of_the_agent(
    runtime: &BackendRuntime,
    project: &str,
    chat: &str,
) -> Option<SessionAccessMode> {
    let owner = RuntimeOwner {
        project_id: SageProjectId::parse(project).unwrap(),
        chat_id: SageChatId::parse(chat).unwrap(),
        session_id: SageAgentSessionId::parse("session").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    runtime
        .resolve_harness_turn_access(&owner)
        .map(|(mode, _)| mode)
}

#[gpui::test]
fn lowered_access_reaches_the_agent_of_that_chat_at_once(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let other_repo = at.folder.join("other");
    std::fs::create_dir(&other_repo).unwrap();
    let other = at.runtime.create_project(&other_repo).unwrap();
    let other = other.project.unwrap().id;
    let beside = at.runtime.create_chat(&other).unwrap();
    let state = workbench(&at.runtime, cx);
    state.update(cx, |s, cx| {
        s.select_chat_in_project(&at.project.id, at.chat.clone(), cx);
        for chat in [&at.chat, &beside] {
            s.select_harness_for_chat(chat, "codex".into(), cx);
            s.select_access_mode_for_chat(chat, Some(FullAccess), cx);
        }
        s.select_access_mode_for_chat(&beside, Some(ReadOnly), cx);
        assert_eq!(s.effective_access_mode_for(&at.chat, false), FullAccess);
        assert_eq!(s.strict_project_id_for_chat("unknown"), None);
    });
    let access = |project, chat| access_of_the_agent(&at.runtime, project, chat);
    assert_eq!(access(&other, &beside), Some(ReadOnly));
    assert_eq!(access(&at.project.id, &beside), None);
    assert_eq!(access(&at.project.id, &at.chat), Some(FullAccess));
}

#[test]
fn the_last_access_click_wins_when_saves_finish_out_of_order() {
    let at = ProjectWithChat::new();
    let (project, binding) = (&at.project.id, Some("codex-app-server"));
    let clicks = [ReadOnly, FullAccess, ReadOnly].map(|mode| {
        let click = at
            .runtime
            .begin_access_mode_update(project, &at.chat, binding, mode);
        (mode, click)
    });
    let saved = clicks.into_iter().rev().map(|(mode, click)| {
        let saving = at
            .runtime
            .persist_chat_access_mode_if_current(project, &at.chat, binding, mode, click);
        saving.unwrap()
    });
    assert_eq!(saved.collect::<Vec<_>>(), [true, false, false]);
    let live = access_of_the_agent(&at.runtime, project, &at.chat);
    let kept = at.runtime.settings().chat_draft_access(&at.chat).unwrap();
    assert_eq!(live, Some(ReadOnly));
    assert_eq!(kept.map(|kept| kept.mode), Some(ReadOnly));
}

#[gpui::test]
fn a_chat_comes_back_with_its_choices_and_asks_when_access_was_forgotten(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let (rt, pid) = (&at.runtime, &at.project.id);
    let [(used, session), (fork, _)] = [(); 2].map(|()| {
        let chat = rt.create_chat(pid).unwrap();
        let session = start_with(rt, pid, &chat, "claude-code-sdk");
        let connection = rt.engine().database().write_connection().unwrap();
        for (id, value) in [("model", "changed"), ("effort", "high")] {
            let choice = ConfigMutation::Option {
                config_id: ConfigId::new("configId", id).unwrap(),
                value: ConfigValue::Select {
                    value: ConfigId::new("value", value).unwrap(),
                },
            };
            record_session_config_choice(&connection, &session, &choice, 100).unwrap();
        }
        (chat, session.as_str().to_owned())
    });
    let comes_back = |chat: &String, mode, cx: &mut TestAppContext| {
        let state = workbench(rt, cx);
        for page_loaded in [false, true] {
            state.update(cx, |s, cx| {
                s.harnesses.retain(|agent| agent.id == "claude-code");
                s.harnesses[0].install_state = "unavailable".into();
                s.active_chat_id = None;
                s.chat_selections.clear();
                s.select_chat(chat.clone(), cx);
                assert!(s.queue_prompt(chat, "next".into(), cx));
                let sent = s.queued_prompts_for(chat).last().unwrap();
                assert_eq!(s.effective_access_mode_for(chat, false), sent.access_mode);
                assert_eq!(sent.access_mode, mode, "page loaded {page_loaded}");
                assert_eq!(sent.model_id.as_deref(), Some("changed"));
                assert_eq!(sent.effort.as_deref(), Some("high"));
                s.flush_pending_chat_loads(cx);
            });
            cx.run_until_parked();
        }
        state.update(cx, |s, cx| {
            s.select_model_for_chat(chat, ModelOption::AGENTS_OWN.into(), cx);
            let shown = s.selection_for_chat(chat).model_id;
            assert_eq!(shown.as_deref(), Some("changed"), "its default is unknown");
        });
    };
    let write = |sql: String| {
        let connection = rt.engine().database().write_connection().unwrap();
        connection.execute_batch(&sql).unwrap();
    };
    let digest = "a".repeat(64);
    write(format!(
        "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at,exit_kind)
           VALUES('{pid}','{used}','{session}',1,'exited','{digest}',100,100,'expected');
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
           VALUES('turn-used','{pid}','{used}','{session}',1,0,'intent-used','completed','correlated',1,100,100,100);"
    ));
    comes_back(&fork, Auto, cx);
    write(format!(
        "INSERT INTO chat_lineage(child_project_id,child_chat_id,parent_project_id,parent_chat_id,source_session_id,source_turn_id,relation,created_at)
           VALUES('{pid}','{fork}','{pid}','{used}','{session}','turn-used','nativeFork',100);"
    ));
    comes_back(&fork, Ask, cx);
    comes_back(&used, Ask, cx);
    write(format!(
        "DELETE FROM chat_session_heads WHERE session_id='{session}';
         UPDATE agent_sessions SET state='closing' WHERE id='{session}';
         UPDATE agent_sessions SET state='failed',terminal_at=updated_at WHERE id='{session}';"
    ));
    comes_back(&used, Ask, cx);
    let settings = rt.settings();
    settings.set_chat_access(&session, Auto, 300).unwrap();
    comes_back(&used, Auto, cx);
    rt.set_chat_access_mode(pid, &used, None, Plan).unwrap();
    comes_back(&used, Plan, cx);
}

#[test]
fn an_agent_never_gets_more_access_than_was_chosen() {
    for (binding, chosen, is_plan, given) in [
        ("claude-code-sdk", None, false, Auto),
        ("claude-code-sdk", Some(ReadOnly), false, Plan),
        ("claude-code-sdk", Some(WorkspaceWrite), false, AcceptEdits),
        ("claude-code-sdk", Some(Auto), true, Plan),
        ("antigravity-acp", Some(ReadOnly), false, Plan),
        ("antigravity-acp", Some(Ask), false, Ask),
        ("codex-app-server", None, false, ReadOnly),
        ("codex-app-server", Some(Ask), false, Ask),
        ("codex-app-server", Some(WorkspaceWrite), true, ReadOnly),
    ] {
        let modes = sage_acp_core::admitted_modes(binding, true, Ok(()));
        assert_eq!(
            resolve_harness_access_mode(&modes, chosen, is_plan),
            given,
            "{binding} {chosen:?} plan {is_plan}"
        );
    }
    for (binding, ran_as, now, repeated) in [
        ("codex-app-server", Plan, WorkspaceWrite, Plan),
        ("codex-app-server", Ask, FullAccess, Ask),
        ("codex-app-server", FullAccess, ReadOnly, ReadOnly),
        ("claude-code-sdk", ReadOnly, Auto, Plan),
        ("claude-code-sdk", Auto, Auto, Auto),
        ("pi-rpc", Plan, FullAccess, ReadOnly),
        ("pi-rpc", WorkspaceWrite, AcceptEdits, Ask),
    ] {
        let modes = sage_acp_core::admitted_modes(binding, true, Ok(()));
        assert_eq!(
            repeated_access_mode(binding, &modes, ran_as, now),
            repeated,
            "a retry of {ran_as:?} in {now:?} for {binding}"
        );
    }
}

#[gpui::test]
fn another_agent_lowers_access_it_lacks_and_says_so(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let chat = at.chat.as_str();
    let state = workbench(&at.runtime, cx);
    state.update(cx, |s, cx| {
        s.harnesses
            .iter_mut()
            .find(|agent| agent.id == "pi")
            .unwrap()
            .access_modes
            .retain(|mode| [ReadOnly, Ask].contains(&mode.id));
        s.select_chat(at.chat.clone(), cx);
        s.select_harness_for_chat(chat, "claude-code".into(), cx);
        s.select_access_mode_for_chat(chat, Some(FullAccess), cx);
        s.toasts.clear();
        s.select_harness_for_chat_notifying(chat, "codex".into(), cx);
        assert_eq!(s.effective_access_mode_for(chat, false), FullAccess);
        assert!(s.toasts.is_empty());

        s.select_harness_for_chat_notifying(chat, "pi".into(), cx);
        assert_eq!(s.effective_access_mode_for(chat, false), Ask);
        assert!(s.toasts.iter().any(|toast| toast.message.contains("Pi")));
        s.select_harness_for_chat(chat, "claude-code".into(), cx);
        assert!(s.toasts.is_empty(), "the notice is about Pi");
        assert_eq!(s.effective_access_mode_for(chat, false), FullAccess);

        let notice = s.select_harness_for_chat_with_notice(chat, "pi".into(), cx);
        let notice = notice.unwrap();
        assert!(s.is_access_stepped_down(chat, false, &notice));
        assert!(!s.is_access_stepped_down(chat, true, &notice), "plan mode");
        s.select_access_mode_for_chat(chat, Some(ReadOnly), cx);
        assert!(!s.is_access_stepped_down(chat, false, &notice));
        s.select_harness_for_chat(chat, "claude-code".into(), cx);
        let kept = s.effective_access_mode_for(chat, false);
        assert_eq!(kept, Plan, "the lower choice made on Pi stays");
    });
}

#[gpui::test]
fn a_new_chat_starts_with_the_access_saved_for_its_agent(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let (rt, pid) = (&at.runtime, &at.project.id);
    let [picked, used] = [(); 2].map(|()| rt.create_chat(pid).unwrap());
    start_with(rt, pid, &used, "codex-app-server");
    let settings = rt.settings();
    let defaults = NewChatDefaults {
        harness_id: Some("claude-code".into()),
        ..Default::default()
    };
    settings.set_new_chat_defaults(defaults).unwrap();
    let state = workbench(rt, cx);
    let new_chat = |s: &mut WorkbenchState, cx: &mut gpui::Context<WorkbenchState>| {
        let chat = s.create_chat_in_project(pid, cx).unwrap();
        s.harnesses = agents(rt);
        chat
    };
    let access = |s: &WorkbenchState, chat: &str| s.effective_access_mode_for(chat, false);
    let unlisted = state.update(cx, |s, cx| {
        let before = new_chat(s, cx);
        assert_eq!(access(s, &before), Auto, "nothing is saved");
        s.select_harness_for_chat(&picked, "codex".into(), cx);
        s.select_access_mode_for_chat(&picked, Some(WorkspaceWrite), cx);

        settings.set_new_chat_access("codex", FullAccess).unwrap();
        let chat = new_chat(s, cx);
        s.select_harness_for_chat(&chat, "codex".into(), cx);
        assert_eq!(access(s, &chat), FullAccess);
        s.select_harness_for_chat(&chat, "pi".into(), cx);
        assert_eq!(access(s, &chat), ReadOnly, "Full access was for Codex only");
        let notice = s.select_harness_for_chat_with_notice(&chat, "claude-code".into(), cx);
        assert_eq!((access(s, &chat), notice), (Auto, None), "its own default");
        s.select_harness_for_chat(&chat, "codex".into(), cx);
        assert_eq!(access(s, &chat), FullAccess);
        s.select_access_mode_for_chat(&chat, Some(Ask), cx);
        s.select_harness_for_chat(&chat, "claude-code".into(), cx);
        s.select_harness_for_chat(&chat, "codex".into(), cx);
        assert_eq!(access(s, &chat), Ask, "picked for this chat");

        settings
            .set_new_chat_access("claude-code", FullAccess)
            .unwrap();
        let chat = new_chat(s, cx);
        assert_eq!(access(s, &chat), FullAccess);
        assert_eq!(access(s, &before), Auto, "opened before");
        for (old, kept) in [(&picked, WorkspaceWrite), (&used, ReadOnly)] {
            s.select_chat(old.clone(), cx);
            assert_eq!(access(s, old), kept);
        }
        let open = new_chat(s, cx);
        s.change_new_chat_access("claude-code", Ask, cx).unwrap();
        assert_eq!(access(s, &open), Ask, "nothing written in it yet");
        s.set_composer_draft(&open, "unsent".into(), cx);
        s.change_new_chat_access("claude-code", FullAccess, cx)
            .unwrap();
        assert_eq!(access(s, &open), Ask, "in use");

        s.set_composer_draft(&open, String::new(), cx);
        s.change_new_chat_access("claude-code", Ask, cx).unwrap();
        s.select_harness_for_chat(&open, "codex".into(), cx);
        s.select_access_mode_for_chat(&open, Some(Ask), cx);
        s.select_harness_for_chat(&open, "claude-code".into(), cx);
        s.change_new_chat_access("claude-code", FullAccess, cx)
            .unwrap();
        assert_eq!(access(s, &open), Ask, "picked, though it was the default");
        s.select_harness_for_chat(&open, "codex".into(), cx);
        assert_eq!(access(s, &open), Ask);

        let limited = new_chat(s, cx);
        for agent in &mut s.harnesses {
            agent.access_modes.retain(|mode| mode.id != FullAccess);
        }
        s.select_harness_for_chat(&limited, "pi".into(), cx);
        s.select_harness_for_chat(&limited, "claude-code".into(), cx);
        assert_eq!(access(s, &limited), Auto);
        s.harnesses = agents(rt);
        assert_eq!(access(s, &limited), Auto, "an update does not raise it");

        let unlisted = new_chat(s, cx);
        s.select_harness_for_chat(&unlisted, "codex".into(), cx);
        let mut listed = s.harnesses.iter_mut();
        listed.find(|h| h.id == "pi").unwrap().access_modes.clear();
        s.select_harness_for_chat(&unlisted, "pi".into(), cx);
        assert_eq!(access(s, &unlisted), ReadOnly);
        unlisted
    });
    cx.run_until_parked();
    let reopened = workbench(rt, cx);
    reopened.update(cx, |s, cx| {
        s.select_chat(picked.clone(), cx);
        assert_eq!(access(s, &picked), WorkspaceWrite);
        s.select_chat(unlisted.clone(), cx);
        assert_eq!(access(s, &unlisted), ReadOnly);
        let chat = new_chat(s, cx);
        assert_eq!(access(s, &chat), FullAccess);
    });
}

#[gpui::test]
fn full_access_of_one_agent_stays_with_it_after_a_restart_or_a_move(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let (rt, pid) = (&at.runtime, &at.project.id);
    let settings = rt.settings();
    let defaults = NewChatDefaults {
        harness_id: Some("codex".into()),
        ..Default::default()
    };
    settings.set_new_chat_defaults(defaults).unwrap();
    settings.set_new_chat_access("codex", FullAccess).unwrap();
    let access = |s: &WorkbenchState, chat: &str| s.effective_access_mode_for(chat, false);
    let state = workbench(rt, cx);
    let [unpicked, picked, empty] = state.update(cx, |s, cx| {
        let chats = [(); 2].map(|()| {
            let chat = s.create_chat_in_project(pid, cx).unwrap();
            s.set_composer_draft(&chat, "unsent".into(), cx);
            chat
        });
        s.harnesses = agents(rt);
        s.select_harness_for_chat(NEW_THREAD_KEY, "codex".into(), cx);
        s.set_composer_draft(NEW_THREAD_KEY, "unsent".into(), cx);
        s.select_access_mode_for_chat(&chats[1], Some(FullAccess), cx);
        let empty = s.create_chat_in_project(pid, cx).unwrap();
        s.harnesses = agents(rt);
        for agent in ["pi", "codex"] {
            s.select_harness_for_chat(&empty, agent.into(), cx);
        }
        s.save_unsent_work_now();
        let [unpicked, picked] = chats;
        [unpicked, picked, empty]
    });
    cx.run_until_parked();
    let reopened = workbench(rt, cx);
    reopened.update(cx, |s, cx| {
        for (chat, on_pi) in [
            (unpicked.as_str(), ReadOnly),
            (empty.as_str(), ReadOnly),
            (NEW_THREAD_KEY, ReadOnly),
            (picked.as_str(), FullAccess),
        ] {
            assert_eq!(access(s, chat), FullAccess);
            s.select_harness_for_chat(chat, "pi".into(), cx);
            assert_eq!(access(s, chat), on_pi, "{chat}");
        }

        let leave_chat = |s: &mut WorkbenchState, name: &str| {
            let folder = at.folder.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            rt.create_project(&folder).unwrap();
            s.active_chat_id = None;
            s.reload_bootstrap();
            s.harnesses = agents(rt);
            s.active_chat_key()
        };
        let draft = leave_chat(s, "second");
        s.select_harness_for_chat(&draft, "codex".into(), cx);
        s.attach_active_chat_to_project(pid, cx);
        let moved = s.active_chat_key();
        s.harnesses = agents(rt);
        assert_eq!(access(s, &moved), FullAccess);
        s.select_harness_for_chat(&moved, "pi".into(), cx);
        assert_eq!(access(s, &moved), ReadOnly);

        let mut attach_with_a_file = |s: &mut WorkbenchState, picked| {
            s.create_projectless_new_chat(cx);
            s.harnesses = agents(rt);
            let left = s.active_chat_key();
            if picked {
                s.select_access_mode_for_chat(&left, Some(Ask), cx);
            }
            let private = s.active_project.clone().unwrap().id;
            let its_folder = at.folder.join("profile/chat-workspaces").join(private);
            std::fs::write(its_folder.join("notes.md"), "kept").unwrap();
            s.attach_active_chat_to_project(pid, cx);
            s.harnesses = agents(rt);
            let moved = s.active_chat_key();
            assert_ne!(moved, left);
            s.select_harness_for_chat(&moved, "pi".into(), cx);
            access(s, &moved)
        };
        assert_eq!(attach_with_a_file(s, false), ReadOnly);
        settings.set_new_chat_access("codex", Ask).unwrap();
        settings.set_new_chat_access("pi", FullAccess).unwrap();
        let kept = attach_with_a_file(s, true);
        assert_eq!(kept, Ask, "picked, though it was the default");
    });
}

#[gpui::test]
fn an_agent_that_lists_its_levels_late_starts_with_its_own_default(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let (rt, pid) = (&at.runtime, &at.project.id);
    let state = workbench(rt, cx);
    state.update(cx, |s, cx| {
        let chats = [(); 2].map(|()| s.create_chat_in_project(pid, cx).unwrap());
        let access = |s: &WorkbenchState| {
            (chats.each_ref()).map(|chat| s.effective_access_mode_for(chat, false))
        };
        s.harnesses = agents(rt);
        let mut listed = s.harnesses.iter_mut();
        let claude = listed.find(|h| h.id == "claude-code").unwrap();
        claude.access_modes.clear();
        for chat in &chats {
            s.select_harness_for_chat(chat, "codex".into(), cx);
            s.select_harness_for_chat(chat, "claude-code".into(), cx);
        }
        s.select_access_mode_for_chat(&chats[1], Some(Plan), cx);
        assert_eq!(access(s), [ReadOnly, Plan]);

        s.set_harnesses(agents(rt));
        assert_eq!(access(s), [Auto, Plan], "only a picked level stays");
    });
}

#[gpui::test]
fn full_access_stays_with_its_agent_when_the_chat_could_not_be_created(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let (rt, pid) = (&at.runtime, &at.project.id);
    let settings = rt.settings();
    let defaults = NewChatDefaults {
        harness_id: Some("codex".into()),
        ..Default::default()
    };
    settings.set_new_chat_defaults(defaults).unwrap();
    settings.set_new_chat_access("codex", FullAccess).unwrap();
    let state = workbench(rt, cx);
    state.update(cx, |s, cx| {
        s.choose_new_thread_project(Some(pid), cx);
        rt.remove_project(pid).unwrap();
        let unsent = UnsentPrompt {
            prompt: "an idea".into(),
            plan_mode: false,
            images: Vec::new(),
            snapshot: PendingSendSnapshot {
                raw_draft: "an idea".into(),
                attachments: Vec::new(),
                chips: Vec::new(),
            },
        };
        s.start_thread(unsent, false, cx).unwrap();
    });
    cx.run_until_parked();
    state.update(cx, |s, cx| {
        let access = |s: &WorkbenchState| s.effective_access_mode_for(NEW_THREAD_KEY, false);
        assert_eq!(s.typed_text(NEW_THREAD_KEY), "an idea");
        assert_eq!(access(s), FullAccess);
        s.select_harness_for_chat(NEW_THREAD_KEY, "pi".into(), cx);
        assert_eq!(access(s), ReadOnly);
    });
}

#[gpui::test]
fn a_new_chat_goes_into_the_open_folder_until_it_is_detached(cx: &mut TestAppContext) {
    let folder = TestTempDir::new("sage-new-chat-folder");
    let repo = folder.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let project = runtime.create_project(&repo).unwrap().project.unwrap().id;
    let state = workbench(&runtime, cx);
    state.update(cx, |s, cx| {
        s.window_mode = WorkbenchWindowMode::Editor;
        assert_eq!(s.active_chat_id, None);
        s.create_new_chat(cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Surface);
        assert_eq!(
            s.new_thread_project().map(|p| p.id.clone()),
            Some(project.clone())
        );

        let chat = s.create_chat_in_project(&project, cx).expect("a chat");
        assert_eq!(s.project_id_for_chat(&chat), Some(project));
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);

        s.select_access_mode_for_chat(&chat, Some(ReadOnly), cx);
        assert_eq!(s.selection_for_chat(&chat).access_mode, Some(ReadOnly));

        s.detach_to_projectless_chat(cx);
        assert!(s.is_active_project_private());
    });
}

#[gpui::test]
fn a_folder_without_chats_does_not_take_over_the_access_of_another_chat(cx: &mut TestAppContext) {
    let ProjectWithChat {
        runtime,
        project,
        chat,
        folder,
    } = ProjectWithChat::new();
    let open = |s: &mut WorkbenchState, name: &str| {
        let folder = folder.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        runtime.create_project(&folder).unwrap();
        s.active_chat_id = None;
        s.reload_bootstrap();
    };
    let (full, read_only) = (Some(FullAccess), Some(ReadOnly));
    let state = workbench(&runtime, cx);
    state.update(cx, |s, cx| {
        s.select_access_mode_for_chat(&chat, full, cx);
        assert_eq!(s.selected_access_mode, full);

        open(s, "second");
        let key = s.active_chat_key();
        assert_eq!(s.selection_for_chat(&key).access_mode, None);

        s.select_access_mode_for_chat(&key, full, cx);
        s.composer_drafts.insert(key.clone(), "unsent".into());
        open(s, "third");
        assert_eq!(s.selection_for_chat(&key).access_mode, read_only);
        assert_eq!(s.composer_drafts[&key], "unsent");

        s.select_access_mode_for_chat(&key, full, cx);
        s.attach_active_chat_to_project(&project.id, cx);
        assert_eq!(s.selected_access_mode, full, "chosen for this new chat");

        open(s, "third");
        s.select_access_mode_for_chat(&key, full, cx);
        s.create_chat_in_project(&project.id, cx).unwrap();
        assert_eq!(s.selected_access_mode, read_only, "another project");

        open(s, "third");
        s.select_access_mode_for_chat(&key, read_only, cx);
        let third_id = s.active_project.as_ref().unwrap().id.clone();
        let made = s.create_chat_in_project(&third_id, cx).unwrap();
        assert_eq!(s.selection_for_chat(&made).access_mode, read_only);
    });
}

#[gpui::test]
fn an_empty_new_chat_takes_the_default_agent_until_another_is_picked(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let used = at.runtime.create_chat(&at.project.id).unwrap();
    at.runtime
        .rename_chat(&at.project.id, &used, "Used")
        .unwrap();
    start_with(&at.runtime, &at.project.id, &used, "antigravity-acp");
    let defaults = NewChatDefaults {
        harness_id: Some("codex".into()),
        model_id: Some("gpt-5.3-codex".into()),
        effort: Some("high".into()),
    };
    at.runtime
        .settings()
        .set_new_chat_defaults(defaults)
        .unwrap();
    let state = workbench(&at.runtime, cx);
    state.update(cx, |s, cx| {
        let agent = |s: &WorkbenchState| s.selected_harness_id.clone().unwrap();
        s.select_chat(used.clone(), cx);
        assert_eq!(agent(s), "antigravity");
        s.select_chat(at.chat.clone(), cx);
        assert_eq!(agent(s), "codex");
        assert_eq!(s.selected_model_id.as_deref(), Some("gpt-5.3-codex"));
        assert_eq!(s.selected_effort.as_deref(), Some("high"));
        s.select_harness_for_chat(&at.chat, "antigravity".into(), cx);
        s.select_chat(used.clone(), cx);
        s.select_chat(at.chat.clone(), cx);
        assert_eq!(agent(s), "antigravity");

        s.create_projectless_new_chat(cx);
        let draft = s.active_chat_id.clone().unwrap();
        assert!(s.is_active_project_private());
        assert_eq!(agent(s), "codex");
        s.select_harness_for_chat(&draft, "antigravity".into(), cx);
        s.create_projectless_new_chat(cx);
        assert_eq!(s.active_chat_id.as_ref(), Some(&draft));
        assert_eq!(agent(s), "codex");
        s.select_chat_in_project(&at.project.id, used.clone(), cx);
        s.create_projectless_new_chat(cx);
        assert_eq!(
            s.active_chat_id.as_ref(),
            Some(&draft),
            "no second empty chat"
        );
        s.attach_active_chat_to_project(&at.project.id, cx);
        assert!(!s.is_active_project_private());
        assert_eq!(s.active_chat_id.as_ref(), Some(&draft));
        s.navigate_back(cx);
        assert_eq!(s.active_chat_id.as_ref(), Some(&used));

        s.harnesses
            .retain(|agent| ["codex", "antigravity"].contains(&agent.id.as_str()));
        let default = |off: &[String]| {
            let agent = resolve_default_agent_harness(Some("codex"), &s.harnesses, off);
            agent.map(|agent| agent.id.clone())
        };
        assert_eq!(default(&["codex".into()]).as_deref(), Some("antigravity"));
        assert_eq!(default(&["codex".into(), "antigravity".into()]), None);
    });
}

#[gpui::test]
fn messages_that_wait_or_fail_are_kept_as_they_were_written(cx: &mut TestAppContext) {
    let at = ProjectWithChat::new();
    let chat = &at.chat;
    let state = workbench(&at.runtime, cx);
    state.update(cx, |s, cx| {
        s.select_chat(chat.clone(), cx);
        s.select_harness_for_chat(chat, "codex".into(), cx);
        assert!(s.queue_prompt_with_plan(chat, "first".into(), true, cx));
        assert!(s.queue_prompt(chat, "second".into(), cx));
        s.select_harness_for_chat(chat, "claude-code".into(), cx);
        let [first, second] = s.queued_prompts_for(chat) else {
            panic!("two messages wait");
        };
        assert!(first.plan_mode);
        assert_eq!(first.harness_id.as_deref(), Some("codex"));
        assert_eq!(first.access_mode, Plan);
        let (first, second) = (first.id, second.id);

        s.harnesses.clear();
        assert!(!s.send_queued_now(chat, first, cx));
        s.remove_queued_prompt(chat, second, cx);
        assert!(!s.select_chat_in_project("unknown", "chat".into(), cx));
        assert_eq!(s.active_chat_id.as_ref(), Some(chat));
        let waiting = s.queued_prompts_for(chat).iter();
        assert_eq!(
            waiting.map(|sent| &sent.text).collect::<Vec<_>>(),
            ["first"]
        );

        for prompt in ["one", "two"] {
            let failed = BackendEvent::SendFailed {
                chat_id: chat.clone(),
                prompt: prompt.into(),
                error: "no network".into(),
            };
            s.handle_backend_event(failed, cx);
        }
        assert_eq!(s.restored_drafts[chat], "one\n\ntwo");
    });
}

#[test]
fn a_request_offers_only_what_the_agent_allows_and_takes_every_answer() {
    use PermissionOptionKind::{AllowAlways, AllowOnce};
    let once = PermissionDecision::AllowOnce;
    let always = PermissionDecision::ALLOW_ALWAYS;
    let deny = PermissionDecision::DENY;
    for (offered, shown) in [
        (None, vec![once.clone(), always.clone(), deny.clone()]),
        (Some(&[][..]), vec![deny.clone()]),
        (Some(&[AllowOnce]), vec![once.clone(), deny.clone()]),
        (Some(&[AllowOnce, AllowAlways]), vec![once, always, deny]),
    ] {
        let options = build_approval_options(offered);
        let decisions: Vec<_> = options.into_iter().map(|option| option.decision).collect();
        assert_eq!(decisions, shown, "{offered:?}");
    }

    let question = |id: &str| {
        UserInputQuestion::text(
            RequiredText::new("id", id).unwrap(),
            SafeText::new("header", "Name").unwrap(),
            SafeText::new("question", "Which one").unwrap(),
        )
    };
    let option = UserInputOption {
        label: RequiredText::new("label", "Option A").unwrap(),
        description: SafeText::new("description", "").unwrap(),
        value: None,
    };
    let choice = UserInputQuestion {
        options: Some(BoundedVec::new("options", vec![option]).unwrap()),
        ..question("choice")
    };
    let questions = vec![choice, question("name"), question("region")];
    let request = UserInputRequest {
        questions: BoundedVec::new("questions", questions).unwrap(),
        auto_resolution_ms: None,
        url: None,
    };
    let picked = HashMap::from([("choice".to_owned(), vec!["Option A".to_owned()])]);
    let typed = [("name", "Alice"), ("region", "us-east")]
        .map(|(question, text)| (question.to_owned(), text.to_owned()));
    let answers = build_user_input_answers(&request, &picked, &HashMap::from(typed)).unwrap();
    request.admit(&answers).unwrap();
    let texts = answers.as_slice()[1..]
        .iter()
        .map(|answer| answer.text.as_ref().unwrap().as_str());
    assert_eq!(texts.collect::<Vec<_>>(), ["Alice", "us-east"]);
}

#[test]
fn a_message_goes_on_in_the_session_of_its_own_agent() {
    use SessionState::{Closed, Ready, Starting};
    let id = SageAgentSessionId::parse("session").unwrap();
    let epoch = |number| RuntimeEpoch::new(number).unwrap();
    let hot = SessionReusePlan::ReuseHot {
        session_id: id.clone(),
        runtime_epoch: epoch(2),
        existing_model_id: None,
    };
    let cold = SessionReusePlan::ActivateCold {
        session_id: id.clone(),
        runtime_epoch: epoch(3),
        existing_model_id: None,
    };
    let (sdk, codex) = ("claude-code-sdk", "codex-app-server");
    assert_eq!(plan_session_reuse(None, sdk), SessionReusePlan::StartNew);
    for (ran, residency, state, runs, next, asked, plan) in [
        (sdk, Residency::Hot, Ready, Some(2), None, sdk, hot),
        (
            "claude-agent-acp",
            Residency::Cold,
            Ready,
            None,
            Some(3),
            sdk,
            cold,
        ),
        (
            sdk,
            Residency::Cold,
            Ready,
            None,
            None,
            sdk,
            SessionReusePlan::Busy,
        ),
        (
            sdk,
            Residency::Cold,
            Starting,
            Some(1),
            None,
            sdk,
            SessionReusePlan::Busy,
        ),
        (
            sdk,
            Residency::Hot,
            Ready,
            Some(1),
            None,
            codex,
            SessionReusePlan::SwitchHead,
        ),
        (
            sdk,
            Residency::Cold,
            Closed,
            None,
            None,
            sdk,
            SessionReusePlan::SwitchHead,
        ),
    ] {
        let session = SessionProjection {
            id: id.clone(),
            ordinal: 0,
            binding_id: BindingId::new("bindingId", ran).unwrap(),
            model_id: None,
            state,
            residency,
            runtime_epoch: runs.map(epoch),
            next_runtime_epoch: next.map(epoch),
            permission_requests: true,
            capabilities: serde_json::from_str(PENDING_CAPABILITIES_JSON).unwrap(),
            revision: EntityRevision::new(1).unwrap(),
            projection_revision: ProjectionRevision::new(1).unwrap(),
            legacy: false,
        };
        assert_eq!(
            plan_session_reuse(Some(&session), asked),
            plan,
            "{ran} {residency:?} {state:?} for {asked}"
        );
    }
    let at = ProjectWithChat::new();
    let agents = agents(&at.runtime);
    let agent_of = |binding| resolve_harness_id_for_binding(&agents, binding);
    assert_eq!(agent_of("pi-rpc").as_deref(), Some("pi"));
    assert_eq!(agent_of("claude-agent-acp").as_deref(), Some("claude-code"));
}
