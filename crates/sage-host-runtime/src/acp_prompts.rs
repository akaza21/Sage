//! Slash-command, goal-command, and session prompt builders.

use sage_acp_core::{
    AvailableCommand, CommandDispatch, CommandMark, CommandSource, GoalAction, GoalCommand, Prompt,
    SessionAction,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{ClientIntentId, ProjectGeneration, ProjectionRevision};
use sage_acp_protocol::intent::ImageMediaType;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::HostPromptIntent;
use sage_acp_store::PrepareTurnCommand;
use sage_core::error::AppResult;
use sage_workbench_store::ProjectRegistryStore as _;

use crate::acp_session::invalid_request;
use crate::local_engine::EngineInner;

pub(crate) fn parse_slash_goal_action(raw: &str) -> Option<GoalAction> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("/goal")
        .filter(|r| r.is_empty() || r.starts_with(char::is_whitespace))?;
    let body = rest.trim();
    if body.is_empty() {
        return None;
    }
    if body.eq_ignore_ascii_case("clear") {
        Some(GoalAction::ClearExisting)
    } else if body.eq_ignore_ascii_case("pause") {
        Some(GoalAction::PauseExisting)
    } else {
        Some(GoalAction::Set {
            objective: body.to_owned(),
        })
    }
}

pub fn build_goal_command_prompt(goal_cmd: &GoalCommand) -> AppResult<Prompt> {
    let input = goal_cmd.input.as_str().trim();
    let cmd_text = if input.is_empty() {
        format!("/{}", goal_cmd.name.as_str())
    } else {
        format!("/{} {input}", goal_cmd.name.as_str())
    };
    let mut prompt = Prompt::new("command", cmd_text).map_err(invalid_request)?;
    prompt.command_revision = Some(goal_cmd.revision);
    prompt.command = Some(CommandMark {
        name: goal_cmd.name.as_str().to_owned(),
        source: CommandSource::Builtin,
    });
    Ok(prompt)
}

pub fn build_command_prompt(
    listed: &AvailableCommand,
    text: &str,
    revision: u64,
) -> AppResult<Prompt> {
    let input = text
        .split_once(char::is_whitespace)
        .map(|(_, rest)| rest.trim())
        .filter(|s| !s.is_empty());
    let mut prompt = match listed.dispatch {
        CommandDispatch::Panel(_) => {
            return Err(invalid_request(
                "This command opens a panel and sends nothing.",
            ));
        }
        CommandDispatch::Action => {
            let action = SessionAction::from_command(&listed.name, input)
                .ok_or_else(|| invalid_request("This command does not take that input."))?;
            let mut prompt =
                Prompt::new("sessionAction", action.prompt_text()).map_err(invalid_request)?;
            prompt.action = Some(action);
            prompt
        }
        _ => Prompt::new("command", text).map_err(invalid_request)?,
    };
    prompt.command_revision = Some(revision);
    prompt.command = Some(CommandMark {
        name: listed.name.clone(),
        source: listed.source,
    });
    Ok(prompt)
}

pub(crate) fn prompt_intent(
    owner: RuntimeOwner,
    expected_projection_revision: ProjectionRevision,
    client_intent_id: ClientIntentId,
    prompt: Prompt,
    access_mode: SessionAccessMode,
) -> AppResult<HostPromptIntent> {
    Ok(HostPromptIntent {
        command: PrepareTurnCommand {
            owner,
            project_generation: ProjectGeneration::new(1).map_err(invalid_request)?,
            expected_projection_revision,
            client_intent_id,
            prompt,
            now_millis: sage_core::time::now_millis(),
        },
        access_mode,
    })
}

pub(crate) fn build_session_prompt(
    inner: &EngineInner,
    owner: &RuntimeOwner,
    binding_id: &str,
    prompt_text: &str,
    raw_images: &[(ImageMediaType, Vec<u8>)],
) -> AppResult<Prompt> {
    let commands = prompt_text
        .starts_with('/')
        .then(|| inner.acp.available_commands(owner))
        .flatten()
        .map(|state| state.snapshot());
    let listed = commands
        .as_ref()
        .and_then(|list| Some((list.find(list.revision, prompt_text)?, list.revision)));
    let mut prompt = match listed {
        Some((command, revision)) => build_command_prompt(command, prompt_text, revision)?,
        None => Prompt::new("prompt", prompt_text).map_err(invalid_request)?,
    };
    if !raw_images.is_empty() {
        let images = sage_acp_service::prepare_prompt_images(binding_id, raw_images)?;
        if sage_acp_service::requires_prompt_image_echo_fit(binding_id)
            && !images.echo_fits(prompt.as_str())
        {
            return Err(invalid_request(
                "Attached images exceed this harness's prompt frame size limit.",
            ));
        }
        inner.sent_originals.keep(&images);
        prompt.images = images;
    }
    let tokens: Vec<String> = sage_acp_service::mention_tokens(prompt_text)
        .into_iter()
        .map(str::to_owned)
        .collect();
    if !tokens.is_empty()
        && let Ok(root_recs) = inner.database.root_records(owner.project_id.as_str())
    {
        let roots: Vec<sage_acp_service::MentionRoot> = root_recs
            .into_iter()
            .filter_map(|r| {
                let path = std::path::Path::new(&r.absolute_path);
                let project = owner.project_id.as_str();
                let workspace = sage_workspace::Workspace::open(project, &r.id, path).ok()?;
                let name = path
                    .file_name()
                    .map_or(r.id, |name| name.to_string_lossy().into_owned());
                Some(sage_acp_service::MentionRoot { workspace, name })
            })
            .collect();
        if !roots.is_empty() {
            prompt.mentions = sage_acp_service::resolve_mentions(
                &tokens,
                &roots,
                false,
                sage_core::limits::prompt_files::TOTAL_BYTES,
            );
        }
    }
    Ok(prompt)
}
