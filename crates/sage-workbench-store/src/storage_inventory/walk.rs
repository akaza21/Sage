//! Bounded, cancellable, symlink-safe filesystem walker for external storage inventory (#1425).

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use super::StorageMeasurement;

const CANCEL_CHECK_INTERVAL: usize = 64;

pub(super) struct BoundedWalker<'a> {
    max_entries: usize,
    pub(super) visited: usize,
    cancel: &'a AtomicBool,
    pub(super) cancelled: bool,
    pub(super) truncated: bool,
}

impl<'a> BoundedWalker<'a> {
    pub(super) fn new(max_entries: usize, cancel: &'a AtomicBool) -> Self {
        Self {
            max_entries,
            visited: 0,
            cancel,
            cancelled: false,
            truncated: false,
        }
    }

    fn check_stop(&mut self) -> Option<StorageMeasurement> {
        if self.cancelled || self.cancel.load(Ordering::Acquire) {
            self.cancelled = true;
            return Some(StorageMeasurement::Cancelled);
        }
        if self.visited >= self.max_entries {
            self.truncated = true;
            return Some(StorageMeasurement::Unavailable(
                "Storage scan entry limit reached".into(),
            ));
        }
        None
    }

    pub(super) fn measure_optional_dir(
        &mut self,
        root: &Path,
        skip_dir: Option<&Path>,
    ) -> StorageMeasurement {
        if let Some(stop) = self.check_stop() {
            return stop;
        }
        match fs::symlink_metadata(root) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return StorageMeasurement::Unavailable("Skipped symlinked storage path".into());
            }
            Ok(meta) if !meta.is_dir() => {
                return StorageMeasurement::Unavailable("Expected a storage directory".into());
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return StorageMeasurement::Measured { bytes: 0, files: 0 };
            }
            Err(err) => return StorageMeasurement::Unavailable(err.to_string()),
        }
        self.walk_dir(root, skip_dir)
    }

    pub(super) fn measure_configured_dir(&mut self, root: &Path) -> StorageMeasurement {
        if let Some(stop) = self.check_stop() {
            return stop;
        }
        match fs::symlink_metadata(root) {
            Ok(meta) if meta.file_type().is_symlink() => {
                StorageMeasurement::Unavailable("Configured folder is a symlink".into())
            }
            Ok(meta) if meta.is_dir() => self.walk_dir(root, None),
            Ok(_) => StorageMeasurement::Unavailable("Configured path is not a directory".into()),
            Err(err) => StorageMeasurement::Unavailable(err.to_string()),
        }
    }

    fn walk_dir(&mut self, root: &Path, skip_dir: Option<&Path>) -> StorageMeasurement {
        let mut stack = vec![root.to_path_buf()];
        let mut bytes = 0u64;
        let mut files = 0u64;
        let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
        while let Some(dir) = stack.pop() {
            if let Some(stop) = self.check_stop() {
                return stop;
            }
            if !seen_dirs.insert(dir.clone()) {
                continue;
            }
            let Ok(read_dir) = fs::read_dir(&dir) else {
                return StorageMeasurement::Unavailable(format!(
                    "Unable to read {}",
                    dir.display()
                ));
            };
            for entry in read_dir {
                if self.visited.is_multiple_of(CANCEL_CHECK_INTERVAL)
                    && let Some(stop) = self.check_stop()
                {
                    return stop;
                }
                self.visited = self.visited.saturating_add(1);
                if self.visited > self.max_entries {
                    self.truncated = true;
                    return StorageMeasurement::Unavailable(
                        "Storage scan entry limit reached".into(),
                    );
                }
                let Ok(entry) = entry else { continue };
                let path = entry.path();
                if skip_dir.is_some_and(|skip| path == skip) {
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                let ft = meta.file_type();
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    stack.push(path);
                } else if ft.is_file() {
                    bytes = bytes.saturating_add(meta.len());
                    files = files.saturating_add(1);
                }
            }
        }
        StorageMeasurement::Measured { bytes, files }
    }

    pub(super) fn measure_sqlite_family(&mut self, base: &Path) -> StorageMeasurement {
        if let Some(stop) = self.check_stop() {
            return stop;
        }
        let mut bytes = 0u64;
        let mut files = 0u64;
        for suffix in ["", "-wal", "-shm"] {
            let candidate = if suffix.is_empty() {
                base.to_path_buf()
            } else {
                let Some(name) = base.file_name() else {
                    continue;
                };
                let mut os = name.to_os_string();
                os.push(suffix);
                base.with_file_name(os)
            };
            self.visited = self.visited.saturating_add(1);
            if let Ok(meta) = fs::symlink_metadata(&candidate)
                && !meta.file_type().is_symlink()
                && meta.is_file()
            {
                bytes = bytes.saturating_add(meta.len());
                files = files.saturating_add(1);
            }
        }
        StorageMeasurement::Measured { bytes, files }
    }

    pub(super) fn measure_backup_entries(&mut self, profile_dir: &Path) -> StorageMeasurement {
        if let Some(stop) = self.check_stop() {
            return stop;
        }
        let Ok(entries) = fs::read_dir(profile_dir) else {
            return StorageMeasurement::Unavailable("Unable to inspect profile backups".into());
        };
        let mut bytes = 0u64;
        let mut files = 0u64;
        for entry in entries {
            if self.visited.is_multiple_of(CANCEL_CHECK_INTERVAL)
                && let Some(stop) = self.check_stop()
            {
                return stop;
            }
            self.visited = self.visited.saturating_add(1);
            let Ok(entry) = entry else { continue };
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_backup_or_quarantine_name(&name) {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
                files = files.saturating_add(1);
            } else if meta.is_dir() {
                match self.walk_dir(&path, None) {
                    StorageMeasurement::Measured {
                        bytes: sub_bytes,
                        files: sub_files,
                    } => {
                        bytes = bytes.saturating_add(sub_bytes);
                        files = files.saturating_add(sub_files);
                    }
                    other => return other,
                }
            }
        }
        StorageMeasurement::Measured { bytes, files }
    }
}

fn is_backup_or_quarantine_name(name: &str) -> bool {
    name.starts_with("sage.pre-v")
        || name.ends_with(".retired")
        || name.ends_with(".bak")
        || name.contains(".backup")
        || name.contains(".quarantine")
}
