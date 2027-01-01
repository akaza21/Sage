use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Stateful,
    Styled as _, div, px,
};
use gpui_component::{Icon, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::contract::SageItemId;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection};
use sage_ui_model::TurnViewModel;

use super::super::approval::is_plan_approval_card;
use super::super::artifact_card::is_hoisted_artifact_card_item;
use super::super::display_prefs::{
    is_working_item_visible, latest_working_item_preview, should_collapse_turn_work,
    turn_work_summary_label,
};
use super::super::folds::{flip, fold_body, fold_header, folds};
use super::super::format::resolved_turn_work_bounds;
use super::super::plan_card::{
    is_persistent_plan_card_item, is_redundant_plan_draft_item, render_plan_user_feedback_note,
};
use super::super::proposed_plan::render_proposed_plan;
use super::super::subagent_group::is_grouped_subagent_item;
use super::super::tool_families::group_tool_runs;
use super::super::tool_groups::render_tool_group;
use super::super::turn_ctx::TurnRenderCtx;
use super::super::turn_items::render_working_item;
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::fold_icon;

pub(super) struct TurnWork<'a> {
    pub vm: &'a TurnViewModel,
    pub ctx: &'a TurnRenderCtx<'a>,
    pub by_id: &'a HashMap<&'a str, (usize, &'a ItemProjection)>,
}

#[derive(Default)]
pub(super) struct RenderedTurnWork {
    pub before_answer: Vec<AnyElement>,
    pub after_answer: Vec<AnyElement>,
    pub shows_progress: bool,
}

struct WorkFold<'a> {
    key: String,
    items: Vec<(usize, &'a ItemProjection)>,
    started_at: i64,
}

impl<'a> TurnWork<'a> {
    pub(super) fn render(&self) -> RenderedTurnWork {
        let (vm, ctx) = (self.vm, self.ctx);
        let folds = self.folds_work();
        let items = ctx.turn.items.as_slice();
        let has_plan_card = items.iter().any(is_persistent_plan_card_item);
        let answer_idx = vm
            .final_answer_id
            .as_ref()
            .and_then(|id| self.by_id.get(id.as_str()))
            .map(|&(idx, _)| idx);
        let always_visible: HashSet<&SageItemId> = vm.always_visible_item_ids.iter().collect();
        let turn_key = format!(
            "{}-turn-{}",
            self.ctx.pane_ref.slot.tag(),
            self.ctx.turn.id.as_str()
        );
        let find_expanded =
            self.ctx.pane_ref.find.opened_turn.as_deref() == Some(turn_key.as_str());
        let (turn_start, turn_end) =
            resolved_turn_work_bounds(self.ctx.turn, sage_core::time::now_millis());
        let mut fold = WorkFold {
            key: turn_key.clone(),
            items: Vec::new(),
            started_at: turn_start,
        };
        let mut out = RenderedTurnWork::default();
        let hides_plan = self.awaits_plan_approval();
        let mut working: Vec<_> = vm
            .working_item_ids
            .iter()
            .chain(&vm.plan_item_id)
            .filter(|id| vm.final_answer_id.as_ref() != Some(*id))
            .filter_map(|id| self.by_id.get(id.as_str()).copied())
            .filter(|(_, item)| {
                if is_persistent_plan_card_item(item) {
                    return !hides_plan;
                }
                is_working_item_visible(item, ctx.transcript_display)
                    && !(has_plan_card && is_redundant_plan_draft_item(item))
                    && !(folds && is_hoisted_artifact_card_item(item))
                    && !(!ctx.read_only && is_grouped_subagent_item(item))
            })
            .collect();
        working.sort_by_key(|&(idx, _)| idx);
        for (idx, item) in working {
            let is_plan = is_persistent_plan_card_item(item);
            if !is_plan && !always_visible.contains(&item.id) {
                fold.items.push((idx, item));
                continue;
            }
            let still_runs = |(_, item): &mut (usize, &ItemProjection)| {
                vm.running && item.tool_state.is_some_and(|state| !state.is_terminal())
            };
            let next = WorkFold {
                key: format!("{turn_key}-{}", item.id.as_str()),
                items: fold.items.extract_if(.., still_runs).collect(),
                started_at: item.created_at,
            };
            let before = std::mem::replace(&mut fold, next);
            self.push_fold(before, item.created_at, false, find_expanded, &mut out);
            let nodes = if answer_idx.is_some_and(|answer| idx > answer) {
                &mut out.after_answer
            } else {
                &mut out.before_answer
            };
            if is_plan {
                nodes.extend(self.render_plan(idx, item));
            } else {
                nodes.push(self.render_item(idx, item));
            }
        }
        self.push_fold(fold, turn_end, vm.running, find_expanded, &mut out);
        out
    }

    fn awaits_plan_approval(&self) -> bool {
        self.ctx.turn.items.as_slice().iter().any(|item| {
            matches!(
                &item.content,
                ItemContent::PermissionRequest {
                    state: ServerRequestState::Received | ServerRequestState::Asked,
                    is_plan_approval,
                    summary,
                    ..
                } if is_plan_approval_card(*is_plan_approval, summary.as_str())
            )
        })
    }

    fn render_plan(&self, idx: usize, item: &ItemProjection) -> Vec<AnyElement> {
        if let Some(plan) = render_proposed_plan(item, self.ctx) {
            return vec![plan];
        }
        let note = render_plan_user_feedback_note(self.ctx.turn, item, self.ctx.palette);
        [self.render_item(idx, item)]
            .into_iter()
            .chain(note)
            .collect()
    }

