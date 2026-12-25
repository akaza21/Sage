//! A Project's files on disk: root identity and validated root-relative
//! paths, bounded text reads, atomic creates, renames and Trash moves,
//! ignore rules, path globs, Quick Open's path index, and Search.
//!
//! Invariant: this crate never imports Tauri, never takes `AppState` and
//! holds no `#[tauri::command]`. The commands that read the active Project
//! from the app's state live in the app (`workspace_commands`) and call the
//! functions here with explicit arguments.

use std::{
    fs,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

use sage_core::error::{AppError, AppResult};

use sage_domain::{
    editor::TextFile,
    project::{DirectoryListing, WorkspaceEntry},
    resource::ResourceRef,
};

#[cfg(windows)]
pub mod atomic_write_windows;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub mod checked_write;
pub mod directory_skip;
pub mod file_create;
pub mod file_rename;
pub mod file_walk;
mod git_resource;
mod identity;
pub mod ignore_rules;
pub(crate) mod name_order;
pub mod path_glob;
pub mod path_index;
pub mod resource_trash;
mod root_open;
pub mod search;
mod text_encoding;
mod text_read;
pub use text_encoding::{decode_text, encode_text, without_bom};
pub(crate) use text_read::{MAX_TEXT_FILE_BYTES, read_text_bytes_bounded};
pub use text_read::{content_fingerprint, decode_text_bytes, open_workspace_text_file};

#[cfg(windows)]
pub use identity::root_identity_file;
#[cfg(unix)]
pub use identity::root_identity_metadata;
pub use identity::{leaf_identity, root_identity_path};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use file_create::platform::open_parent as open_held_parent;

/// Windows uses the rename walk: each handle denies delete sharing, so no
/// component can be renamed or removed, but shares write, so a file inside
/// the held directory can still be replaced. Returns the root first and the
/// parent last.
#[cfg(windows)]
pub fn open_held_parent(
    root: &Path,
    expected_root: RootIdentity,
    relative_path: &str,
) -> AppResult<Vec<fs::File>> {
    file_rename::platform::open_parent(file_rename::platform::ParentAuthority {
        root,
        expected_root,
        relative_path,
    })
}

const OUTSIDE_THE_PROJECT: &str = "This file is behind a link to a folder outside the project.";

/// Per-directory safety cap for Explorer listings (high enough for huge
/// real-world folders; `.git` is skipped and the frontend tree is virtualized).
pub const MAX_DIRECTORY_ENTRIES: usize = 50_000;
const EXPLORER_LIST_SLACK: usize = 64;
/// The largest File the editor opens or saves (50 MiB, Zed/VS Code parity).
pub const MAX_EDITABLE_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Clone, Default)]
pub struct ListDirectoryOptions<'a> {
    pub max_entries: Option<usize>,
    pub include_byte_len: bool,
    pub hide_ignored: bool,
    pub excluded: Option<&'a path_glob::PathGlobs>,
    pub skip_root_target: bool,
    pub ignore_rules: Option<&'a ignore_rules::IgnoreRules>,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    project_id: String,
    root_id: String,
    root: PathBuf,
    root_identity: RootIdentity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootIdentity {
    volume: u64,
    file_id: [u8; 16],
}

impl RootIdentity {
    pub fn stable_bytes(self) -> [u8; 24] {
        let mut bytes = [0_u8; 24];
        bytes[..8].copy_from_slice(&self.volume.to_be_bytes());
        bytes[8..].copy_from_slice(&self.file_id);
        bytes
    }
}

impl Workspace {
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn root_id(&self) -> &str {
        &self.root_id
    }

    pub fn root_identity(&self) -> RootIdentity {
        self.root_identity
    }

