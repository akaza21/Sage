use super::*;
use sage_core::limits::DIFF_SIDE_BYTES_MAX;

pub fn read_diff_text(root: &Path, identity: RootIdentity, relative_path: &str) -> Option<String> {
    let file = open_workspace_text_file(root, identity, relative_path, None).ok()?;
    let before = file.metadata().ok()?;
    if !before.is_file() || before.len() > DIFF_SIDE_BYTES_MAX as u64 {
        return None;
    }
    let bytes = sage_core::bounded_read::read_capped(&file, DIFF_SIDE_BYTES_MAX as u64).ok()??;
    let after = file.metadata().ok()?;
    if bytes.contains(&0)
        || before.len() != after.len()
        || before.modified().ok()? != after.modified().ok()?
    {
        return None;
    }
    String::from_utf8(bytes).ok()
}

impl NativeResourceMapper {
    pub(super) fn bounded_diff_context(&self, resource: &SafeResourceRef) -> Option<String> {
        let root = self
            .roots
            .iter()
            .find(|root| root.root_id == resource.root_id)?;
        read_diff_text(
            &root.native_root,
            root.identity,
            resource.relative_path.as_str(),
        )
    }
}
