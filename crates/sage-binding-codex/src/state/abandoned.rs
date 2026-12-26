use super::{CodexAdapter, RequestKind};

const ABANDONED_MAX: usize = 4;

impl CodexAdapter {
    pub(super) fn pending_id(&self, wanted: impl Fn(RequestKind) -> bool) -> Option<u64> {
        (self.pending.iter())
            .find(|(_, kind)| wanted(*kind))
            .map(|(id, _)| *id)
    }

    pub(crate) fn awaits(&self, kind: RequestKind) -> bool {
        self.pending_id(|pending| pending == kind).is_some()
    }

    pub(super) fn abandon(&mut self, wanted: impl Fn(RequestKind) -> bool) -> bool {
        let Some(id) = self.pending_id(wanted) else {
            return false;
        };
        let kind = self.take_pending(id);
        self.abandoned.extend(kind.map(|kind| (id, kind)));
        true
    }

    pub(super) fn abandoned(&self, wanted: impl Fn(RequestKind) -> bool) -> usize {
        (self.abandoned.iter())
            .filter(|(_, kind)| wanted(*kind))
            .count()
    }

    pub(super) fn abandoned_too_many(&self, wanted: impl Fn(RequestKind) -> bool) -> bool {
        self.abandoned(wanted) >= ABANDONED_MAX
    }

    pub(crate) fn take_abandoned(&mut self, id: u64, wanted: impl Fn(RequestKind) -> bool) -> bool {
        let before = self.abandoned.len();
        (self.abandoned).retain(|(abandoned, kind)| *abandoned != id || !wanted(*kind));
        self.abandoned.len() != before
    }
}
