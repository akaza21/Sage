use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::SystemTime,
};

use sage_acp_protocol::file_diff::line_change_counts;

const KEPT_EDITS: usize = 64;
const KEPT_BYTES: usize = 4 * 1024 * 1024;

static REPORTED: Mutex<VecDeque<ReportedEdit>> = Mutex::new(VecDeque::new());

#[derive(Clone)]
pub(crate) struct ReportedEdit {
    pub(crate) session: String,
    pub(crate) root: PathBuf,
    pub(crate) path: String,
    pub(crate) old_text: String,
    pub(crate) new_text: String,
    pub(crate) at: SystemTime,
}

impl ReportedEdit {
    fn bytes(&self) -> usize {
        self.old_text.len() + self.new_text.len()
    }

    fn applied_to(&self, text: &str) -> Option<String> {
        let is_windows = text.contains("\r\n");
        let [old, new] = [&self.old_text, &self.new_text].map(|part| {
            let part = part.replace("\r\n", "\n");
            if is_windows {
                part.replace('\n', "\r\n")
            } else {
                part
            }
        });
        if old == text {
            return Some(new);
        }
        let is_once = |part: &str| !part.is_empty() && text.matches(part).count() == 1;
        if is_once(&old) {
            return Some(text.replacen(&old, &new, 1));
        }
        let (old, new) = around_the_change(&old, &new);
        is_once(&old).then(|| text.replacen(&old, &new, 1))
    }
}

fn around_the_change(old: &str, new: &str) -> (String, String) {
    let [old, new] = [old, new].map(|text| text.split_inclusive('\n').collect::<Vec<_>>());
    let shorter = old.len().min(new.len());
    let pairs = old.iter().zip(&new);
    let above = pairs.take_while(|(old, new)| old == new).count();
    let pairs = old.iter().rev().zip(new.iter().rev());
    let below = pairs
        .take(shorter - above)
        .take_while(|(old, new)| old == new)
        .count();
    let part = |lines: &[&str]| {
        lines[above.saturating_sub(1)..lines.len() - below.saturating_sub(1)].concat()
    };
    (part(&old), part(&new))
}

pub(crate) fn remember(edit: ReportedEdit) {
    let mut reported = REPORTED.lock().unwrap_or_else(PoisonError::into_inner);
    reported.push_back(edit);
    while reported.len() > KEPT_EDITS
        || reported.iter().map(ReportedEdit::bytes).sum::<usize>() > KEPT_BYTES
    {
        reported.pop_front();
    }
}

pub(super) fn with_edits_of_others(
    session: &str,
    (root, path): (&Path, &str),
    since: SystemTime,
    (before, after): (&str, &str),
) -> Option<String> {
    let is_by_others = |edit: &&ReportedEdit| {
        edit.session != session && edit.at >= since && edit.root == root && edit.path == path
    };
    let reported = REPORTED.lock().unwrap_or_else(PoisonError::into_inner);
    let edits: Vec<_> = reported.iter().filter(is_by_others).cloned().collect();
    drop(reported);
    let changed_lines =
        |before: &str| line_change_counts(before, after).map(|(added, removed)| added + removed);
    let mut found = None;
    for edit in edits {
        let known = found.as_deref().unwrap_or(before);
        if let Some(with_edit) = edit.applied_to(known)
            && let (Some(fewer), Some(lines)) = (changed_lines(&with_edit), changed_lines(known))
            && fewer < lines
        {
            found = Some(with_edit);
        }
    }
    found
}
