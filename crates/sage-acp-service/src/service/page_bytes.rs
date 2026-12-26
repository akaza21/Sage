use sage_acp_store::{AcpChatPage, StoreError};
use sage_core::{encoded_len::encoded_len, limits::LIMITS};

const EMPTY_TURNS: usize = "[]".len();
pub(super) const PAGE_BYTES: usize = LIMITS.durable.history_page_bytes as usize;

pub(super) struct PageBytes {
    turns: usize,
}

impl PageBytes {
    pub(super) fn measure(page: &AcpChatPage) -> Result<Self, StoreError> {
        let turns = encoded_len(&page.turns).map_err(|_| StoreError::Corrupt("page turns"))?;
        Ok(Self { turns })
    }

    pub(super) fn of(&self, page: &mut AcpChatPage) -> Result<usize, StoreError> {
        let turns = std::mem::take(&mut page.turns);
        let shell = encoded_len(page);
        page.turns = turns;
        let bytes =
            shell.map_err(|_| StoreError::Corrupt("page fields"))? - EMPTY_TURNS + self.turns;
        debug_assert_eq!(
            encoded_len(page).ok(),
            Some(bytes),
            "page turns changed after they were measured"
        );
        Ok(bytes)
    }

    pub(super) fn fit(&self, page: &mut AcpChatPage) -> Result<bool, StoreError> {
        Ok(self.of(page)? <= PAGE_BYTES)
    }

    pub(super) fn require(&self, page: &mut AcpChatPage) -> Result<(), StoreError> {
        if self.fit(page)? {
            return Ok(());
        }
        Err(StoreError::Capacity {
            resource: "historyPage",
            limit: LIMITS.durable.history_page_bytes,
        })
    }
}
