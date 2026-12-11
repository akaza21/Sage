use super::*;
use crate::projection::FilePairState;

pub(super) struct PairView {
    pub state: FilePairState,
    pub revision: u64,
    pub old_bytes: Option<u64>,
    pub new_bytes: Option<u64>,
    pub digest: Option<String>,
}

pub(super) fn admitted_pair_view(
    truncated: bool,
    snapshot_revision: u64,
    old_bytes: u64,
    new_bytes: u64,
    content_digest: String,
    pair_available: bool,
) -> Result<PairView, StoreError> {
    if !pair_available {
        if snapshot_revision != 0 || old_bytes != 0 || new_bytes != 0 || !content_digest.is_empty()
        {
            return Err(StoreError::Corrupt("unavailable file pair metadata"));
        }
        return Ok(PairView {
            state: if truncated {
                FilePairState::SummaryTruncated
            } else {
                FilePairState::Unavailable
            },
            revision: 0,
            old_bytes: None,
            new_bytes: None,
            digest: None,
        });
    }
    if truncated
        || snapshot_revision == 0
        || snapshot_revision > i64::MAX as u64
        || old_bytes > sage_core::limits::DIFF_SIDE_BYTES_MAX as u64
        || new_bytes > sage_core::limits::DIFF_SIDE_BYTES_MAX as u64
        || content_digest.len() != 64
        || !content_digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(StoreError::Corrupt("file pair metadata"));
    }
    Ok(PairView {
        state: FilePairState::Available,
        revision: snapshot_revision,
        old_bytes: Some(old_bytes),
        new_bytes: Some(new_bytes),
        digest: Some(content_digest),
    })
}
