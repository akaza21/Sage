use crate::attachment::types::{MAX_AGENT_TABS_PER_SESSION, MAX_POPUP_TABS_PER_SESSION};
use crate::{BrowserFailure, BrowserScope, attachment::AttachmentLease};

const MAX_LANES: usize = 2 + MAX_AGENT_TABS_PER_SESSION + MAX_POPUP_TABS_PER_SESSION;

pub struct AttachmentLanes<Port> {
    entries: Vec<(BrowserScope, AttachmentLease, u64, Port)>,
}

impl<Port> Default for AttachmentLanes<Port> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<Port> AttachmentLanes<Port> {
    pub fn get_or_try_insert(
        &mut self,
        scope: &BrowserScope,
        lease: &AttachmentLease,
        create: impl FnOnce() -> Result<Port, BrowserFailure>,
    ) -> Result<&mut Port, BrowserFailure> {
        self.entries
            .retain(|(cached_scope, cached, generation, _)| {
                cached.is_live()
                    && cached.resource_generation() == *generation
                    && (cached_scope.tab_id != scope.tab_id
                        || (cached_scope == scope && cached.same_attachment(lease)))
            });
        let index = match self
            .entries
            .iter()
            .position(|(cached_scope, cached, _, _)| {
                cached_scope == scope && cached.same_attachment(lease)
            }) {
            Some(index) => index,
            None => {
                if self.entries.len() >= MAX_LANES {
                    return Err(BrowserFailure::Capacity);
                }
                let generation = lease.resource_generation();
                let port = create()?;
                self.entries
                    .push((scope.clone(), lease.clone(), generation, port));
                self.entries.len() - 1
            }
        };
        Ok(&mut self.entries[index].3)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drops any worker lanes attached to `tab_id` immediately on tab unload.
    pub fn remove_tab(&mut self, tab_id: u64) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|(scope, _, _, _)| scope.tab_id != tab_id);
        before - self.entries.len()
    }

    /// Reaps every lane whose lease has ended or rotated resource generations.
    pub fn reap_inactive(&mut self) -> usize {
        let before = self.entries.len();
        self.entries.retain(|(_, lease, generation, _)| {
            lease.is_live() && lease.resource_generation() == *generation
        });
        before - self.entries.len()
    }
}
