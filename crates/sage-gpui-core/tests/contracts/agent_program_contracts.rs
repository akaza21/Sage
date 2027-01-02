use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use gpui::AppContext as _;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::RequiredText;
use sage_acp_protocol::intent::session_event::{SessionNotice, SessionNoticeLevel};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{AcpChatPage, SessionNoticeCommand, store_session_notice};
use sage_domain::harness::ModelOption;
use sage_gpui_core::runtime::{BackendRuntime, RuntimeEvent, SendPromptRequest};
use sage_gpui_core::state::{ChatComposerSelection, WorkbenchState};
use sage_host_protocol::event::HostEvent;
use sage_test_support::TestTempDir;
use sage_workbench_store::CustomAcpAgentDraft;

#[cfg(windows)]
fn program(folder: &Path, name: &str, is_working: bool) -> PathBuf {
    let path = folder.join(name).with_extension("cmd");
    let script = if is_working {
        "@echo off\r\necho probe 1.2.3 %AGY_CLI_DISABLE_AUTO_UPDATE%\r\n"
    } else {
        "@echo off\r\nexit /b 1\r\n"
    };
    std::fs::write(&path, script).unwrap();
    path
}

#[cfg(not(windows))]
fn program(folder: &Path, name: &str, is_working: bool) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = folder.join(name);
    let script = if is_working {
        "#!/bin/sh\necho \"probe 1.2.3 $AGY_CLI_DISABLE_AUTO_UPDATE\"\n"
    } else {
        "#!/bin/sh\nexit 1\n"
    };
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    path
}

#[test]
fn only_a_working_local_program_can_stand_in_for_an_agent() {
    let folder = TestTempDir::new("sage-agent-program");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let text = |path: PathBuf| path.display().to_string();
    let working = text(program(&folder, "working", true));
    let broken = text(program(&folder, "broken", false));
    let missing = text(folder.join("missing.cmd"));
    for refused in ["relative/pi.cmd", r"\\server\share\pi.cmd", &missing] {
        let verified = runtime.verify_harness_binary_path(refused, Some("pi"));
        let saved = runtime.save_harness_override("pi", Some(refused), None);
        assert!(verified.is_err() && saved.is_err(), "{refused}");
    }
    let broken = runtime.verify_harness_binary_path(&broken, Some("pi"));
    assert!(broken.is_err());
    for (agent, answer) in [("pi", "probe 1.2.3"), ("antigravity", "probe 1.2.3 true")] {
        let verified = runtime.verify_harness_binary_path(&working, Some(agent));
        assert_eq!(verified.unwrap().version_output, answer, "{agent}");
    }
    let saved = runtime.save_harness_override("pi", Some(&working), None);
    let saved = saved.unwrap();
    assert!(
        saved
            .iter()
            .any(|it| it.harness_id == "pi" && it.binary_path.is_some())
    );
    assert!(
        runtime
            .save_harness_override("pi", None, None)
            .unwrap()
            .is_empty()
    );

    let own = CustomAcpAgentDraft {
        id: None,
        name: "Own agent".into(),
        executable: text(std::env::current_exe().unwrap()),
        args: vec!["--acp".into()],
    };
    #[cfg(windows)]
    {
        let script = CustomAcpAgentDraft {
            executable: working,
            ..own.clone()
        };
        assert!(runtime.save_custom_acp_agent(script).is_err());
    }
    let agents = runtime.save_custom_acp_agent(own).unwrap();
    assert_eq!(agents.len(), 1);
    let left = runtime.remove_custom_acp_agent(&agents[0].id).unwrap();
    assert!(left.is_empty());
}

#[test]
fn an_agent_keeps_its_settings_only_in_a_local_folder() {
    let folder = TestTempDir::new("sage-agent-settings");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let settings = folder.join("settings");
    std::fs::create_dir(&settings).unwrap();
    #[cfg(not(windows))]
    let settings = settings.canonicalize().unwrap();
    let file = settings.join("file.txt");
    std::fs::write(&file, "x").unwrap();
    let [settings, file] = [settings, file].map(|path| path.display().to_string());
    let save = |agent, at| runtime.save_harness_override(agent, None, at);
    for (agent, refused) in [
        ("unknown", None),
        ("pi", Some(settings.as_str())),
        ("claude-code", Some("relative/config")),
        ("claude-code", Some(r"\\server\share\config")),
        ("claude-code", Some(&file)),
    ] {
        assert!(save(agent, refused).is_err(), "{agent} {refused:?}");
    }
    let saved = save("claude-code", Some(&settings)).unwrap();
    assert!(saved.iter().any(|it| it.config_dir.is_some()));
}

