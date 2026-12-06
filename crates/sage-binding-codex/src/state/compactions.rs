use super::CodexAdapter;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Compactions {
    turn: String,
    items: u16,
    legacy: u16,
}

impl CodexAdapter {
    pub(crate) fn record_compaction(&mut self, turn: &str, legacy: bool) -> Option<u16> {
        let seen = &mut self.compactions;
        if seen.turn != turn {
            *seen = Compactions {
                turn: turn.to_owned(),
                ..Compactions::default()
            };
        }
        let (own, other) = if legacy {
            (&mut seen.legacy, seen.items)
        } else {
            (&mut seen.items, seen.legacy)
        };
        *own = own.saturating_add(1);
        (*own > other).then_some(*own)
    }
}
