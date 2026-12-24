use std::collections::BTreeSet;

use gpui::Context;

use super::code_options::shows_side_by_side;
use super::diff_model::PreparedDiff;
use super::diff_tab::DiffTabView;

const MAX_DIFF_LINES: usize = 2_000;

impl DiffTabView {
    pub(super) fn follow_layout(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let side_by_side = shows_side_by_side(&state.editor_settings);
        let shares_window = state.has_two_editor_sides();
        if std::mem::replace(&mut self.side_by_side_setting, side_by_side) != side_by_side
            && self.split_mode != side_by_side
        {
            self.toggle_side_by_side(cx);
        }
        if std::mem::replace(&mut self.shares_window, shares_window) != shares_window
            && self.split_mode
        {
            self.surface.selected_row = None;
            self.rebuild_prepared();
        }
    }

    pub(super) fn toggle_side_by_side(&mut self, cx: &mut Context<Self>) {
        self.split_mode = !self.split_mode;
        self.surface.reset_interaction();
        self.rebuild_prepared();
        cx.notify();
    }

    pub(super) fn rebuild_prepared(&mut self) {
        let diff = self.diff.as_ref().and_then(|diff| diff.as_ref().ok());
        let diff = diff.filter(|diff| !diff.binary && !diff.hunks.is_empty());
        let split_mode = self.split_mode && !self.shares_window;
        let build = |open_folds: &BTreeSet<u32>| {
            diff.map(|diff| {
                PreparedDiff::build_folded(diff, split_mode, MAX_DIFF_LINES, open_folds)
            })
        };
        let mut prepared = build(&self.surface.open_folds);
        let comment = self.surface.comment.as_ref();
        if let Some(fold) = comment
            .zip(prepared.as_ref())
            .and_then(|(c, p)| c.hidden_in(p))
        {
            self.surface.open_folds.insert(fold);
            prepared = build(&self.surface.open_folds);
        }
        self.surface.set_prepared(prepared);
    }
}