const TALKATIVE_AGENT: &str = r#"
process.stdout.write('loading settings\n42\n\n');
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', ...message }) + '\n');
const options = ['small', 'large'].map((value) => ({ value, name: `Talk ${value}` }));
const session = (cwd) => ({
  sessionId: `talk-${process.pid}`,
  configOptions: [{ id: 'model', name: 'Model', category: 'model', type: 'select',
    currentValue: cwd.endsWith('second') ? 'small' : 'large', options }],
});
const answers = {
  initialize: { protocolVersion: 1, agentCapabilities: {} },
  'session/prompt': { stopReason: 'end_turn' },
};
require('node:readline').createInterface({ input: process.stdin }).on('line', (line) => {
  const { id, method, params } = JSON.parse(line);
  const result = method === 'session/new' ? session(params.cwd) : answers[method] ?? {};
  if (id !== undefined && method) send({ id, result });
});
"#;

fn prompt(project: &str, chat: &str, model: Option<&str>) -> SendPromptRequest {
    SendPromptRequest {
        project_id: project.into(),
        chat_id: chat.into(),
        binding_id: "custom-acp-1".into(),
        model_id: model.map(str::to_owned),
        effort: None,
        access_mode: SessionAccessMode::Ask,
        prompt_text: "hello".into(),
        images: Vec::new(),
    }
}

fn answered(runtime: &BackendRuntime, project: &str, chat: &str, turns: usize) -> AcpChatPage {
    answered_by(runtime, project, chat, turns, None)
}

