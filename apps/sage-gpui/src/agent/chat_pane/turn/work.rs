use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, Entity, IntoElement, ParentElement, Styled, px};
use gpui_component::{h_flex, v_flex};
use sage_acp_protocol::contract::SageItemId;
use sage_acp_store::{ItemProjection, TurnProjection};
use sage_ui_model::TurnViewModel;

use super::super::ChatPane;
use super::super::artifact_card::is_hoisted_artifact_card_item;
use super::super::display_prefs::{
    is_working_item_visible, latest_working_item_preview, render_collapsed_turn_header,
    render_live_work_preview, should_collapse_turn_work, turn_work_summary_label,
};
use super::super::format::resolved_turn_work_bounds;
use super::super::plan_card::{is_persistent_plan_card_item, is_redundant_plan_draft_item};
use super::super::rollup::{RollupRenderCtx, render_rollup};
use super::super::turn_items::{TurnRenderCtx, render_working_item};
use crate::theme::SagePalette;

pub(super) struct TurnWork<'a> {
    pub pane_ref: &'a ChatPane,
    pub vm: &'a TurnViewModel,
    pub turn: &'a TurnProjection,
    pub ctx: &'a TurnRenderCtx<'a>,
    pub by_id: &'a HashMap<&'a str, (usize, &'a ItemProjection)>,
    pub palette: &'a SagePalette,
    pub pane: &'a Entity<ChatPane>,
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
        let has_plan_card = self
            .turn
            .items
            .as_slice()
            .iter()
            .any(is_persistent_plan_card_item);
        let answer_idx = vm
            .final_answer_id
            .as_ref()
            .and_then(|id| self.by_id.get(id.as_str()))
            .map(|&(idx, _)| idx);
        let always_visible: HashSet<&SageItemId> = vm.always_visible_item_ids.iter().collect();
        let turn_key = format!(
            "{}-turn-{}",
            self.pane_ref.slot.tag(),
            self.turn.id.as_str()
        );
        let find_expanded =
            self.pane_ref.find_temp_expanded_turn.as_deref() == Some(turn_key.as_str());
        let (turn_start, turn_end) =
            resolved_turn_work_bounds(self.turn, sage_core::time::now_millis());
        let mut fold = WorkFold {
            key: turn_key.clone(),
            items: Vec::new(),
            started_at: turn_start,
        };
        let mut out = RenderedTurnWork::default();
        let working = vm
            .working_item_ids
            .iter()
            .filter(|id| vm.final_answer_id.as_ref() != Some(*id))
            .filter_map(|id| self.by_id.get(id.as_str()).copied())
            .filter(|(_, item)| {
                is_working_item_visible(item, ctx.transcript_display)
                    && !is_persistent_plan_card_item(item)
                    && !(has_plan_card && is_redundant_plan_draft_item(item))
                    && !(folds && is_hoisted_artifact_card_item(item))
            });
        for (idx, item) in working {
            if !always_visible.contains(&item.id) {
                fold.items.push((idx, item));
                continue;
            }
            let next = WorkFold {
                key: format!("{turn_key}-{}", item.id.as_str()),
                items: Vec::new(),
                started_at: item.created_at,
            };
            let before = std::mem::replace(&mut fold, next);
            self.push_fold(before, item.created_at, false, find_expanded, &mut out);
            let node = self.render_item(idx, item);
            if answer_idx.is_some_and(|answer| idx > answer) {
                out.after_answer.push(node);
            } else {
                out.before_answer.push(node);
            }
        }
        self.push_fold(fold, turn_end, vm.running, find_expanded, &mut out);
        out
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
        let ctx = self.ctx;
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
        let expanded = find_expanded || self.pane_ref.expanded_turns.contains(&fold.key);
        let label = turn_work_summary_label(running, fold.started_at, ended_at, fold.items.len());
        let mut group =
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(4.0))
                .child(render_collapsed_turn_header(
                    fold.key,
                    label,
                    expanded,
                    running,
                    ctx.shimmer_phase,
                    self.pane,
                    self.palette,
                ));
        if expanded {
            let inner = v_flex()
                .flex_1()
                .min_w_0()
                .pl(px(13.5))
                .border_l_1()
                .border_color(self.palette.hairline)
                .gap(px(8.0))
                .children(self.render_fold_items(&fold.items));
            group = group.child(h_flex().w_full().min_w_0().pl(px(10.5)).child(inner));
        } else if running {
            let items: Vec<&ItemProjection> = fold.items.iter().map(|&(_, item)| item).collect();
            if let Some(preview) = latest_working_item_preview(&items, ctx.transcript_display) {
                group = group.child(render_live_work_preview(
                    self.turn.id.as_str(),
                    preview,
                    self.palette,
                ));
            }
        }
        nodes.push(group.into_any_element());
        if !expanded {
            let subagents = &self.pane_ref.subagent_ctx;
            nodes.extend(
                fold.items
                    .iter()
                    .filter(|(_, item)| subagents.is_pending_spawn_approval_item(item))
                    .map(|&(idx, item)| self.render_item(idx, item)),
            );
        }
    }

    fn render_fold_items(&self, items: &[(usize, &ItemProjection)]) -> Vec<AnyElement> {
        let ctx = self.ctx;
        let rollup_by_item: HashMap<&SageItemId, usize> = self
            .vm
            .tool_rollups
            .iter()
            .enumerate()
            .flat_map(|(idx, rollup)| rollup.item_ids.iter().map(move |id| (id, idx)))
            .collect();
        let rollup_ctx = RollupRenderCtx {
            chat_id: ctx.chat_id,
            harness_brand: ctx.harness_brand,
            shimmer_phase: ctx.shimmer_phase,
            transcript_display: ctx.transcript_display,
            turn_items: self.turn.items.as_slice(),
            artifact_ctx: &ctx.artifact_ctx,
            exclude_hoisted_artifacts: self.folds_work(),
        };
        let mut last_rollup = None;
        let mut nodes = Vec::new();
        for &(idx, item) in items {
            let rollup_idx = rollup_by_item.get(&item.id).copied();
            let Some(rollup_idx) = rollup_idx else {
                nodes.push(self.render_item(idx, item));
                continue;
            };
            if last_rollup.replace(rollup_idx) == Some(rollup_idx) {
                continue;
            }
            let (slot_tag, turn_id) = (self.pane_ref.slot.tag(), self.turn.id.as_str());
            nodes.extend(render_rollup(
                self.pane_ref,
                &format!("{slot_tag}-{turn_id}-r{rollup_idx}"),
                &self.vm.tool_rollups[rollup_idx],
                self.by_id,
                &rollup_ctx,
                self.palette,
                self.pane,
            ));
        }
        nodes
    }

    fn render_item(&self, idx: usize, item: &ItemProjection) -> AnyElement {
        let hl = self
            .pane_ref
            .highlight_for(idx, self.ctx.active_find, self.ctx.find_query);
        render_working_item(
            self.pane_ref,
            item,
            self.vm.running && !item.lifecycle.is_terminal(),
            self.ctx,
            hl,
            self.palette,
            self.pane,
        )
    }
}
