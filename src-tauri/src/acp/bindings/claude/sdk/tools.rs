//! Direct typed mapping from Claude Code tool calls and results into Sage
//! presentation categories, titles, diffs, and plan entries.

use serde_json::Value;

use sage_acp_protocol::intent::{NormalizedPlanEntry, NormalizedPlanState, ToolCategory};

use crate::acp::bindings::standard_acp::sanitize::normalized_label_text;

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
        let mut plan_text = None;
        let mut generic_label = false;

        let (category, label) = match name {
            "Read" | "Write" | "Edit" | "MultiEdit"
                if file_path.is_some_and(is_claude_internal_plan_path) =>
            {
                paths.clear();
                let action = match name {
                    "Read" => "Reviewed plan",
                    "Write" => "Drafted plan",
                    _ => "Updated plan",
                };
                (ToolCategory::Think, action.to_owned())
            }
            "Read" => (ToolCategory::Read, titled("Read", file_path)),
            "Write" => {
                if let Some(d) = diff_entry(file_path, None, text("content")) {
                    diffs.push(d);
                }
                (ToolCategory::Edit, titled("Write", file_path))
            }
            "Edit" => {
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
                (ToolCategory::Execute, raw_cmd.unwrap_or(name).to_owned())
            }
            "Monitor" => {
                let cmd = text("command");
                command = cmd.map(str::to_owned);
                let target = text("description")
                    .or(cmd)
                    .or_else(|| input.pointer("/ws/url").and_then(Value::as_str));
                (ToolCategory::Execute, titled("Monitor", target))
            }
            "TaskStop" => (
                ToolCategory::Execute,
                titled("Stop task", text("task_id").or_else(|| text("shell_id"))),
            ),
            "Grep" => {
                if let Some(path) = text("path")
                    && paths.is_empty()
                {
                    paths.push(path.to_owned());
                }
                (ToolCategory::Search, titled("Search", text("pattern")))
            }
            "Glob" => {
                if let Some(path) = text("path")
                    && paths.is_empty()
                {
                    paths.push(path.to_owned());
                }
                (ToolCategory::Search, titled("Find", text("pattern")))
            }
            "ToolSearch" => (ToolCategory::Search, titled("Tool search", text("query"))),
            "WebFetch" => (ToolCategory::Fetch, titled("Fetch", text("url"))),
            "WebSearch" | "web_search" => {
                let query = text("query");
                web_search_query = query.filter(|q| !q.trim().is_empty()).map(str::to_owned);
                (ToolCategory::WebSearch, titled("Search the web for", query))
            }
            "web_fetch" => (ToolCategory::Fetch, titled("Fetch", text("url"))),
            "code_execution" | "bash_code_execution" => {
                let raw_cmd = text("command").or_else(|| text("code"));
                command = raw_cmd.map(str::to_owned);
                (ToolCategory::Execute, titled("Run code", raw_cmd))
            }
            "text_editor_code_execution" => (ToolCategory::Edit, titled("Edit", text("path"))),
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
                let label = mcp_title(name);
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
            plan_text,
            paths,
            diffs,
        }
    }
}

pub(super) fn plan_entries(name: &str, input: &Value) -> Option<Vec<NormalizedPlanEntry>> {
    if name != "TodoWrite" {
        return None;
    }
    let entries = input
        .get("todos")?
        .as_array()?
        .iter()
        .filter_map(|todo| {
            let state = match todo.get("status")?.as_str()? {
                "pending" => NormalizedPlanState::Pending,
                "in_progress" => NormalizedPlanState::InProgress,
                "completed" => NormalizedPlanState::Completed,
                "failed" => NormalizedPlanState::Failed,
                "skipped" => NormalizedPlanState::Skipped,
                _ => return None,
            };
            let content = match todo.get("activeForm").and_then(Value::as_str) {
                Some(active) if state == NormalizedPlanState::InProgress => active,
                _ => todo.get("content")?.as_str()?,
            };
            let label = normalized_label_text::<512>("planEntry", content).ok()?;
            Some(NormalizedPlanEntry { label, state })
        })
        .take(128)
        .collect::<Vec<_>>();
    Some(entries)
}

