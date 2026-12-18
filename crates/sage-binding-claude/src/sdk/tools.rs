use serde_json::Value;

use sage_acp_protocol::intent::ToolCategory;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ToolDiff {
    pub(super) path: String,
    pub(super) old_text: Option<String>,
    pub(super) new_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ToolSpec {
    pub(super) name: String,
    pub(super) category: ToolCategory,
    pub(super) label: String,
    pub(super) generic_label: bool,
    pub(super) command: Option<String>,
    pub(super) web_search_query: Option<String>,
    pub(super) input_detail: Option<String>,
    pub(super) fetch_url: Option<String>,
    pub(super) mcp_server: Option<String>,
    pub(super) mcp_tool: Option<String>,
    pub(super) mcp_display_title: Option<String>,
    pub(super) plan_text: Option<String>,
    pub(super) paths: Vec<String>,
    pub(super) diffs: Vec<ToolDiff>,
}

impl ToolSpec {
    pub(super) fn from_call(name: &str, input: &Value) -> Self {
        let text = |key: &str| input.get(key).and_then(Value::as_str);
        let file_path = text("file_path").or_else(|| text("notebook_path"));
        let mut paths: Vec<String> = file_path.into_iter().map(str::to_owned).collect();
        let mut diffs = Vec::new();
        let mut command = None;
        let mut web_search_query = None;
        let mut input_detail = None;
        let mut fetch_url = None;
        let mut mcp_server = None;
        let mut mcp_tool = None;
        let mut mcp_display_title = None;
        let mut plan_text = None;
        let mut generic_label = false;

        let (category, label) = match name {
            "Read" | "FileRead" | "Write" | "FileWrite" | "Edit" | "FileEdit" | "MultiEdit"
                if file_path.is_some_and(is_claude_internal_plan_path) =>
            {
                paths.clear();
                let action = match name {
                    "Read" | "FileRead" => "Reviewed plan",
                    "Write" | "FileWrite" => "Drafted plan",
                    _ => "Updated plan",
                };
                (ToolCategory::Think, action.to_owned())
            }
            "Read" | "FileRead" | "NotebookRead" => (ToolCategory::Read, titled("Read", file_path)),
            "Write" | "FileWrite" => {
                if let Some(d) = diff_entry(file_path, None, text("content")) {
                    diffs.push(d);
                }
                (ToolCategory::Edit, titled("Write", file_path))
            }
            "Edit" | "FileEdit" => {
                if let Some(d) = diff_entry(file_path, text("old_string"), text("new_string")) {
                    diffs.push(d);
                }
                (ToolCategory::Edit, titled("Edit", file_path))
            }
            "MultiEdit" => {
                for edit in input
                    .get("edits")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(d) = diff_entry(
                        file_path,
                        edit.get("old_string").and_then(Value::as_str),
                        edit.get("new_string").and_then(Value::as_str),
                    ) {
                        diffs.push(d);
                    }
                }
                (ToolCategory::Edit, titled("Edit", file_path))
            }
            "NotebookEdit" => {
                if let Some(d) = diff_entry(file_path, None, text("new_source")) {
                    diffs.push(d);
                }
                (ToolCategory::Edit, titled("Edit", file_path))
            }
            "Bash" | "PowerShell" => {
                let raw_cmd = text("command");
                generic_label = raw_cmd.is_none();
                command = raw_cmd.map(str::to_owned);
                let label = raw_cmd
                    .map(|c| sage_acp_core::collapse_windows_path_backslashes(c).into_owned())
                    .unwrap_or_else(|| name.to_owned());
                (ToolCategory::Execute, label)
            }
            "Monitor" => {
                let cmd = text("command");
                command = cmd.map(str::to_owned);
                let target = text("description")
                    .or(cmd)
                    .or_else(|| input.pointer("/ws/url").and_then(Value::as_str));
                (ToolCategory::Execute, titled("Monitor", target))
            }
            "TaskStop" | "KillShell" | "KillBash" => (
                ToolCategory::Execute,
                titled("Stop task", text("task_id").or_else(|| text("shell_id"))),
            ),
            "BashOutput" | "TaskOutput" => (
                ToolCategory::Read,
                titled(
                    "Read task output",
                    text("bash_id").or_else(|| text("task_id")),
                ),
            ),
            "LS" => {
                if let Some(path) = text("path")
                    && paths.is_empty()
                {
                    paths.push(path.to_owned());
                }
                (ToolCategory::List, titled("List", text("path")))
            }
            "Grep" => {
                if let Some(path) = text("path")
                    && paths.is_empty()
                {
                    paths.push(path.to_owned());
                }
                input_detail = text("pattern")
                    .filter(|p| !p.trim().is_empty())
                    .map(str::to_owned);
                (ToolCategory::Search, titled("Search", text("pattern")))
            }
            "Glob" => {
                if let Some(path) = text("path")
                    && paths.is_empty()
                {
                    paths.push(path.to_owned());
                }
                input_detail = text("pattern")
                    .filter(|p| !p.trim().is_empty())
                    .map(str::to_owned);
                (ToolCategory::Search, titled("Find", text("pattern")))
            }
            "ToolSearch" => {
                input_detail = text("query")
                    .filter(|q| !q.trim().is_empty())
                    .map(str::to_owned);
                (ToolCategory::Search, titled("Tool search", text("query")))
            }
            "WebFetch" | "web_fetch" => {
                let url = text("url").filter(|u| !u.trim().is_empty());
                input_detail = url.map(str::to_owned);
                fetch_url = url.map(str::to_owned);
                (ToolCategory::Fetch, titled("Fetch", url))
            }
            "WebSearch" | "web_search" => {
                let query = text("query");
                web_search_query = query.filter(|q| !q.trim().is_empty()).map(str::to_owned);
                (ToolCategory::WebSearch, titled("Search the web for", query))
            }
            "code_execution" | "bash_code_execution" => {
                let raw_cmd = text("command").or_else(|| text("code"));
                command = raw_cmd.map(str::to_owned);
                (ToolCategory::Execute, titled("Run code", raw_cmd))
            }
            "text_editor_code_execution" => {
                if let Some(path) = text("path")
                    && paths.is_empty()
                {
                    paths.push(path.to_owned());
                }
                (ToolCategory::Edit, titled("Edit", text("path")))
            }
            "Task" | "Agent" => (
                ToolCategory::Subagent,
                text("description").unwrap_or("Subagent").to_owned(),
            ),
            "SendMessage" => (ToolCategory::Subagent, titled("Message agent", text("to"))),
            "ExitPlanMode" => {
                plan_text = text("plan").map(str::to_owned);
                (ToolCategory::SwitchMode, "Ready to code?".to_owned())
            }
            "EnterPlanMode" => (ToolCategory::SwitchMode, "Enter plan mode".to_owned()),
            "EnterWorktree" => {
                if let Some(path) = text("path")
                    && paths.is_empty()
                {
                    paths.push(path.to_owned());
                }
                (
                    ToolCategory::SwitchMode,
                    titled("Enter worktree", text("name").or_else(|| text("path"))),
                )
            }
            "ExitWorktree" => {
                let label = match text("action") {
                    Some(action) => format!("Exit worktree ({action})"),
                    None => "Exit worktree".to_owned(),
                };
                (ToolCategory::SwitchMode, label)
            }
            "ProposeGoal" => (
                ToolCategory::SwitchMode,
                titled("Propose goal", text("condition")),
            ),
            "TaskCreate" => (ToolCategory::Edit, titled("Create task", text("subject"))),
            "TaskUpdate" => (
                ToolCategory::Edit,
                titled("Update task", text("subject").or_else(|| text("taskId"))),
            ),
            "TaskList" => (ToolCategory::Read, "List tasks".to_owned()),
            "TodoRead" => (ToolCategory::Read, "Read todos".to_owned()),
            "TaskGet" => (ToolCategory::Read, titled("Read task", text("taskId"))),
            "ListAgents" => (ToolCategory::Read, "List agents".to_owned()),
            "CronList" => (ToolCategory::Read, "List scheduled tasks".to_owned()),
            "CronCreate" => (ToolCategory::Execute, titled("Schedule task", text("cron"))),
            "CronDelete" => (
                ToolCategory::Delete,
                titled("Delete scheduled task", text("id")),
            ),
            "Skill" => (
                ToolCategory::Extension,
                titled("Run skill", text("skill").or_else(|| text("name"))),
            ),
            "Workflow" => (
                ToolCategory::Extension,
                titled("Run workflow", text("name")),
            ),
            "ScheduleWakeup" => (ToolCategory::Think, "Schedule wakeup".to_owned()),
            "AskUserQuestion" => (ToolCategory::Think, "Ask user".to_owned()),
            "ListMcpResources" => (
                ToolCategory::Mcp,
                titled("List MCP resources", text("server")),
            ),
            "ReadMcpResource" | "ReadMcpResourceDir" => (
                ToolCategory::Mcp,
                titled("Read MCP resource", text("uri").or_else(|| text("server"))),
            ),
            "RefreshMcpTools" => (ToolCategory::Mcp, "Refresh MCP tools".to_owned()),
            "Artifact" => (
                ToolCategory::Edit,
                titled("Artifact", text("title").or_else(|| text("id"))),
            ),
            "ReportFindings" => (
                ToolCategory::Think,
                titled("Report findings", text("title")),
            ),
            "ProposeSkills" => (ToolCategory::Extension, "Propose skills".to_owned()),
            "RemoteTrigger" => (
                ToolCategory::Execute,
                titled("Remote trigger", text("name").or_else(|| text("id"))),
            ),
            "ReadNotifications" => (ToolCategory::Read, "Read notifications".to_owned()),
            "PushNotification" => (
                ToolCategory::Extension,
                titled("Push notification", text("title")),
            ),
            _ if name.starts_with("mcp__") => {
                let (server, label) = mcp_parts(name);
                mcp_server = server.map(str::to_owned);
                mcp_tool = Some(label.clone());
                mcp_display_title = text("title")
                    .filter(|t| !t.trim().is_empty())
                    .map(str::to_owned);
                input_detail = compact_args_summary(input);
                generic_label = label == name;
                (ToolCategory::Mcp, label)
            }
            _ => {
                generic_label = true;
                (ToolCategory::Other, name.to_owned())
            }
        };

        Self {
            name: name.to_owned(),
            category,
            label,
            generic_label,
            command,
            web_search_query,
            input_detail,
            fetch_url,
            mcp_server,
            mcp_tool,
            mcp_display_title,
            plan_text,
            paths,
            diffs,
        }
    }
}

