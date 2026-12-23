use serde_json::Value;

use super::{BridgeEvent, BridgeToolFinish, Inbound, SdkBridge};
use crate::sdk::tools_result::{extract_web_sources, finish_exit_code, result_images, result_text};
use sage_acp_protocol::intent::ToolCategory;
use sage_core::limits::DIFF_SIDE_BYTES_MAX;

impl SdkBridge {
    pub(super) fn stream_tool_block_start(&mut self, event: &Value, inbound: &mut Inbound) {
        let block = &event["content_block"];
        let kind = block.get("type").and_then(Value::as_str);
        if !matches!(kind, Some("tool_use" | "server_tool_use" | "mcp_tool_use")) {
            return;
        }
        let (Some(id), Some(raw_name)) = (
            block.get("id").and_then(Value::as_str),
            block.get("name").and_then(Value::as_str),
        ) else {
            return;
        };
        let name = match (kind, block.get("server_name").and_then(Value::as_str)) {
            (Some("mcp_tool_use"), Some(server))
                if !server.is_empty() && !raw_name.starts_with("mcp__") =>
            {
                format!("mcp__{server}__{raw_name}")
            }
            _ => raw_name.to_owned(),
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
            inbound.events.push(BridgeEvent::ToolStart {
                id: id.to_owned(),
                name,
                input: block.get("input").cloned().unwrap_or(Value::Null),
                display_title: None,
                asked_again: false,
            });
        }
    }

    pub(super) fn tool_progress(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let Some(id) = sdk.get("tool_use_id").and_then(Value::as_str) else {
            return;
        };
        if !self.tools.contains_key(id) {
            return;
        }
        let output = sdk
            .get("output")
            .or_else(|| sdk.get("stdout"))
            .or_else(|| sdk.get("stderr"))
            .or_else(|| sdk.get("content"))
            .and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| result_text(Some(v)))
            })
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
            inbound.events.push(BridgeEvent::ToolProgress {
                id: id.to_owned(),
                output,
                progress,
            });
        }
    }

    pub(super) fn server_tool_result(&mut self, block: &Value, inbound: &mut Inbound) {
        let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
            return;
        };
        let Some((name, category)) = self.tools.remove(id) else {
            return;
        };
        let content = block.get("content");
        let failed = block.get("is_error").and_then(Value::as_bool) == Some(true)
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
        let images = result_images(content);
        let exit_code = content
            .and_then(|c| c.get("return_code"))
            .and_then(Value::as_i64)
            .and_then(|code| i32::try_from(code).ok())
            .or_else(|| finish_exit_code(&name, category, failed, false, text.as_deref()));
        let web_sources = if category == ToolCategory::WebSearch {
            extract_web_sources(content, None, text.as_deref())
        } else {
            Vec::new()
        };
        inbound
            .events
            .push(BridgeEvent::ToolFinish(Box::new(BridgeToolFinish {
                id: id.to_owned(),
                name,
                failed,
                is_create: false,
                text,
                exit_code,
                original_file: None,
                images,
                web_sources,
            })));
    }

    pub(super) fn tool_results(&mut self, sdk: &Value, inbound: &mut Inbound) {
        for block in sdk["message"]
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
            let status = if failed { "failed" } else { "completed" };
            if self.subagents.contains_key(id) {
                let text = result_text(block.get("content"));
                if !self.keeps_open_after_launch(id, sdk.get("tool_use_result"), text.as_deref()) {
                    let outcome = super::ChildOutcome::settled(Some(status));
                    self.end_child(id, outcome, text, inbound);
                }
                continue;
            }
            if self.task_result(id, failed, sdk.get("tool_use_result"), inbound) {
                continue;
            }
            let Some((name, category)) = self.tools.remove(id) else {
                continue;
            };
            if failed && self.interrupted {
                continue;
            }
            let raw_text = result_text(block.get("content"));
            let images = result_images(block.get("content"));
            let is_edit = matches!(category, ToolCategory::Edit | ToolCategory::Create);
            let is_create = !failed
                && is_edit
                && sdk.pointer("/tool_use_result/type").and_then(Value::as_str) == Some("create");
            let original_file = (!failed && is_edit)
                .then(|| {
                    sdk.pointer("/tool_use_result/originalFile")
                        .and_then(Value::as_str)
                        .filter(|text| text.len() <= DIFF_SIDE_BYTES_MAX)
                        .map(str::to_owned)
                })
                .flatten();
            let background = sdk
                .pointer("/tool_use_result/backgroundTaskId")
                .and_then(Value::as_str)
                .is_some();
            let exit_code =
                finish_exit_code(&name, category, failed, background, raw_text.as_deref());
            let web_sources = if category == ToolCategory::WebSearch {
                extract_web_sources(
                    block.get("content"),
                    sdk.get("tool_use_result"),
                    raw_text.as_deref(),
                )
            } else {
                Vec::new()
            };
            let text = raw_text.filter(|_| failed || !is_edit);
            inbound
                .events
                .push(BridgeEvent::ToolFinish(Box::new(BridgeToolFinish {
                    id: id.to_owned(),
                    name,
                    failed,
                    is_create,
                    text,
                    exit_code,
                    original_file,
                    images,
                    web_sources,
                })));
        }
    }
}