pub(super) fn result_text(content: Option<&Value>) -> Option<String> {
    match content? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let text = blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            (!text.is_empty()).then_some(text)
        }
        _ => None,
    }
}

/// Extracts admitted base64 image blocks returned inside a Claude `tool_result`
/// (for example `Read` on a PNG or browser/MCP screenshot results), capped to
/// 4 images per tool call.
pub(super) fn result_images(
    content: Option<&Value>,
) -> Vec<sage_acp_protocol::intent::NormalizedPayload> {
    use sage_acp_protocol::intent::ImageMediaType;
    let Some(Value::Array(blocks)) = content else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for block in blocks {
        if out.len() >= 4 {
            break;
        }
        if block.get("type").and_then(Value::as_str) != Some("image") {
            continue;
        }
        let Some(source) = block.get("source").and_then(Value::as_object) else {
            continue;
        };
        if source.get("type").and_then(Value::as_str) != Some("base64") {
            continue;
        }
        let media_type = match source.get("media_type").and_then(Value::as_str) {
            Some("image/png") => ImageMediaType::Png,
            Some("image/jpeg") => ImageMediaType::Jpeg,
            Some("image/webp") => ImageMediaType::Webp,
            _ => continue,
        };
        let Some(data) = source.get("data").and_then(Value::as_str) else {
            continue;
        };
        if let Ok(payload) = sage_images::admit::admit_image_parts(media_type, data) {
            out.push(payload);
        }
    }
    out
}

