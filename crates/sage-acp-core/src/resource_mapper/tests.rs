use std::{fs, path::PathBuf};

use sage_test_support::temp_dir::TestTempDir;

use super::*;

struct TempTree(TestTempDir);

impl TempTree {
    fn new() -> Self {
        Self(TestTempDir::new_canonical("sage-resource-map"))
    }

    fn path(&self) -> &Path {
        self.0.path()
    }
}

fn root(id: &str, path: PathBuf) -> ConfiguredResourceRoot {
    ConfiguredResourceRoot {
        root_id: SageRootId::parse(id).unwrap(),
        canonical_native_root: path,
    }
}

fn native(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

#[test]
fn diff_context_is_root_scoped_bounded_utf8_text() {
    let tree = TempTree::new();
    let path = tree.path().join("context.txt");
    let mapper = NativeResourceMapper::new([root("root-one", tree.path().to_path_buf())]).unwrap();
    let resource =
        SafeResourceRef::new(SageRootId::parse("root-one").unwrap(), "context.txt").unwrap();
    let exact = "é".repeat(sage_core::limits::DIFF_SIDE_BYTES_MAX / 2);
    fs::write(&path, &exact).unwrap();
    assert_eq!(
        mapper.read_diff_context(&resource).as_deref(),
        Some(exact.as_str())
    );
    fs::write(&path, format!("{exact}x")).unwrap();
    assert!(mapper.read_diff_context(&resource).is_none());
    for bytes in [&b"binary\0text"[..], &b"\xff"[..]] {
        fs::write(&path, bytes).unwrap();
        assert!(mapper.read_diff_context(&resource).is_none());
    }
    let foreign =
        SafeResourceRef::new(SageRootId::parse("other-root").unwrap(), "context.txt").unwrap();
    assert!(mapper.read_diff_context(&foreign).is_none());
}

#[test]
fn duplicate_relative_paths_keep_root_qualified_identity() {
    let tree = TempTree::new();
    let first = tree.path().join("first");
    let second = tree.path().join("second");
    fs::create_dir_all(first.join("src")).unwrap();
    fs::create_dir_all(second.join("src")).unwrap();
    fs::write(first.join("src/shared.rs"), "first").unwrap();
    fs::write(second.join("src/shared.rs"), "second").unwrap();
    let first = first.canonicalize().unwrap();
    let second = second.canonicalize().unwrap();
    let mapper = NativeResourceMapper::new([
        root("root-first", first.clone()),
        root("root-second", second.clone()),
    ])
    .unwrap();

    for (id, folder) in [("root-first", &first), ("root-second", &second)] {
        let mapped = mapper
            .try_map_existing(&native(&folder.join("src/shared.rs")))
            .unwrap();
        assert_eq!(mapped.root_id.as_str(), id);
        assert_eq!(mapped.relative_path.as_str(), "src/shared.rs");
    }
}

#[test]
fn deleted_display_path_is_root_scoped_without_requiring_the_leaf_to_exist() {
    let tree = TempTree::new();
    let project = tree.path().join("project");
    fs::create_dir(&project).unwrap();
    let project = project.canonicalize().unwrap();
    let mapper = NativeResourceMapper::new([root("root-one", project.clone())]).unwrap();
    let deleted = project.join("src/deleted.md");
    let deleted_path = native(&deleted);
    let short = deleted_path.strip_prefix("\\\\?\\");

    for spelling in [deleted_path.as_str(), short.unwrap_or(&deleted_path)] {
        let display = mapper.try_map_missing_display(spelling).unwrap();
        assert_eq!(display.root_id.as_str(), "root-one");
        assert_eq!(display.relative_path.as_str(), "src/deleted.md");
    }
    assert_eq!(
        mapper.try_map_existing(&native(&deleted)),
        Err(ResourceMapError::PathMissing)
    );

    let separator = std::path::MAIN_SEPARATOR;
    for unsafe_path in [
        native(&tree.path().join("outside.md")),
        format!("{}{separator}..{separator}outside.md", native(&project)),
        "https://example.test/deleted.md".to_owned(),
        "\\\\server\\share\\deleted.md".to_owned(),
        "\\\\?\\C:\\deleted.md".to_owned(),
    ] {
        assert!(
            mapper.try_map_missing_display(&unsafe_path).is_err(),
            "{unsafe_path}"
        );
    }
}

#[test]
fn writes_are_admitted_only_inside_the_project_and_outside_protected_folders() {
    let tree = TempTree::new();
    let project = tree.path().join("project");
    fs::create_dir_all(project.join(".git")).unwrap();
    fs::write(project.join("known.rs"), "content").unwrap();
    fs::write(tree.path().join("outside.rs"), "outside").unwrap();
    let project = project.canonicalize().unwrap();
    let mapper = NativeResourceMapper::new([root("root-one", project.clone())]).unwrap();
    for inside in ["known.rs", "new/folder/new.rs", ".github/ci.yml"] {
        assert!(
            mapper.admits_write(&native(&project.join(inside))),
            "{inside}"
        );
    }
    for refused in [
        ".git/config",
        ".GIT/hooks/new",
        "nested/.git./config",
        ".codex/config.toml",
        ".agents/new.md",
        "../outside.rs",
    ] {
        assert!(
            !mapper.admits_write(&native(&project.join(refused))),
            "{refused}"
        );
    }
    assert!(!mapper.admits_write(&native(&tree.path().join("outside.rs"))));

    #[cfg(unix)]
    for (link, target) in [("folder", ".."), ("gone", "../missing.rs"), ("git", ".git")] {
        std::os::unix::fs::symlink(target, project.join(link)).unwrap();
        for path in [project.join(link), project.join(link).join("new.rs")] {
            assert!(!mapper.admits_write(&native(&path)), "{}", path.display());
        }
    }
}

#[test]
fn shared_mapper_preserves_each_typed_unavailable_reason() {
    let tree = TempTree::new();
    let outer = tree.path().join("outer");
    let inner = outer.join("inner");
    let foreign = tree.path().join("foreign.rs");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("file.rs"), "content").unwrap();
    fs::write(&foreign, "foreign").unwrap();
    let outer = outer.canonicalize().unwrap();
    let inner = inner.canonicalize().unwrap();
    let foreign = foreign.canonicalize().unwrap();
    let mapper = NativeResourceMapper::new([
        root("root-outer", outer.clone()),
        root("root-inner", inner.clone()),
    ])
    .unwrap();
    let separator = std::path::MAIN_SEPARATOR;

    for (path, reason) in [
        (
            native(&inner.join("file.rs")),
            UnavailableResourceReason::AmbiguousRoot,
        ),
        (native(&foreign), UnavailableResourceReason::Foreign),
        (
            native(&outer.join("missing.rs")),
            UnavailableResourceReason::Missing,
        ),
        (
            format!(
                "{}{separator}.{separator}inner{separator}file.rs",
                native(&outer)
            ),
            UnavailableResourceReason::Noncanonical,
        ),
        (
            "relative.rs".to_owned(),
            UnavailableResourceReason::Noncanonical,
        ),
    ] {
        assert_eq!(mapper.map_existing(&path), Err(reason), "{path}");
    }
}

