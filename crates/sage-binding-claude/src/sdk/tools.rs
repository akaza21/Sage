use sage_acp_core::{MessageFields, collapse_windows_path_backslashes, compact_json};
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

const FILE: &[&str] = &["file_path", "notebook_path"];

fn plain(name: &str) -> (ToolCategory, &'static str, &'static [&'static str]) {
    use ToolCategory as Kind;
    match name {
        "Read" | "FileRead" | "NotebookRead" => (Kind::Read, "Read", FILE),
        "Write" | "FileWrite" => (Kind::Edit, "Write", FILE),
        "Edit" | "FileEdit" | "MultiEdit" | "NotebookEdit" => (Kind::Edit, "Edit", FILE),
        "Monitor" => (Kind::Execute, "Monitor", &["description", "command"]),
        "TaskStop" | "KillShell" | "KillBash" => {
            (Kind::Execute, "Stop task", &["task_id", "shell_id"])
        }
        "BashOutput" | "TaskOutput" => (Kind::Read, "Read task output", &["bash_id", "task_id"]),
        "LS" => (Kind::List, "List", &["path"]),
        "Grep" => (Kind::Search, "Search", &["pattern"]),
        "Glob" => (Kind::Search, "Find", &["pattern"]),
        "ToolSearch" => (Kind::Search, "Tool search", &["query"]),
        "WebFetch" | "web_fetch" => (Kind::Fetch, "Fetch", &["url"]),
        "WebSearch" | "web_search" => (Kind::WebSearch, "Search the web for", &["query"]),
        "code_execution" | "bash_code_execution" => {
            (Kind::Execute, "Run code", &["command", "code"])
        }
        "text_editor_code_execution" => (Kind::Edit, "Edit", &["path"]),
        "SendMessage" => (Kind::Subagent, "Message agent", &["to"]),
        "ExitPlanMode" => (Kind::SwitchMode, "Ready to code?", &[]),
        "EnterPlanMode" => (Kind::SwitchMode, "Enter plan mode", &[]),
        "EnterWorktree" => (Kind::SwitchMode, "Enter worktree", &["name", "path"]),
        "ProposeGoal" => (Kind::SwitchMode, "Propose goal", &["condition"]),
        "TaskCreate" => (Kind::Edit, "Create task", &["subject"]),
        "TaskUpdate" => (Kind::Edit, "Update task", &["subject", "taskId"]),
        "TaskList" => (Kind::Read, "List tasks", &[]),
        "TodoRead" => (Kind::Read, "Read todos", &[]),
        "TaskGet" => (Kind::Read, "Read task", &["taskId"]),
        "ListAgents" => (Kind::Read, "List agents", &[]),
        "CronList" => (Kind::Read, "List scheduled tasks", &[]),
        "CronCreate" => (Kind::Execute, "Schedule task", &["cron"]),
        "CronDelete" => (Kind::Delete, "Delete scheduled task", &["id"]),
        "Skill" => (Kind::Extension, "Run skill", &["skill", "name"]),
        "Workflow" => (Kind::Extension, "Run workflow", &["name"]),
        "ScheduleWakeup" => (Kind::Think, "Schedule wakeup", &[]),
        "AskUserQuestion" => (Kind::Think, "Ask user", &[]),
        "ListMcpResources" => (Kind::Mcp, "List MCP resources", &["server"]),
        "ReadMcpResource" | "ReadMcpResourceDir" => {
            (Kind::Mcp, "Read MCP resource", &["uri", "server"])
        }
        "RefreshMcpTools" => (Kind::Mcp, "Refresh MCP tools", &[]),
        "Artifact" => (Kind::Edit, "Artifact", &["title", "id"]),
        "ReportFindings" => (Kind::Think, "Report findings", &["title"]),
        "ProposeSkills" => (Kind::Extension, "Propose skills", &[]),
        "RemoteTrigger" => (Kind::Execute, "Remote trigger", &["name", "id"]),
        "ReadNotifications" => (Kind::Read, "Read notifications", &[]),
        "PushNotification" => (Kind::Extension, "Push notification", &["title"]),
        _ => (Kind::Other, "", &[]),
    }
}

impl ToolSpec {
    pub(super) fn from_call(name: &str, input: &Value) -> Self {
        let text = |key: &str| input.text(key);
        let owned = |key: &str| text(key).map(str::to_owned);
        let filled = |key: &str| owned(key).filter(|text| !text.trim().is_empty());
        let first = |keys: &[&str]| keys.iter().find_map(|key| input.text(key));
        let (category, verb, subject) = plain(name);
        let file = first(FILE);
        let mut spec = Self {
            name: name.to_owned(),
            category,
            label: titled(verb, first(subject)),
            generic_label: false,
            command: None,
            web_search_query: None,
            input_detail: None,
            fetch_url: None,
            mcp_server: None,
            mcp_tool: None,
            mcp_display_title: None,
            plan_text: None,
            paths: file.into_iter().map(str::to_owned).collect(),
            diffs: Vec::new(),
        };
        let mut change = |old: Option<&str>, new: Option<&str>| {
            spec.diffs.extend(file.zip(new).map(|(path, new)| ToolDiff {
                path: path.to_owned(),
                old_text: old.map(str::to_owned),
                new_text: new.to_owned(),
            }));
        };
        match name {
            "Read" | "FileRead" | "Write" | "FileWrite" | "Edit" | "FileEdit" | "MultiEdit"
                if file.is_some_and(is_claude_internal_plan_path) =>
            {
                spec.paths.clear();
                spec.category = ToolCategory::Think;
                spec.label = match verb {
                    "Read" => "Reviewed plan",
                    "Write" => "Drafted plan",
                    _ => "Updated plan",
                }
                .to_owned();
            }
            "Write" | "FileWrite" => change(None, text("content")),
            "NotebookEdit" => change(None, text("new_source")),
            "Edit" | "FileEdit" => change(text("old_string"), text("new_string")),
            "MultiEdit" => {
                for edit in input.list("edits").into_iter().flatten() {
                    change(edit.text("old_string"), edit.text("new_string"));
                }
            }
            "Bash" | "PowerShell" => {
                spec.category = ToolCategory::Execute;
                spec.command = owned("command");
                spec.generic_label = spec.command.is_none();
                let shown = spec.command.as_deref().unwrap_or(name);
                spec.label = collapse_windows_path_backslashes(shown).into_owned();
            }
            "Monitor" => {
                spec.command = owned("command");
                if first(subject).is_none() {
                    spec.label = titled(verb, input["ws"].text("url"));
                }
            }
            "code_execution" | "bash_code_execution" => {
                spec.command = first(subject).map(str::to_owned);
            }
            "Grep" | "Glob" => spec.input_detail = filled("pattern"),
            "ToolSearch" => spec.input_detail = filled("query"),
            "WebFetch" | "web_fetch" => {
                spec.input_detail = filled("url");
                spec.fetch_url = spec.input_detail.clone();
            }
            "WebSearch" | "web_search" => spec.web_search_query = filled("query"),
            "Task" | "Agent" => {
                spec.category = ToolCategory::Subagent;
                spec.label = owned("description").unwrap_or_else(|| "Subagent".to_owned());
            }
            "ExitPlanMode" => spec.plan_text = owned("plan"),
            "ExitWorktree" => {
                spec.category = ToolCategory::SwitchMode;
                let action = text("action").map(|action| format!(" ({action})"));
                spec.label = format!("Exit worktree{}", action.unwrap_or_default());
            }
            _ if name.starts_with("mcp__") => {
                spec.category = ToolCategory::Mcp;
                let parts = name["mcp__".len()..].split_once("__");
                let parts = parts.filter(|(server, tool)| !server.is_empty() && !tool.is_empty());
                let tool = parts.map_or(name, |(_, tool)| tool);
                spec.mcp_server = parts.map(|(server, _)| server.to_owned());
                spec.mcp_tool = Some(tool.to_owned());
                spec.mcp_display_title = filled("title");
                spec.input_detail = input.as_object().and_then(|_| compact_json(input));
                spec.generic_label = tool == name;
                spec.label = tool.to_owned();
            }
            _ if verb.is_empty() => {
                spec.generic_label = true;
                spec.label = name.to_owned();
            }
            _ => {}
        }
        let works_in_a_folder = matches!(
            name,
            "LS" | "Grep" | "Glob" | "text_editor_code_execution" | "EnterWorktree"
        );
        if works_in_a_folder && spec.paths.is_empty() {
            spec.paths.extend(owned("path"));
        }
        spec
    }
}

fn titled(verb: &str, subject: Option<&str>) -> String {
    subject
        .filter(|value| !value.trim().is_empty())
        .map_or_else(|| verb.to_owned(), |subject| format!("{verb} {subject}"))
}

fn is_claude_internal_plan_path(path: &str) -> bool {
    let plain = |path: &str| path.replace('\\', "/").to_ascii_lowercase();
    let path = plain(path);
    path.contains("/.claude/plans/")
        || std::env::var("CLAUDE_CONFIG_DIR").is_ok_and(|dir| {
            path.starts_with(&format!("{}/plans/", plain(&dir).trim_end_matches('/')))
        })
}