/// A failed command's exit status. Claude Code's Bash output carries no exit
/// field, so it is read from the result's leading `Exit code N` line alone.
pub(super) fn command_exit_code(text: &str) -> Option<i32> {
    let rest = text.strip_prefix("Exit code ")?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if !(1..=10).contains(&digits)
        || !matches!(rest.as_bytes().get(digits), None | Some(b'\n' | b'\r'))
    {
        return None;
    }
    rest[..digits]
        .parse::<i64>()
        .ok()
        .and_then(|code| i32::try_from(code).ok())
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

pub(super) fn mcp_title(name: &str) -> String {
    name.strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
        .map_or_else(
            || name.to_owned(),
            |(server, tool)| format!("{server}: {tool}"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn edit_becomes_an_edit_with_a_fragment_diff_and_location() {
        let spec = ToolSpec::from_call(
            "Edit",
            &json!({"file_path":"/w/a.rs","old_string":"a","new_string":"b"}),
        );
        assert_eq!(spec.category, ToolCategory::Edit);
        assert_eq!(spec.label, "Edit /w/a.rs");
        assert_eq!(
            spec.diffs,
            vec![ToolDiff {
                path: "/w/a.rs".into(),
                old_text: Some("a".into()),
                new_text: "b".into(),
            }]
        );
        assert_eq!(spec.paths, ["/w/a.rs"]);
    }

    #[test]
    fn write_is_a_created_file_diff() {
        let spec = ToolSpec::from_call("Write", &json!({"file_path":"/w/n.txt","content":"x\n"}));
        assert_eq!(spec.diffs[0].old_text, None);
        assert_eq!(spec.diffs[0].new_text, "x\n");
    }

    #[test]
    fn bash_title_is_the_command_and_subagents_map_cleanly() {
        let bash = ToolSpec::from_call("Bash", &json!({"command":"ls -la"}));
        assert_eq!(bash.category, ToolCategory::Execute);
        assert_eq!(bash.label, "ls -la");
        assert_eq!(bash.command.as_deref(), Some("ls -la"));

        let task = ToolSpec::from_call("Task", &json!({"description":"Map the code"}));
        assert_eq!(task.category, ToolCategory::Subagent);
        assert_eq!(task.label, "Map the code");
    }

    #[test]
    fn mcp_tools_name_their_server() {
        let spec = ToolSpec::from_call("mcp__github__get_issue", &json!({}));
        assert_eq!(spec.category, ToolCategory::Mcp);
        assert_eq!(spec.label, "github: get_issue");
    }

    #[test]
    fn newer_claude_tools_map_to_structured_categories_and_titles() {
        let cases = [
            (
                "TaskStop",
                json!({"task_id": "t-42"}),
                ToolCategory::Execute,
                "Stop task t-42",
            ),
            (
                "Monitor",
                json!({"description": "Watch build logs", "command": "tail -f build.log"}),
                ToolCategory::Execute,
                "Monitor Watch build logs",
            ),
            (
                "TaskCreate",
                json!({"subject": "Verify tests"}),
                ToolCategory::Edit,
                "Create task Verify tests",
            ),
            (
                "TaskUpdate",
                json!({"taskId": "1", "status": "completed"}),
                ToolCategory::Edit,
                "Update task 1",
            ),
            ("TaskList", json!({}), ToolCategory::Read, "List tasks"),
            (
                "TaskGet",
                json!({"taskId": "7"}),
                ToolCategory::Read,
                "Read task 7",
            ),
            (
                "EnterPlanMode",
                json!({}),
                ToolCategory::SwitchMode,
                "Enter plan mode",
            ),
            (
                "EnterWorktree",
                json!({"name": "feature-x"}),
                ToolCategory::SwitchMode,
                "Enter worktree feature-x",
            ),
            (
                "ExitWorktree",
                json!({"action": "keep"}),
                ToolCategory::SwitchMode,
                "Exit worktree (keep)",
            ),
            (
                "Skill",
                json!({"skill": "code-review"}),
                ToolCategory::Extension,
                "Run skill code-review",
            ),
            (
                "ToolSearch",
                json!({"query": "select:ExitPlanMode"}),
                ToolCategory::Search,
                "Tool search select:ExitPlanMode",
            ),
            (
                "Workflow",
                json!({"name": "deep-research"}),
                ToolCategory::Extension,
                "Run workflow deep-research",
            ),
            (
                "CronCreate",
                json!({"cron": "*/5 * * * *"}),
                ToolCategory::Execute,
                "Schedule task */5 * * * *",
            ),
            (
                "CronDelete",
                json!({"id": "c-1"}),
                ToolCategory::Delete,
                "Delete scheduled task c-1",
            ),
            (
                "CronList",
                json!({}),
                ToolCategory::Read,
                "List scheduled tasks",
            ),
            (
                "ProposeGoal",
                json!({"condition": "tests pass"}),
                ToolCategory::SwitchMode,
                "Propose goal tests pass",
            ),
        ];
        for (name, input, expected_cat, expected_label) in cases {
            let spec = ToolSpec::from_call(name, &input);
            assert_eq!(spec.category, expected_cat, "{name}");
            assert_eq!(spec.label, expected_label, "{name}");
            assert!(!spec.generic_label, "{name} should not be generic");
        }
    }

    #[test]
    fn todo_write_shows_the_active_form_of_the_running_item() {
        let entries = plan_entries(
            "TodoWrite",
            &json!({"todos":[
                {"content":"Write tests","activeForm":"Writing tests","status":"in_progress"},
                {"content":"Ship","activeForm":"Shipping","status":"pending"}
            ]}),
        )
        .unwrap();
        assert_eq!(entries[0].label.as_str(), "Writing tests");
        assert_eq!(entries[0].state, NormalizedPlanState::InProgress);
        assert_eq!(entries[1].label.as_str(), "Ship");
        assert_eq!(entries[1].state, NormalizedPlanState::Pending);
        assert!(plan_entries("Read", &json!({})).is_none());
    }

    #[test]
    fn result_text_joins_text_blocks_only() {
        let content =
            json!([{"type":"text","text":"a"},{"type":"image"},{"type":"text","text":"b"}]);
        assert_eq!(result_text(Some(&content)).as_deref(), Some("a\nb"));
        assert_eq!(result_text(Some(&json!("plain"))).as_deref(), Some("plain"));
        assert_eq!(result_text(Some(&json!([]))), None);
    }

    #[test]
    fn only_a_leading_exit_code_line_names_the_exit_status() {
        assert_eq!(command_exit_code("Exit code 3\nboom"), Some(3));
        assert_eq!(command_exit_code("Exit code 127"), Some(127));
        assert_eq!(command_exit_code("Exit code 1\r\nfailed"), Some(1));
        for text in [
            "boom\nExit code 3",
            " Exit code 3",
            "Exit code 3 and more",
            "Exit code -1",
            "Exit code \nx",
            "Exit code 99999999999",
            "Exit code 4294967295",
        ] {
            assert_eq!(command_exit_code(text), None, "{text:?}");
        }
    }
}