    fn folds_work(&self) -> bool {
        !self.ctx.read_only && should_collapse_turn_work(self.ctx.transcript_display)
    }

    fn push_fold(
        &self,
        fold: WorkFold<'a>,
        ended_at: i64,
        running: bool,
        find_expanded: bool,
        out: &mut RenderedTurnWork,
    ) {
        if fold.items.is_empty() {
            return;
        }
        let folds = self.folds_work();
        out.shows_progress = folds && running;
        let nodes = if out.after_answer.is_empty() {
            &mut out.before_answer
        } else {
            &mut out.after_answer
        };
        if !folds {
            nodes.extend(self.render_fold_items(&fold.items));
            return;
        }
        let expanded = find_expanded || self.ctx.pane_ref.expanded_turns.contains(&fold.key);
        let label = turn_work_summary_label(running, fold.started_at, ended_at, fold.items.len());
        let body = if expanded {
            let items = self.render_fold_items(&fold.items);
            Some(v_flex().gap(px(8.0)).children(items))
        } else {
            let items: Vec<_> = fold.items.iter().map(|&(_, item)| item).collect();
            let latest = latest_working_item_preview(&items, self.ctx.transcript_display);
            latest.filter(|_| running).map(|latest| {
                let selector = format!("turn-work-preview-{}", self.ctx.turn.id.as_str());
                div()
                    .debug_selector(|| selector)
                    .truncate()
                    .text_size(ui_px(12.0))
                    .text_color(self.ctx.palette.text_muted)
                    .child(latest)
            })
        };
        let group = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(4.0))
            .child(self.render_fold_header(fold.key, label, expanded, running))
            .children(body.map(|body| fold_body(body, self.ctx.palette.hairline)));
        nodes.push(group.into_any_element());
    }

    fn render_fold_header(
        &self,
        key: String,
        label: String,
        open: bool,
        running: bool,
    ) -> Stateful<Div> {
        let palette = self.ctx.palette;
        let (icon_color, text_color) = if running {
            let wave = 0.5 + 0.5 * (self.ctx.shimmer_phase * std::f32::consts::TAU).sin();
            let text_color = palette.text_secondary.opacity(0.7 + 0.3 * wave);
            (palette.accent, text_color)
        } else {
            (palette.text_muted, palette.text_muted)
        };
        let state = if open { "open" } else { "closed" };
        let selector = format!("turn-work-hdr:{state}:{label}");
        let header = fold_header(&key)
            .debug_selector(|| selector)
            .child(
                Icon::new(AssetIcon::Wrench)
                    .size(px(13.5))
                    .text_color(icon_color),
            )
            .child(
                div()
                    .text_size(ui_px(12.5))
                    .text_color(text_color)
                    .child(label),
            )
            .child(fold_icon(open).size(px(11.0)).text_color(palette.text_dim));
        folds(header, key, self.ctx.pane, palette, |pane, key| {
            flip(&mut pane.expanded_turns, key);
        })
    }

    fn render_fold_items(&self, items: &[(usize, &ItemProjection)]) -> Vec<AnyElement> {
        let rollups = self.vm.tool_rollups.iter().enumerate();
        let rollup_by_item: HashMap<&SageItemId, usize> = rollups
            .flat_map(|(idx, rollup)| rollup.item_ids.iter().map(move |id| (id, idx)))
            .collect();
        let mut last_rollup = None;
        let mut nodes = Vec::new();
        for &(idx, item) in items {
            match rollup_by_item.get(&item.id) {
                None => nodes.push(self.render_item(idx, item)),
                Some(&rollup) if last_rollup.replace(rollup) != Some(rollup) => {
                    nodes.extend(
                        self.render_rollup(rollup, items)
                            .map(|rows| rows.into_any_element()),
                    );
                }
                Some(_) => {}
            }
        }
        nodes
    }

    fn render_rollup(&self, idx: usize, shown: &[(usize, &ItemProjection)]) -> Option<Div> {
        let (ctx, rollup) = (self.ctx, &self.vm.tool_rollups[idx]);
        let (folds, turn_id) = (self.folds_work(), self.ctx.turn.id.as_str());
        let items = shown.iter().map(|&(_, item)| item);
        let items = items.filter(|item| rollup.item_ids.contains(&item.id));
        let items = items
            .filter(|item| !(folds && is_hoisted_artifact_card_item(item)))
            .filter(|item| ctx.read_only || !is_grouped_subagent_item(item));
        let items: Vec<_> = items.collect();
        let key = format!("{}-{turn_id}-r{idx}", ctx.pane_ref.slot.tag());
        let groups = group_tool_runs(&items).into_iter().enumerate();
        let groups = groups.map(|(nth, group)| {
            render_tool_group(format!("{key}-g{nth}"), &group, rollup.live, ctx)
        });
        (!items.is_empty()).then(|| v_flex().gap(px(3.0)).children(groups))
    }

    fn render_item(&self, idx: usize, item: &ItemProjection) -> AnyElement {
        let hl = self
            .ctx
            .pane_ref
            .highlight_for(idx, self.ctx.active_find, self.ctx.find_query);
        let live = self.vm.running && !item.lifecycle.is_terminal();
        render_working_item(item, live, self.ctx, hl)
    }
}
