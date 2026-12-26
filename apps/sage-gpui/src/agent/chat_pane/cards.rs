//! Picks the row or card of one tool call.

use gpui::{AnyElement, IntoElement as _, div};
use sage_acp_protocol::contract::SafeText;
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};

use super::artifact_card::render_inline_artifact_card;
use super::plan_card::{SwitchModeRowProps, plan_request, render_switch_mode_row};
use super::shell_card::render_shell_row;
use super::subagent_row::render_subagent_tool_item;
use super::tool_detail::{ToolRow, filled};
use super::tool_extra::render_think_row;
use super::tool_net_rows::{render_mcp_row, render_other_row, render_web_row};
use super::tool_rows::{render_file_tool_row, render_search_row};
use super::turn_items::TurnRenderCtx;

pub(super) fn opt_str<const N: usize>(value: &Option<SafeText<N>>) -> Option<&str> {
    value.as_ref().map(SafeText::as_str)
}

pub(super) fn render_tool_item(item: &ItemProjection, ctx: &TurnRenderCtx<'_>) -> AnyElement {
    let ItemContent::ToolCall {
        presentation,
        input_summary,
        output_summary,
    } = &item.content
    else {
        return div().into_any_element();
    };
    let texts = [opt_str(input_summary), opt_str(output_summary)];
    let row = ToolRow::new(item, presentation, texts, ctx);
    match presentation {
        ToolPresentation::Subagent {
            label,
            activity_id,
            origin,
            ..
        } => render_subagent_tool_item(&row, label.as_str(), activity_id.as_ref(), *origin),
        ToolPresentation::Execute { .. } => render_shell_row(presentation, &row),
        ToolPresentation::Read { resources, .. }
        | ToolPresentation::List { resources, .. }
        | ToolPresentation::Edit { resources, .. }
        | ToolPresentation::Create { resources, .. }
        | ToolPresentation::Delete { resources, .. }
        | ToolPresentation::Move { resources, .. }
        | ToolPresentation::ImageView { resources, .. } => {
            render_file_tool_row(presentation, resources.as_slice(), &row)
        }
        ToolPresentation::Search {
            label,
            query_summary,
            resources,
            match_count,
            ..
        } => {
            let (label, query) = (label.as_str(), query_summary.as_str());
            render_search_row(label, query, resources.as_slice(), *match_count, &row)
        }
        ToolPresentation::Mcp {
            server_label,
            tool_label,
            display_title,
            progress,
            ..
        } => render_inline_artifact_card(item, ctx).unwrap_or_else(|| {
            let tool = opt_str(display_title).unwrap_or(tool_label.as_str());
            render_mcp_row(server_label.as_str(), tool, opt_str(progress), &row)
        }),
        ToolPresentation::WebSearch { label, .. } => match filled(row.input) {
            Some(query) if label.as_str().eq_ignore_ascii_case("Web search") => {
                render_web_row(&format!("Web search: {query}"), &row)
            }
            _ => render_web_row(label.as_str(), &row),
        },
        ToolPresentation::Fetch { label, url, .. } => {
            let input = row.input.filter(|input| !input.trim().is_empty());
            let shown = opt_str(url).or(input).unwrap_or(label.as_str());
            render_web_row(shown, &row)
        }
        ToolPresentation::Think { label } => render_think_row(label.as_str(), &row),
        ToolPresentation::SwitchMode {
            label,
            mode_id,
            mode_label,
            plan_markdown,
        } => render_switch_mode_row(
            SwitchModeRowProps {
                id: row.id("switch"),
                label: label.as_str(),
                mode_label: opt_str(mode_label),
                mode_id: opt_str(mode_id),
                plan_markdown: opt_str(plan_markdown),
                detail: row.input,
                tool_state: item.tool_state,
                plan_decision: plan_request(ctx.turn_items, item).map(|(state, _)| state),
                action: None,
            },
            ctx.palette,
        ),
        ToolPresentation::Other { label, raw_kind } => render_inline_artifact_card(item, ctx)
            .unwrap_or_else(|| render_other_row(label.as_str(), opt_str(raw_kind), &row)),
    }
}