    pub fn ensure_root_identity(&self) -> AppResult<()> {
        if root_identity_path(&self.root)? != self.root_identity {
            return Err(AppError::InvalidRequest(
                "workspace root identity changed before Git access".into(),
            ));
        }
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn resource(&self, relative_path: &str) -> AppResult<ResourceRef> {
        let resource = self.resource_unchecked(relative_path);
        let relative_path = self.validate_resource(&resource, false)?;
        Ok(self.resource_unchecked(&relative_path))
    }

    pub fn list_directory(&self, resource: &ResourceRef) -> AppResult<DirectoryListing> {
        self.list_directory_with_options(
            resource,
            ListDirectoryOptions {
                include_byte_len: true,
                ..ListDirectoryOptions::default()
            },
        )
    }

    pub fn list_directory_with_options(
        &self,
        resource: &ResourceRef,
        options: ListDirectoryOptions<'_>,
    ) -> AppResult<DirectoryListing> {
        let relative_path = self.validate_resource(resource, true)?;
        let directory = self.resolve_existing(&relative_path, true)?;
        let listing_dir = fs::read_dir(&directory)?;
        let loaded_rules = options.ignore_rules.is_none().then(|| {
            ignore_rules::IgnoreRules::load(
                &self.root,
                true,
                ignore_rules::global_excludes_path().as_deref(),
            )
        });
        let rules = options
            .ignore_rules
            .or(loaded_rules.as_ref())
            .expect("ignore rules");
        let (chain, folder_ignored) =
            rules.chain_for(&relative_path, ignore_rules::RuleFiles::probe(&directory));
        if options.hide_ignored && folder_ignored {
            return Ok(DirectoryListing {
                resource: self.resource_unchecked(&relative_path),
                entries: Vec::new(),
                truncated: false,
            });
        }
        let cap = options
            .max_entries
            .unwrap_or(MAX_DIRECTORY_ENTRIES)
            .min(MAX_DIRECTORY_ENTRIES);
        let read_cap = if options.max_entries.is_some() && cap > 0 {
            cap.saturating_add(EXPLORER_LIST_SLACK)
                .min(MAX_DIRECTORY_ENTRIES)
        } else {
            cap
        };
        let (mut entries, mut truncated) = (Vec::new(), false);

        for entry in listing_dir {
            let Some(entry) = skip_not_found(entry)? else {
                continue;
            };
            let entry_name = entry.file_name();
            if directory_skip::skip_workspace_directory_name(&entry_name) {
                continue;
            }
            let Some(name) = entry_name.to_str().filter(|name| !name.contains('\\')) else {
                continue;
            };
            if options.skip_root_target
                && relative_path.is_empty()
                && ((cfg!(windows) && name.eq_ignore_ascii_case("target")) || name == "target")
            {
                continue;
            }
            let Some(file_type) = skip_not_found(entry.file_type())? else {
                continue;
            };
            let path = join_contract_path(&relative_path, name);
            validate_relative_path(&path, false)?;
            if options.excluded.is_some_and(|ex| ex.matches(&path)) {
                continue;
            }
            let ignored = folder_ignored || rules.is_ignored(&chain, &path, file_type.is_dir());
            if options.hide_ignored && ignored {
                continue;
            }
            if entries.len() >= read_cap {
                truncated = true;
                break;
            }
            let byte_len = if options.include_byte_len && file_type.is_file() {
                let Some(meta) = skip_not_found(entry.metadata())? else {
                    continue;
                };
                Some(meta.len())
            } else {
                None
            };
            entries.push(WorkspaceEntry {
                name: name.into(),
                resource: self.resource_unchecked(&path),
                kind: entry_kind(file_type).into(),
                byte_len,
                ignored,
            });
        }

        entries.sort_unstable_by(|left, right| {
            entry_rank(&left.kind)
                .cmp(&entry_rank(&right.kind))
                .then_with(|| name_order::explorer_name_cmp(&left.name, &right.name))
        });
        if entries.len() > cap {
            entries.truncate(cap);
            truncated = true;
        }

        Ok(DirectoryListing {
            resource: self.resource_unchecked(&relative_path),
            entries,
            truncated,
        })
    }

    pub fn read_text_file(&self, resource: &ResourceRef) -> AppResult<TextFile> {
        let relative_path = self.validate_resource(resource, false)?;
        // Open through a held root before metadata/read. No later pathname is
        // reopened, closing final-link and parent/path replacement races.
        let mut file =
            open_workspace_text_file(&self.root, self.root_identity, &relative_path, None)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(AppError::InvalidRequest("resource is not a file".into()));
        }
        if metadata.len() > MAX_TEXT_FILE_BYTES {
            return Err(AppError::ResourceLimit(format!(
                "file exceeds the {} MiB text-view limit",
                MAX_TEXT_FILE_BYTES / 1024 / 1024
            )));
        }
        // Metadata is only early rejection; the same handle gets the bounded
        // +1 probe, so a growing source cannot evade admission.
        let bytes = read_text_bytes_bounded(&mut file)?;
        let (content, _) = decode_text(bytes)?;
        let line_ending = detect_line_ending(&content).into();
        let modified_at = metadata
            .modified()
            .ok()
            .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64);

