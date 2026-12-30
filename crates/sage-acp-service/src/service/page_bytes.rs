use sage_core::encoded_len::encoded_len;

use sage_acp_store::{AcpChatPage, StoreError};

const EMPTY_TURNS: usize = "[]".len();

pub(super) struct PageBytes {
    turns: usize,
}

impl PageBytes {
    pub(super) fn from_measured(turns: usize) -> Self {
        Self { turns }
    }

    pub(super) fn of(&self, page: &mut AcpChatPage) -> Result<usize, StoreError> {
        let turns = std::mem::take(&mut page.turns);
        let shell = encoded_len(page);
        page.turns = turns;
        let bytes =
            shell.map_err(|_| StoreError::Corrupt("page fields"))? - EMPTY_TURNS + self.turns;
        Ok(bytes)
    }
}
