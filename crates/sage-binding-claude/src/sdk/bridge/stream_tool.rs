use sage_acp_core::MessageFields;
use serde_json::Value;

use super::{BridgeEvent, BridgeToolFinish, Inbound, SdkBridge, ToolStart, inbound::called_tool};
use crate::sdk::tools_result::{extract_web_sources, finish_exit_code, result_images, result_text};
use sage_acp_protocol::intent::{ToolCategory, WebSource};
use sage_core::limits::DIFF_SIDE_BYTES_MAX;

impl SdkBridge {
    pub(super) fn stream_tool_block_start(&mut self, event: &Value, inbound: &mut Inbound) {
        let block = &event["content_block"];
        let Some((id, name)) = called_tool(block).filter(|_| {
            matches!(
                block.text("type"),
                Some("tool_use" | "server_tool_use" | "mcp_tool_use")
            )
        }) else {
            return;
        };
        let streamable = matches!(
            name.as_str(),
            "Read"
                | "FileRead"
                | "NotebookRead"
                | "Write"
                | "FileWrite"
                | "Edit"
                | "FileEdit"
                | "MultiEdit"
                | "NotebookEdit"
                | "Bash"
                | "PowerShell"
                | "Grep"
                | "Glob"
                | "LS"
                | "ToolSearch"
                | "WebFetch"
                | "web_fetch"
                | "WebSearch"
                | "web_search"
                | "Skill"
                | "AskUserQuestion"
                | "EnterPlanMode"
                | "ExitPlanMode"
        ) || name.starts_with("mcp__");
        if streamable && !self.tools.contains_key(id) && !self.subagents.contains_key(id) {
            inbound.push(BridgeEvent::ToolStart(ToolStart {
                id: id.to_owned(),
                name,
                input: block.get("input").cloned().unwrap_or(Value::Null),
                ..ToolStart::default()
            }));
        }
    }

    pub(super) fn tool_progress(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let Some(id) = sdk
            .text("tool_use_id")
            .filter(|id| self.tools.contains_key(*id))
        else {
            return;
        };
        let output = ["output", "stdout", "stderr", "content"]
            .into_iter()
            .find_map(|key| sdk.get(key))
            .and_then(|output| result_text(Some(output)))
            .filter(|text| !text.trim().is_empty());
        let progress = sdk
            .get("progress")
            .or_else(|| sdk.get("description"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                sdk.get("elapsed_time_seconds")
                    .and_then(Value::as_f64)
                    .filter(|secs| secs.is_finite() && *secs >= 1.0)
                    .map(|secs| format!("Running ({}s)", secs.floor() as u64))
            });
        if output.is_some() || progress.is_some() {
            inbound.push(BridgeEvent::ToolProgress {
                id: id.to_owned(),
                output,
                progress,
            });
        }
    }

    pub(super) fn server_tool_result(&mut self, block: &Value, inbound: &mut Inbound) {
        let Some(id) = block.text("tool_use_id") else {
            return;
        };
        let Some((name, category)) = self.tools.remove(id) else {
            return;
        };
        let content = block.get("content");
        let failed = block.flag("is_error") == Some(true)
            || content
                .and_then(|c| c.get("type"))
                .and_then(Value::as_str)
                .is_some_and(|t| t.ends_with("_error"));
        let text = result_text(content).or_else(|| {
            content
                .and_then(|c| c.get("stdout").or_else(|| c.get("error_code")))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        let exit_code = content
            .and_then(|c| c.get("return_code"))
            .and_then(Value::as_i64)
            .and_then(|code| i32::try_from(code).ok())
            .or_else(|| finish_exit_code(&name, category, failed, false, text.as_deref()));
        inbound.push(BridgeEvent::ToolFinish(Box::new(BridgeToolFinish {
            id: id.to_owned(),
            failed,
            exit_code,
            images: result_images(content),
            web_sources: web_sources(category, content, None, text.as_deref()),
            text,
            ..BridgeToolFinish::default()
        })));
    }

    pub(super) fn tool_results(&mut self, sdk: &Value, inbound: &mut Inbound) {
        for block in sdk["message"].list("content").into_iter().flatten() {
            if block.text("type") != Some("tool_result") {
                continue;
            }
            let Some(id) = block.text("tool_use_id") else {
                continue;
            };
            let failed = block.flag("is_error") == Some(true);
            let status = if failed { "failed" } else { "completed" };
            if self.subagents.contains_key(id) {
                let text = result_text(block.get("content"));
                if !self.keeps_open_after_launch(id, sdk.get("tool_use_result"), text.as_deref()) {
                    let outcome = super::ChildOutcome::settled(Some(status));
                    self.end_child(id, outcome, text, inbound);
                }
                continue;
            }
            if self.task_result(id, failed, &sdk["tool_use_result"], inbound) {
                continue;
            }
            let Some((name, category)) = self.tools.remove(id) else {
                continue;
            };
            if failed && self.interrupted {
                continue;
            }
            let content = block.get("content");
            let output = &sdk["tool_use_result"];
            let raw_text = result_text(content);
            let is_edit = matches!(category, ToolCategory::Edit | ToolCategory::Create);
            let edited = !failed && is_edit;
            let original_file = output
                .text("originalFile")
                .filter(|text| edited && text.len() <= DIFF_SIDE_BYTES_MAX);
            let background = output.text("backgroundTaskId").is_some();
            inbound.push(BridgeEvent::ToolFinish(Box::new(BridgeToolFinish {
                id: id.to_owned(),
                failed,
                is_create: edited && output.text("type") == Some("create"),
                exit_code: finish_exit_code(
                    &name,
                    category,
                    failed,
                    background,
                    raw_text.as_deref(),
                ),
                original_file: original_file.map(str::to_owned),
                images: result_images(content),
                web_sources: web_sources(category, content, Some(output), raw_text.as_deref()),
                text: raw_text.filter(|_| failed || !is_edit),
            })));
        }
    }
}

fn web_sources(
    category: ToolCategory,
    content: Option<&Value>,
    output: Option<&Value>,
    text: Option<&str>,
) -> Vec<WebSource> {
    if category == ToolCategory::WebSearch {
        extract_web_sources(content, output, text)
    } else {
        Vec::new()
    }
}