        Ok(TextFile {
            resource: self.resource_unchecked(&relative_path),
            byte_len: content.len() as u64,
            content,
            line_ending,
            modified_at,
        })
    }

    pub fn validate_resource(&self, resource: &ResourceRef, allow_root: bool) -> AppResult<String> {
        if resource.root_id != self.root_id {
            return Err(AppError::InvalidRequest(
                "resource root does not match the resolved project root".into(),
            ));
        }
        validate_relative_path(&resource.relative_path, allow_root)?;
        let resolved = self.resolve_existing(&resource.relative_path, allow_root)?;
        let canonical = canonical_contract_relative(&self.root, &resolved)?;
        if canonical != resource.relative_path {
            return Err(AppError::InvalidRequest(
                "resource path is not the canonical root-relative identity".into(),
            ));
        }
        Ok(canonical)
    }

    pub fn canonical_resource_identity(
        &self,
        resource: &ResourceRef,
        allow_root: bool,
    ) -> AppResult<ResourceRef> {
        if resource.root_id != self.root_id {
            return Err(AppError::InvalidRequest(
                "resource root does not match the resolved project root".into(),
            ));
        }
        validate_relative_path(&resource.relative_path, allow_root)?;
        let resolved = self.resolve_existing(&resource.relative_path, allow_root)?;
        let canonical = canonical_contract_relative(&self.root, &resolved)?;
        validate_relative_path(&canonical, allow_root)?;
        Ok(self.resource_unchecked(&canonical))
    }

    pub fn resolve_existing_file(&self, relative_path: &str) -> AppResult<PathBuf> {
        self.resolve_existing(relative_path, false)
    }

    fn resolve_existing(&self, relative_path: &str, allow_root: bool) -> AppResult<PathBuf> {
        validate_relative_path(relative_path, allow_root)?;

        let relative = Path::new(relative_path);
        let resolved = self.root.join(relative).canonicalize()?;
        if !resolved.starts_with(&self.root) {
            return Err(AppError::InvalidRequest(OUTSIDE_THE_PROJECT.into()));
        }
        Ok(resolved)
    }

    fn resource_unchecked(&self, relative_path: &str) -> ResourceRef {
        ResourceRef {
            root_id: self.root_id.clone(),
            relative_path: relative_path.into(),
        }
    }
}

fn validate_relative_path(relative_path: &str, allow_root: bool) -> AppResult<()> {
    if relative_path.is_empty() {
        return if allow_root {
            Ok(())
        } else {
            Err(AppError::InvalidRequest(
                "file path must not be empty".into(),
            ))
        };
    }
    if relative_path.contains('\\')
        || relative_path.starts_with('/')
        || relative_path.ends_with('/')
        || relative_path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(AppError::InvalidRequest(
            "path must use one canonical root-relative spelling".into(),
        ));
    }
    let relative = Path::new(relative_path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(AppError::InvalidRequest(
            "path must stay within the workspace".into(),
        ));
    }
    Ok(())
}

pub fn validate_contract_path(relative_path: &str, allow_root: bool) -> AppResult<()> {
    validate_relative_path(relative_path, allow_root)
}

fn skip_not_found<T>(result: std::io::Result<T>) -> AppResult<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn entry_kind(ft: fs::FileType) -> &'static str {
    match (ft.is_dir(), ft.is_file(), ft.is_symlink()) {
        (true, _, _) => "directory",
        (_, true, _) => "file",
        (_, _, true) => "symlink",
        _ => "other",
    }
}

pub(crate) fn entry_rank(kind: &str) -> u8 {
    match kind {
        "directory" => 0,
        "file" => 1,
        "symlink" => 2,
        _ => 3,
    }
}

fn join_contract_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.into()
    } else {
        format!("{parent}/{name}")
    }
}

fn canonical_contract_relative(root: &Path, resolved: &Path) -> AppResult<String> {
    let relative = resolved
        .strip_prefix(root)
        .map_err(|_| AppError::InvalidRequest(OUTSIDE_THE_PROJECT.into()))?;
    relative
        .components()
        .map(|component| match component {
            Component::Normal(value) => value.to_str().map(str::to_owned).ok_or_else(|| {
                AppError::InvalidRequest("resource path is not valid Unicode".into())
            }),
            _ => Err(AppError::InvalidRequest(
                "resolved path is not root-relative".into(),
            )),
        })
        .collect::<AppResult<Vec<_>>>()
        .map(|parts| parts.join("/"))
}

pub fn detect_line_ending(content: &str) -> &'static str {
    let newlines = content.matches('\n').count();
    match content.matches("\r\n").count() {
        0 if newlines == 0 => "none",
        0 => "lf",
        crlf if crlf == newlines => "crlf",
        _ => "mixed",
    }
}

#[cfg(test)]
mod tests {
    use sage_test_support::temp_dir::TestTempDir;

    use super::*;

    fn fixture_workspace() -> (TestTempDir, Workspace) {
        let root = TestTempDir::new("sage-workspace");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        let workspace = Workspace::open("project-test", "root-test", &root).unwrap();
        (root, workspace)
    }

