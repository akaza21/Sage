use std::io::ErrorKind;
use std::path::Path;

use super::{NativeResourceMapper, canonical_spelling_matches, strip_windows_leading_slash};

const PROTECTED_FOLDERS: [&str; 3] = [".git", ".codex", ".agents"];

impl NativeResourceMapper {
    pub(super) fn holds_for_writing(&self, absolute_path: &str) -> bool {
        let path = strip_windows_leading_slash(absolute_path);
        let Ok(resource) = self.try_map_missing_display(path) else {
            return false;
        };
        let relative = resource.relative_path.as_str();
        let is_protected = relative.split('/').any(|part| {
            let part = part.trim_end_matches(['.', ' ']);
            (PROTECTED_FOLDERS.iter()).any(|folder| folder.eq_ignore_ascii_case(part))
        });
        if is_protected || (cfg!(windows) && relative.contains(':')) {
            return false;
        }
        let is_missing = |part: &Path| {
            (part.symlink_metadata()).is_err_and(|error| error.kind() == ErrorKind::NotFound)
        };
        let nearest = (Path::new(path).ancestors()).find(|part| !is_missing(part));
        nearest
            .and_then(|part| part.to_str().zip(part.canonicalize().ok()))
            .is_some_and(|(spelling, actual)| canonical_spelling_matches(spelling, &actual))
    }
}
