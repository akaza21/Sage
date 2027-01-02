use std::collections::VecDeque;

use gpui::{App, Global};

use super::zoom_pan::ZoomPanState;

const MAX_KEPT: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StagePlace {
    pub chat: Option<String>,
    pub stage: String,
}

#[derive(Default)]
struct ChosenZooms(VecDeque<(StagePlace, ZoomPanState)>);

impl Global for ChosenZooms {}

pub(super) fn chosen_zoom(place: &StagePlace, cx: &App) -> Option<ZoomPanState> {
    let mut kept = cx.try_global::<ChosenZooms>()?.0.iter();
    kept.find(|(at, _)| at == place).map(|(_, view)| *view)
}

pub(super) fn keep_zoom(place: &StagePlace, view: ZoomPanState, cx: &mut App) {
    let kept = &mut cx.default_global::<ChosenZooms>().0;
    kept.retain(|(at, _)| at != place);
    if kept.len() >= MAX_KEPT {
        kept.pop_front();
    }
    kept.push_back((place.clone(), ZoomPanState { drag: None, ..view }));
}