    #[test]
    fn registered_root_accepts_canonical_spelling_and_refuses_aliases() {
        let (_root, workspace) = fixture_workspace();
        let canonical = workspace.root();
        assert!(Workspace::open_registered_root("project", "root", canonical).is_ok());
        // PathBuf::push normalizes dots in Windows verbatim paths. Keep the
        // actual noncanonical input spelling for the admission check.
        let mut dotted = canonical.as_os_str().to_owned();
        dotted.push(std::path::MAIN_SEPARATOR_STR);
        dotted.push(".");
        assert!(Workspace::open_registered_root("project", "root", Path::new(&dotted)).is_err());
        #[cfg(unix)]
        {
            let links = TestTempDir::new("sage-workspace-links");
            let alias = links.join("alias");
            std::os::unix::fs::symlink(canonical, &alias).unwrap();
            assert!(Workspace::open("project", "root", &alias).is_ok());
            assert!(Workspace::open_registered_root("project", "root", &alias).is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_name_sage_cannot_open_leaves_the_rest_of_the_folder_listed() {
        use std::os::unix::ffi::OsStrExt as _;
        let (root, workspace) = fixture_workspace();
        fs::write(root.join("a\\b.txt"), "").unwrap();
        fs::write(root.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt")), "").unwrap();
        let listing = workspace
            .list_directory(&workspace.resource_unchecked(""))
            .unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].name, "src");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn marks_ignored_entries_and_everything_inside_an_ignored_folder() {
        let (root, workspace) = fixture_workspace();
        fs::write(root.join(".gitignore"), "*.log\ntarget/\n").unwrap();
        fs::write(root.join("debug.log"), "").unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("target/debug/app"), "").unwrap();
        let ignored = |relative: &str| {
            workspace
                .list_directory(&workspace.resource_unchecked(relative))
                .unwrap()
                .entries
                .into_iter()
                .map(|entry| (entry.name, entry.ignored))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ignored(""),
            [
                ("src".to_string(), false),
                ("target".to_string(), true),
                (".gitignore".to_string(), false),
                ("debug.log".to_string(), true),
            ]
        );
        assert_eq!(ignored("target/debug"), [("app".to_string(), true)]);
    }

    #[test]
    fn reads_only_the_exact_spelling_of_a_path_inside_the_root() {
        let (_root, workspace) = fixture_workspace();
        let read = |path: &str| workspace.read_text_file(&workspace.resource_unchecked(path));
        assert_eq!(read("src/main.rs").unwrap().content, "fn main() {}\n");
        for alias in [
            "../outside.txt",
            "src/./main.rs",
            "src//main.rs",
            "src\\main.rs",
        ] {
            assert!(read(alias).is_err(), "read {alias}");
        }
        #[cfg(windows)]
        assert!(read("SRC/MAIN.RS").is_err());
        assert!(matches!(
            workspace.list_directory(&workspace.resource_unchecked("back\\slash")),
            Err(AppError::InvalidRequest(message))
                if message.contains("canonical root-relative spelling")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_waiting_for_a_writer() {
        use std::{ffi::CString, time::Duration};

        let (root, workspace) = fixture_workspace();
        let fifo = root.join("in-root.fifo");
        let name = CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: `name` is a valid, NUL-terminated path in this test root.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let resource = workspace.resource("in-root.fifo").unwrap();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || sender.send(workspace.read_text_file(&resource)));
        let result = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("opening the FIFO must not block");
        assert!(result.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn held_handle_read_rejects_a_final_symlink_and_parent_swap() {
        use std::os::unix::fs::symlink;

        let (root, workspace) = fixture_workspace();
        let outside = TestTempDir::new("sage-workspace-outside");
        fs::write(outside.join("main.rs"), "outside\n").unwrap();
        let read = |path: &str| workspace.read_text_file(&workspace.resource_unchecked(path));

        symlink(outside.join("main.rs"), root.join("link.rs")).unwrap();
        assert!(read("link.rs").is_err());
        fs::rename(root.join("src"), root.join("src-old")).unwrap();
        symlink(&*outside, root.join("src")).unwrap();
        assert!(read("src/main.rs").is_err());
    }

    #[test]
    fn lists_directories_past_five_hundred_entries_deterministically() {
        let (root, workspace) = fixture_workspace();
        let names = (0..600)
            .map(|index| format!("item-{index:04}.ts"))
            .collect::<Vec<_>>();
        for name in names.iter().rev() {
            fs::write(root.join("src").join(name), "").unwrap();
        }
        fs::remove_file(root.join("src/main.rs")).unwrap();
        let listing = workspace
            .list_directory(&workspace.resource_unchecked("src"))
            .unwrap();
        assert!(!listing.truncated);
        let listed = listing.entries.into_iter().map(|entry| entry.name);
        assert_eq!(listed.collect::<Vec<_>>(), names);
    }
}
