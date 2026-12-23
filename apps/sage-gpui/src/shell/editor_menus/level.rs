use std::rc::Rc;

use super::items::{MenuItem, Run};

pub(super) const ROW_HEIGHT: f32 = 24.0;
const SEPARATOR_HEIGHT: f32 = 11.0;

pub(super) struct Level {
    pub(super) items: Rc<[MenuItem]>,
    pub(super) at: Option<usize>,
    pub(super) top: f32,
}

impl Level {
    pub(super) fn new(items: Rc<[MenuItem]>, top: f32, picks_first: bool) -> Self {
        let at = picks_first
            .then(|| items.iter().position(MenuItem::is_enabled))
            .flatten();
        Self { items, at, top }
    }

    pub(super) fn height_above(&self, index: usize) -> f32 {
        let height = |item: &MenuItem| match item {
            MenuItem::Separator => SEPARATOR_HEIGHT,
            MenuItem::Row { .. } => ROW_HEIGHT,
        };
        self.items.iter().take(index).map(height).sum()
    }

    pub(super) fn step(&mut self, down: bool) {
        let count = self.items.len();
        let start = self.at.unwrap_or(if down { count - 1 } else { 0 });
        self.at = (1..=count)
            .map(|step| (start + if down { step } else { count - step }) % count)
            .find(|index| self.items[*index].is_enabled());
    }

    pub(super) fn submenu(&self, index: usize, picks_first: bool) -> Option<Self> {
        match self.items.get(index)? {
            MenuItem::Row {
                enabled: true,
                run: Run::Submenu(items),
                ..
            } => Some(Self::new(
                items.clone(),
                self.top + self.height_above(index),
                picks_first,
            )),
            _ => None,
        }
    }
}