fn titled(verb: &str, subject: Option<&str>) -> String {
    subject
        .filter(|value| !value.trim().is_empty())
        .map_or_else(|| verb.to_owned(), |subject| format!("{verb} {subject}"))
}

pub(super) fn is_claude_internal_plan_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    if normalized.contains("/.claude/plans/") {
        return true;
    }
    if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        let prefix =
            format!("{}/plans/", dir.replace('\\', "/").trim_end_matches('/')).to_ascii_lowercase();
        if normalized.starts_with(&prefix) {
            return true;
        }
    }
    false
}

fn diff_entry(
    path: Option<&str>,
    old_text: Option<&str>,
    new_text: Option<&str>,
) -> Option<ToolDiff> {
    match (path, new_text) {
        (Some(path), Some(new_text)) => Some(ToolDiff {
            path: path.to_owned(),
            old_text: old_text.map(str::to_owned),
            new_text: new_text.to_owned(),
        }),
        _ => None,
    }
}

pub(super) fn mcp_parts(name: &str) -> (Option<&str>, String) {
    match name
        .strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
        .filter(|(server, tool)| !server.is_empty() && !tool.is_empty())
    {
        Some((server, tool)) => (Some(server), tool.to_owned()),
        None => (None, name.to_owned()),
    }
}

pub(super) fn compact_args_summary(input: &Value) -> Option<String> {
    let obj = input.as_object()?;
    if obj.is_empty() {
        return None;
    }
    let raw = serde_json::to_string(obj).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return None;
    }
    let mut end = trimmed.len().min(512);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    let clipped = if end < trimmed.len() {
        format!("{}…", &trimmed[..end])
    } else {
        trimmed.to_owned()
    };
    Some(clipped)
}