#[test]
fn rejects_dot_repeated_separator_and_symlink_alias_ingress() {
    let tree = TempTree::new();
    let project = tree.path().join("project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join("src/file.rs"), "content").unwrap();
    let project = project.canonicalize().unwrap();
    let mapper = NativeResourceMapper::new([root("root-one", project.clone())]).unwrap();
    let prefix = native(&project);
    let separator = std::path::MAIN_SEPARATOR;

    for alias in [
        format!("{prefix}{separator}src{separator}.{separator}file.rs"),
        format!("{prefix}{separator}src{separator}{separator}file.rs"),
    ] {
        assert_eq!(
            mapper.try_map_existing(&alias),
            Err(ResourceMapError::PathNotCanonical),
            "alias should be rejected: {alias}"
        );
    }

    #[cfg(unix)]
    {
        let outside = tree.path().join("outside.rs");
        fs::write(&outside, "outside").unwrap();
        for target in [project.join("src/file.rs"), outside] {
            let link = project.join("link.rs");
            let _ = fs::remove_file(&link);
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert_eq!(
                mapper.try_map_existing(&native(&link)),
                Err(ResourceMapError::PathNotCanonical),
                "{}",
                target.display()
            );
        }
    }
}

#[test]
fn accepts_exact_root_limit_and_rejects_limit_plus_one() {
    let tree = TempTree::new();
    let roots = |count: usize| {
        (0..count)
            .map(|index| {
                let path = tree.path().join(format!("root-{index}"));
                fs::create_dir_all(&path).unwrap();
                root(&format!("root-id-{index}"), path.canonicalize().unwrap())
            })
            .collect::<Vec<_>>()
    };
    assert!(NativeResourceMapper::new(roots(MAX_PROJECT_ROOTS)).is_ok());
    assert_eq!(
        NativeResourceMapper::new(roots(MAX_PROJECT_ROOTS + 1)).err(),
        Some(ResourceMapError::TooManyRoots)
    );
}

#[test]
fn absolute_path_byte_limit_is_checked_before_filesystem_ingress() {
    let tree = TempTree::new();
    let mapper = NativeResourceMapper::new([root("root-one", tree.path().to_owned())]).unwrap();
    let limit = LIMITS.wire.absolute_path_bytes_native_only as usize;
    #[cfg(not(windows))]
    let exact = format!("/{}", "a".repeat(limit - 1));
    #[cfg(windows)]
    let exact = format!("C:\\{}", "a".repeat(limit - 3));
    let plus_one = format!("{exact}a");

    assert_eq!(exact.len(), limit);
    assert_eq!(validate_path_bytes(&exact, true), Ok(()));
    assert_eq!(
        validate_path_bytes(&plus_one, true),
        Err(ResourceMapError::RootPathBytes)
    );
    assert_eq!(
        mapper.try_map_existing(&exact),
        Err(ResourceMapError::PathMissing)
    );
    assert_eq!(
        mapper.try_map_existing(&plus_one),
        Err(ResourceMapError::PathBytes)
    );
    assert_eq!(
        mapper.map_existing(&plus_one),
        Err(UnavailableResourceReason::Unsupported)
    );
}

#[cfg(windows)]
#[test]
fn windows_case_alias_maps_to_actual_root_relative_casing() {
    let tree = TempTree::new();
    let project = tree.path().join("ProjectCase");
    fs::create_dir_all(project.join("SourceCase")).unwrap();
    fs::write(project.join("SourceCase/FileCase.RS"), "content").unwrap();
    let project = project.canonicalize().unwrap();
    let mapper = NativeResourceMapper::new([root("root-one", project.clone())]).unwrap();
    let alias = native(&project.join("SourceCase/FileCase.RS")).to_lowercase();

    let mapped = mapper.try_map_existing(&alias).unwrap();
    assert_eq!(mapped.relative_path.as_str(), "SourceCase/FileCase.RS");
}
