use super::CommandState;
use sage_core::sync::lock;

impl CommandState {
    pub(crate) fn refresh_after_turn(&self) {
        if let Some(list) = lock(&self.0).as_mut() {
            list.refresh_after_turn = true;
        }
    }
    pub fn turn_completed(&self) {
        let mut state = lock(&self.0);
        if let Some(list) = state.as_mut()
            && std::mem::take(&mut list.refresh_after_turn)
        {
            list.refresh_requested = true;
        }
    }
    /// Coalesce intents until the idle discovery pump consumes them. Outstanding
    /// wire requests are accounted for by each binding's existing request table.
    pub fn request_refresh(&self) {
        if let Some(list) = lock(&self.0).as_mut() {
            list.refresh_requested = true;
        }
    }

    pub(crate) fn take_refresh_request(&self) -> bool {
        lock(&self.0)
            .as_mut()
            .is_some_and(|list| std::mem::take(&mut list.refresh_requested))
    }
}
