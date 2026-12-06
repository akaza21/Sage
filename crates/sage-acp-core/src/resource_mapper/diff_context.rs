use super::*;
use sage_core::limits::DIFF_SIDE_BYTES_MAX;

impl NativeResourceMapper {
    pub(super) fn bounded_diff_context(&self, resource: &SafeResourceRef) -> Option<String> {
        let root = self
            .roots
            .iter()
            .find(|root| root.root_id == resource.root_id)?;
        let file = open_workspace_text_file(
            &root.native_root,
            root.identity,
            resource.relative_path.as_str(),
            None,
        )
        .ok()?;
        let before = file.metadata().ok()?;
        if !before.is_file() || before.len() > DIFF_SIDE_BYTES_MAX as u64 {
            return None;
        }
        let bytes =
            sage_core::bounded_read::read_capped(&file, DIFF_SIDE_BYTES_MAX as u64).ok()??;
        let after = file.metadata().ok()?;
        if bytes.contains(&0)
            || before.len() != after.len()
            || before.modified().ok()? != after.modified().ok()?
        {
            return None;
        }
        String::from_utf8(bytes).ok()
    }
}