fn answered_by(
    runtime: &BackendRuntime,
    project: &str,
    chat: &str,
    turns: usize,
    model: Option<&str>,
) -> AcpChatPage {
    let mut events = runtime.subscribe_runtime_events();
    runtime.send_prompt_async(prompt(project, chat, model), Box::new(|| ()));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(Instant::now() < deadline, "message {turns} got no answer");
        if let Ok(RuntimeEvent::Host(env)) = events.try_recv()
            && let HostEvent::SendFailed { error, .. } = env.event
        {
            panic!("message {turns}: {error}");
        }
        let page = runtime.load_chat_page(project, chat).unwrap();
        let done = page.turns.as_slice().iter();
        if done
            .filter(|turn| turn.state == TurnState::Completed)
            .count()
            == turns
        {
            break page;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn with_talkative_agent(folder: &Path) -> (BackendRuntime, String) {
    let repo = folder.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let script = folder.join("agent.js");
    std::fs::write(&script, TALKATIVE_AGENT).unwrap();
    let node = Command::new("node")
        .args(["-p", "process.execPath"])
        .output();
    let node = String::from_utf8(node.unwrap().stdout).unwrap();
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let agent = CustomAcpAgentDraft {
        id: None,
        name: "Talkative".into(),
        executable: node.trim().into(),
        args: vec![script.display().to_string()],
    };
    runtime.save_custom_acp_agent(agent).unwrap();
    let project = runtime.create_project(&repo).unwrap().project.unwrap().id;
    (runtime, project)
}

#[test]
fn an_own_agent_that_prints_first_and_cannot_resume_answers_before_and_after_a_restart() {
    let folder = TestTempDir::new("sage-talkative-agent");
    let (runtime, project) = with_talkative_agent(&folder);
    let chat = runtime.create_chat(&project).unwrap();
    assert!(
        answered(&runtime, &project, &chat, 1)
            .session_notices
            .is_empty()
    );
    runtime.shutdown_background_workers();
    drop(runtime);

    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let page = answered_by(&runtime, &project, &chat, 2, Some("small"));
    let notice = &page.session_notices[0];
    assert!(notice.text.as_str().contains("does not remember"));
    runtime.shutdown_background_workers();
}

#[gpui::test]
fn the_models_an_own_agent_reports_can_be_picked_and_each_project_keeps_its_own_default(
    cx: &mut gpui::TestAppContext,
) {
    let folder = TestTempDir::new("sage-agent-models");
    let (runtime, first) = with_talkative_agent(&folder);
    let second = folder.join("second");
    std::fs::create_dir(&second).unwrap();
    let second = runtime.create_project(&second).unwrap().project.unwrap().id;
    let mut events = runtime.subscribe_runtime_events();
    let sent = |project: &str, chat: &str, turns, model: Option<&str>| {
        let page = answered_by(&runtime, project, chat, turns, model);
        let running = page.session_config.unwrap().config.confirmed_model.unwrap();
        running.id.as_str().to_owned()
    };

    let chat = runtime.create_chat(&first).unwrap();
    assert_eq!(sent(&first, &chat, 1, None), "large");
    let deadline = Instant::now() + Duration::from_secs(30);
    let (harness, models) = loop {
        assert!(Instant::now() < deadline, "no models were listed");
        match events.try_recv() {
            Ok(RuntimeEvent::Host(env)) => {
                if let HostEvent::HarnessModelsReady { harness_id, models } = env.event
                    && harness_id.starts_with("custom")
                {
                    break (harness_id, models);
                }
            }
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let names = models.iter().map(|model| model.name.as_str());
    assert!(names.eq(["Default model", "Talk small", "Talk large"]));
    let remembered = runtime.settings().remembered_harness_models(&harness);
    let own = ModelOption::launched(&remembered.unwrap(), None).map(|model| model.id.clone());

    assert_eq!(sent(&first, &chat, 2, Some("small")), "small");
    assert_eq!(sent(&first, &chat, 3, own.as_deref()), "large");
    assert_eq!(sent(&first, &chat, 4, Some("retired")), "large");
    let page = runtime.load_chat_page(&first, &chat).unwrap();
    let mut notices = page.session_notices.iter().map(|it| it.text.as_str());
    assert!(notices.any(|text| text.contains("does not offer the model \"retired\"")));
    let chat = runtime.create_chat(&second).unwrap();
    assert_eq!(sent(&second, &chat, 1, own.as_deref()), "small");

    runtime.switch_project(&second).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    for (chosen, effort) in [
        (own, None),
        (Some("retired".to_owned()), Some("persistent")),
    ] {
        state.update(cx, |state, cx| {
            let chosen = ChatComposerSelection {
                harness_id: Some(harness.clone()),
                model_id: chosen,
                effort: effort.map(str::to_owned),
                ..Default::default()
            };
            state.chat_selections.insert(chat.clone(), chosen);
            state.select_chat(chat.clone(), cx);
            state.reload_chat_page(&second, &chat, cx);
        });
        cx.run_until_parked();
        let shown = state.read_with(cx, |state, _| state.selection_for_chat(&chat));
        assert_eq!(shown.model_id.as_deref(), Some("small"));
        assert_eq!(shown.effort, None);
    }
    runtime.shutdown_background_workers();
}

#[test]
fn an_agent_that_ends_at_the_start_is_quoted_without_its_secrets() {
    let folder = TestTempDir::new("sage-ending-agent");
    let (runtime, project) = with_talkative_agent(&folder);
    let ending = r#"process.stderr.write('loading\nError: no design may run as root, token=hunter2secret\n    at start (agent.js:1)\n{"level":"error","text":"internal"}\nbye\n');
process.exitCode = 1;"#;
    std::fs::write(folder.join("agent.js"), ending).unwrap();
    let chat = runtime.create_chat(&project).unwrap();
    let mut events = runtime.subscribe_runtime_events();
    runtime.send_prompt_async(prompt(&project, &chat, None), Box::new(|| ()));
    let deadline = Instant::now() + Duration::from_secs(30);
    let error = loop {
        assert!(Instant::now() < deadline, "the send did not fail");
        match events.try_recv() {
            Ok(RuntimeEvent::Host(env)) => {
                if let HostEvent::SendFailed { error, .. } = env.event {
                    break error;
                }
            }
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    assert!(error.contains("Could not start"), "{error}");
    assert!(
        error.contains("The agent said: Error: no design may run as root"),
        "{error}"
    );
    for hidden in ["hunter2secret", "internal", "loading", "bye"] {
        assert!(!error.contains(hidden), "{hidden}: {error}");
    }
    runtime.shutdown_background_workers();
}

#[test]
fn a_notice_about_one_turn_goes_with_the_next_message() {
    let folder = TestTempDir::new("sage-passing-notice");
    let (runtime, project) = with_talkative_agent(&folder);
    let chat = runtime.create_chat(&project).unwrap();
    let page = answered(&runtime, &project, &chat, 1);
    for identity in ["untilNextMessage:Agent", "account"] {
        let command = SessionNoticeCommand {
            owner: page.current_owner().unwrap(),
            notice: SessionNotice {
                identity: Some(RequiredText::new("identity", identity).unwrap()),
                level: SessionNoticeLevel::Warning,
                diagnostic: false,
                text: RequiredText::new("text", format!("about {identity}")).unwrap(),
                source: Some(RequiredText::new("source", "agent").unwrap()),
                usage_limit: None,
            },
            now_millis: 1,
        };
        store_session_notice(runtime.engine().database(), &command).unwrap();
    }
    let page = answered(&runtime, &project, &chat, 2);
    let left = page.session_notices.iter().map(|left| left.text.as_str());
    assert!(left.eq(["about account"]));
    runtime.shutdown_background_workers();
}

#[test]
fn archiving_a_chat_ends_its_agent_and_undo_starts_a_new_one() {
    let folder = TestTempDir::new("sage-archived-agent");
    let (runtime, project) = with_talkative_agent(&folder);
    let [open, archived] = [(); 2].map(|()| runtime.create_chat(&project).unwrap());
    let agents = [&open, &archived].map(|chat| {
        let page = answered(&runtime, &project, chat, 1);
        page.current_owner().unwrap()
    });
    let is_live = || {
        agents
            .each_ref()
            .map(|agent| runtime.engine().acp().session_is_live(agent))
    };
    assert_eq!(is_live(), [true, true]);

    runtime.archive_chat(&project, &archived).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_live()[1] {
        assert!(
            Instant::now() < deadline,
            "the archived chat keeps its agent"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(is_live(), [true, false]);

    runtime.restore_chat(&project, &archived).unwrap();
    let page = answered(&runtime, &project, &archived, 2);
    let notice = &page.session_notices[0];
    assert!(notice.text.as_str().contains("does not remember"));
    runtime.shutdown_background_workers();
}
