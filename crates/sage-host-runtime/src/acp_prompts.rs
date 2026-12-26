//! Slash-command, goal-command, and session prompt builders.

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_core::error::AppResult;

use crate::local_engine::EngineInner;

pub(crate) fn parse_slash_goal_action(raw: &str) -> Option<sage_acp_core::GoalAction> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("/goal")
        .filter(|r| r.is_empty() || r.starts_with(char::is_whitespace))?;
    let body = rest.trim();
    if body.is_empty() {
        return None;
    }
    if body.eq_ignore_ascii_case("clear") {
        Some(sage_acp_core::GoalAction::ClearExisting)
    } else if body.eq_ignore_ascii_case("pause") {
        Some(sage_acp_core::GoalAction::PauseExisting)
    } else {
        Some(sage_acp_core::GoalAction::Set {
            objective: body.to_owned(),
        })
    }
}

pub fn build_goal_command_prompt(
    goal_cmd: &sage_acp_core::GoalCommand,
) -> AppResult<sage_acp_core::Prompt> {
    let input = goal_cmd.input.as_str().trim();
    let cmd_text = if input.is_empty() {
        format!("/{}", goal_cmd.name.as_str())
    } else {
        format!("/{} {input}", goal_cmd.name.as_str())
    };
    let mut prompt = sage_acp_core::Prompt::new("command", cmd_text)
        .map_err(|e| sage_core::error::AppError::InvalidRequest(e.to_string()))?;
    prompt.command_revision = Some(goal_cmd.revision);
    prompt.command = Some(sage_acp_core::CommandMark {
        name: goal_cmd.name.as_str().to_owned(),
        source: sage_acp_core::CommandSource::Builtin,
    });
    Ok(prompt)
}

pub fn build_command_prompt(
    listed: &sage_acp_core::AvailableCommand,
    text: &str,
    revision: u64,
) -> AppResult<sage_acp_core::Prompt> {
    let input = text
        .split_once(char::is_whitespace)
        .map(|(_, rest)| rest.trim())
        .filter(|s| !s.is_empty());
    let mut prompt = match listed.dispatch {
        sage_acp_core::CommandDispatch::Panel(_) => {
            return Err(sage_core::error::AppError::InvalidRequest(
                "This command opens a panel and sends nothing.".into(),
            ));
        }
        sage_acp_core::CommandDispatch::Action => {
            let action = sage_acp_core::SessionAction::from_command(&listed.name, input)
                .ok_or_else(|| {
                    sage_core::error::AppError::InvalidRequest(
                        "This command does not take that input.".into(),
                    )
                })?;
            let mut prompt = sage_acp_core::Prompt::new("sessionAction", action.prompt_text())
                .map_err(|e| sage_core::error::AppError::InvalidRequest(e.to_string()))?;
            prompt.action = Some(action);
            prompt
        }
        _ => sage_acp_core::Prompt::new("command", text)
            .map_err(|e| sage_core::error::AppError::InvalidRequest(e.to_string()))?,
    };
    prompt.command_revision = Some(revision);
    prompt.command = Some(sage_acp_core::CommandMark {
        name: listed.name.clone(),
        source: listed.source,
    });
    Ok(prompt)
}

pub(crate) fn build_session_prompt(
    inner: &EngineInner,
    owner: &RuntimeOwner,
    binding_id: &str,
    prompt_text: &str,
    raw_images: &[(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)],
) -> AppResult<sage_acp_core::Prompt> {
    use sage_workbench_store::ProjectRegistryStore as _;
    let mut prompt = if prompt_text.starts_with('/')
        && let Some(state) = inner.acp.available_commands(owner)
    {
        let list = state.snapshot();
        if let Some(listed) = list.find(list.revision, prompt_text) {
            build_command_prompt(listed, prompt_text, list.revision)?
        } else {
            sage_acp_core::Prompt::new("prompt", prompt_text)
                .map_err(|e| sage_core::error::AppError::InvalidRequest(e.to_string()))?
        }
    } else {
        sage_acp_core::Prompt::new("prompt", prompt_text)
            .map_err(|e| sage_core::error::AppError::InvalidRequest(e.to_string()))?
    };
    if !raw_images.is_empty() {
        let images = sage_acp_service::prepare_prompt_images(binding_id, raw_images)?;
        if sage_acp_service::requires_prompt_image_echo_fit(binding_id)
            && !images.echo_fits(prompt.as_str())
        {
            return Err(sage_core::error::AppError::InvalidRequest(
                "Attached images exceed this harness's prompt frame size limit.".into(),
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
                let ws = sage_workspace::Workspace::open(
                    owner.project_id.as_str(),
                    &r.id,
                    std::path::Path::new(&r.absolute_path),
                )
                .ok()?;
                let name = std::path::Path::new(&r.absolute_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| r.id.clone());
                Some(sage_acp_service::MentionRoot {
                    workspace: ws,
                    name,
                })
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
