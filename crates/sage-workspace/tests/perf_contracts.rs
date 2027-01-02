use std::{
    borrow::Cow,
    fs,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::Duration,
};

use sage_core::error::AppError;
use sage_domain::{editor::TextEncoding, resource::ResourceRef};
use sage_test_support::temp_dir::TestTempDir;
use sage_workspace::{
    ListDirectoryOptions, Workspace, decode_text, decode_text_slice,
    dir_cache::{
        self, DirCache, InvalidationOutcome, is_ignore_or_repo_rule_path, is_sage_atomic_temp_name,
    },
    path_index::{
        self, IndexInputs, MAX_TARGETED_PATCH_DIRS, PatchOutcome,
        query::{Outcome, QuickOpenQuery},
    },
    search::{SearchControl, WorkspaceSearchOptions, search_workspaces_detailed},
};

static INDEX_LOCK: Mutex<()> = Mutex::new(());

fn browse_all(inputs: &IndexInputs) -> (Vec<String>, bool) {
    path_index::focus_project(&inputs.project_id);
    let ticket = path_index::ticket();
    let query = QuickOpenQuery {
        text: "",
        limit: 10_000,
        generation: None,
        session: 1,
        recent: &[],
        browse: true,
    };
    let Outcome::Ready {
        results, readied, ..
    } = path_index::query::run(inputs, &query, ticket)
    else {
        panic!("quick open query unexpectedly superseded");
    };
    let mut paths: Vec<String> = results.into_iter().map(|r| r.relative_path).collect();
    paths.sort();
    (paths, readied.built)
}

#[test]
fn dir_cache_reuses_listings_and_negative_probes_filters_atomic_temps_and_invalidates_rules() {
    let dir = TestTempDir::new("sage-dir-cache-contract");
    fs::create_dir_all(dir.join("a/b/c")).unwrap();
    fs::create_dir_all(dir.join("a/b/d")).unwrap();
    fs::write(dir.join("a/b/c/file.rs"), "fn main() {}\n").unwrap();
    fs::write(dir.join("a/b/d/other.rs"), "fn other() {}\n").unwrap();
    fs::write(dir.join("a/b/c/user.tmp"), "keep\n").unwrap();
    fs::write(
        dir.join("a/b/c/.file.rs.sage-12345678-1234-4234-8234-123456789abc.tmp"),
        "temp\n",
    )
    .unwrap();
    fs::write(
        dir.join("a/b/c/.sage-write-12345678-1234-4234-8234-123456789abc.tmp"),
        "temp\n",
    )
    .unwrap();

    // Atomic-temp and ignore-rule path classifiers.
    assert!(is_sage_atomic_temp_name(
        ".file.rs.sage-12345678-1234-4234-8234-123456789abc.tmp"
    ));
    assert!(is_sage_atomic_temp_name(
        ".sage-acp-12345678-1234-4234-8234-123456789abc.tmp"
    ));
    assert!(!is_sage_atomic_temp_name("user.tmp"));
    assert!(!is_sage_atomic_temp_name(".user.tmp"));
    for rule_path in [
        ".gitignore",
        "src/.ignore",
        ".git/info/exclude",
        "sub/.git",
        ".git/commondir",
    ] {
        assert!(is_ignore_or_repo_rule_path(rule_path), "{rule_path}");
    }
    assert!(!is_ignore_or_repo_rule_path("src/main.rs"));

    let ws = Workspace::open("proj-dir-cache", "root-1", &dir).unwrap();
    let cache = DirCache::new();
    let opts = ListDirectoryOptions {
        max_entries: Some(500),
        include_byte_len: false,
        hide_ignored: true,
        excluded: None,
        skip_root_target: true,
        ignore_rules: None,
    };
    let ref_c = ResourceRef {
        root_id: "root-1".into(),
        relative_path: "a/b/c".into(),
    };
    let ref_d = ResourceRef {
        root_id: "root-1".into(),
        relative_path: "a/b/d".into(),
    };

    // Cold list of a/b/c filters Sage atomic temp files while keeping user.tmp.
    let first = ws
        .list_directory_with_cache(&cache, &ref_c, opts.clone(), Some(1), false)
        .unwrap();
    let names: Vec<_> = first.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["file.rs", "user.tmp"]);
    let after_first = cache.stats();
    assert_eq!(after_first.listing_misses, 1);
    assert_eq!(after_first.listing_hits, 0);
    assert_eq!(after_first.rule_probes, 4); // "", "a", "a/b", "a/b/c"

    // Warm repeat in same generation hits listing cache with 0 new probes or misses.
    let repeat = ws
        .list_directory_with_cache(&cache, &ref_c, opts.clone(), Some(1), false)
        .unwrap();
    assert_eq!(repeat.entries.len(), first.entries.len());
    let after_repeat = cache.stats();
    assert_eq!(after_repeat.listing_hits, 1);
    assert_eq!(after_repeat.listing_misses, 1);
    assert_eq!(after_repeat.rule_probes, after_first.rule_probes);

    // Sibling a/b/d reuses cached negative probes for "", "a", "a/b" -> only 1 new probe!
    let sibling = ws
        .list_directory_with_cache(&cache, &ref_d, opts.clone(), Some(1), false)
        .unwrap();
    assert_eq!(sibling.entries[0].name, "other.rs");
    assert_eq!(cache.stats().rule_probes, after_first.rule_probes + 1);

    // Pure Sage atomic temp churn never evicts listings or advances ignore_gen.
    let gen_before = cache.ignore_generation("proj-dir-cache", "root-1");
    assert_eq!(
        cache.invalidate_paths(
            "proj-dir-cache",
            "root-1",
            &["a/b/c/.file.rs.sage-12345678-1234-4234-8234-123456789abc.tmp".into()],
            false
        ),
        InvalidationOutcome::IgnoredAtomicTemp
    );
    assert_eq!(
        cache.ignore_generation("proj-dir-cache", "root-1"),
        gen_before
    );
    let _ = ws
        .list_directory_with_cache(&cache, &ref_c, opts.clone(), Some(1), false)
        .unwrap();
    assert_eq!(cache.stats().listing_hits, 2);

    // Ignore file edit triggers FullRoot invalidation and hides newly ignored files.
    fs::write(dir.join(".gitignore"), "*.tmp\n").unwrap();
    assert_eq!(
        cache.invalidate_paths("proj-dir-cache", "root-1", &[".gitignore".into()], false),
        InvalidationOutcome::FullRoot
    );
    assert_ne!(
        cache.ignore_generation("proj-dir-cache", "root-1"),
        gen_before
    );
    let after_ignore = ws
        .list_directory_with_cache(&cache, &ref_c, opts.clone(), Some(1), false)
        .unwrap();
    assert_eq!(
        after_ignore
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        ["file.rs"]
    );

    // Explicit force_refresh bypasses cache and picks up an unnotified disk creation.
    fs::write(dir.join("a/b/c/fresh.rs"), "fn fresh() {}\n").unwrap();
    let refreshed = ws
        .list_directory_with_cache(&cache, &ref_c, opts, Some(1), true)
        .unwrap();
    assert!(refreshed.entries.iter().any(|e| e.name == "fresh.rs"));
}

#[test]
fn path_index_targeted_subtree_patch_and_shared_dir_cache_contracts() {
    let _turn = INDEX_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = TestTempDir::new("sage-path-index-patch");
    for pkg in 0..30 {
        let sub = dir.join(format!("pkg_{pkg:02}"));
        fs::create_dir_all(&sub).unwrap();
        for file in 0..10 {
            fs::write(sub.join(format!("f_{file:02}.rs")), "").unwrap();
        }
    }
    let root = dir.canonicalize().unwrap();
    let inputs = IndexInputs {
        project_id: "proj-patch-test".into(),
        roots: vec![("root-a".into(), root.clone())],
        use_ignore_files: true,
        files_exclude: Vec::new(),
        global_excludes: sage_workspace::ignore_rules::global_excludes_path(),
    };
    path_index::set_watched(&inputs.project_id, true);

    let (initial_paths, built) = browse_all(&inputs);
    assert!(built);
    assert_eq!(initial_paths.len(), 300);

    // Explorer cached listing reuses ignore chains populated by the PathIndex build.
    let ws = Workspace::open(&inputs.project_id, "root-a", &root).unwrap();
    let hits_before = dir_cache::stats().chain_hits;
    let _ = ws
        .list_directory_cached(
            &ResourceRef {
                root_id: "root-a".into(),
                relative_path: "pkg_05".into(),
            },
            ListDirectoryOptions::default(),
            Some(1),
            false,
        )
        .unwrap();
    assert!(
        dir_cache::stats().chain_hits > hits_before,
        "Explorer listing should reuse folder chains built by PathIndex"
    );

    // Atomic-temp churn leaves PathIndex warm with zero re-walk.
    assert_eq!(
        path_index::notify_paths_changed(
            &inputs.project_id,
            "root-a",
            &["pkg_05/.f_00.rs.sage-12345678-1234-4234-8234-123456789abc.tmp".into()],
            false
        ),
        PatchOutcome::IgnoredAtomicTemp
    );
    let (_, rebuilt) = browse_all(&inputs);
    assert!(!rebuilt);

    // Single-file creation patches in place with 0 directory enumerations.
    fs::write(root.join("pkg_05/added.rs"), "").unwrap();
    assert_eq!(
        path_index::notify_paths_changed(
            &inputs.project_id,
            "root-a",
            &["pkg_05/added.rs".into()],
            false
        ),
        PatchOutcome::Patched {
            dirs_walked: 0,
            files_removed: 0,
            files_added: 1,
        }
    );
    let (paths_after_add, rebuilt) = browse_all(&inputs);
    assert!(!rebuilt);
    assert_eq!(paths_after_add.len(), 301);
    assert!(paths_after_add.iter().any(|p| p == "pkg_05/added.rs"));

    // Subtree rename walks only the renamed folder (not the 29 untouched folders!).
    fs::rename(root.join("pkg_03"), root.join("pkg_03_renamed")).unwrap();
    let patch = path_index::notify_paths_changed(
        &inputs.project_id,
        "root-a",
        &["pkg_03".into(), "pkg_03_renamed".into()],
        false,
    );
    assert_eq!(
        patch,
        PatchOutcome::Patched {
            dirs_walked: 1,
            files_removed: 10,
            files_added: 10,
        }
    );
    let (patched_paths, rebuilt) = browse_all(&inputs);
    assert!(!rebuilt);
    assert!(!patched_paths.iter().any(|p| p.starts_with("pkg_03/")));
    assert!(
        patched_paths
            .iter()
            .filter(|p| p.starts_with("pkg_03_renamed/"))
            .count()
            == 10
    );

    // Root-level dirty dir patch handles top-level rename without walking unrelated subdirs.
    fs::rename(root.join("pkg_04"), root.join("pkg_04_renamed")).unwrap();
    let dir_patch = path_index::patch_dirty_dirs(&inputs.project_id, "root-a", &[String::new()]);
    assert_eq!(
        dir_patch,
        PatchOutcome::Patched {
            dirs_walked: 2, // root shallow + pkg_04_renamed
            files_removed: 10,
            files_added: 10,
        }
    );
    let (after_dir_patch, rebuilt) = browse_all(&inputs);
    assert!(!rebuilt);

    // Verify patched index matches a fresh full walk byte-for-byte.
    path_index::invalidate_project(&inputs.project_id);
    let (fresh_paths, rebuilt) = browse_all(&inputs);
    assert!(rebuilt);
    assert_eq!(after_dir_patch, fresh_paths);

    // Ignore-rule change and >MAX_TARGETED_PATCH_DIRS fall back to Invalidated.
    fs::write(root.join(".ignore"), "pkg_00/\n").unwrap();
    assert_eq!(
        path_index::notify_paths_changed(&inputs.project_id, "root-a", &[".ignore".into()], false),
        PatchOutcome::Invalidated
    );
    let (after_ignore, rebuilt) = browse_all(&inputs);
    assert!(rebuilt);
    assert!(!after_ignore.iter().any(|p| p.starts_with("pkg_00/")));

    let too_many_dirs: Vec<String> = (0..=MAX_TARGETED_PATCH_DIRS)
        .map(|i| format!("pkg_{i:02}"))
        .collect();
    assert_eq!(
        path_index::patch_dirty_dirs(&inputs.project_id, "root-a", &too_many_dirs),
        PatchOutcome::Invalidated
    );

    path_index::set_watched(&inputs.project_id, false);
    path_index::forget_project(&inputs.project_id);
}

#[test]
fn search_cancellation_stops_reads_early_wakes_future_and_slice_decode_matches() {
    // 1. decode_text_slice parity and zero-copy borrowing on UTF-8.
    let utf8 = b"hello world\n";
    let (cow, enc) = decode_text_slice(utf8).unwrap();
    assert!(matches!(cow, Cow::Borrowed("hello world\n")));
    assert_eq!(enc, TextEncoding::Utf8);

    let utf8_bom = b"\xef\xbb\xbfhello\n";
    let (cow, enc) = decode_text_slice(utf8_bom).unwrap();
    assert!(matches!(cow, Cow::Borrowed("hello\n")));
    assert_eq!(enc, TextEncoding::Utf8WithBom);

    let utf16_bytes: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("caf\u{e9}\n".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    for sample in [utf16_bytes.as_slice(), b"caf\xe9\n".as_slice()] {
        let (slice_text, slice_enc) = decode_text_slice(sample).unwrap();
        let (owned_text, owned_enc) = decode_text(sample.to_vec()).unwrap();
        assert_eq!(&*slice_text, owned_text);
        assert_eq!(slice_enc, owned_enc);
    }
    assert!(decode_text_slice(b"abc\0def").is_err());

    // 2. Pure-std SearchControl::cancelled() future wakes immediately on cancel.
    struct FlagWaker(AtomicBool);
    impl Wake for FlagWaker {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::Release);
        }
    }
    let wake_control = SearchControl::default();
    let flag = Arc::new(FlagWaker(AtomicBool::new(false)));
    let waker = Waker::from(Arc::clone(&flag));
    let mut cx = Context::from_waker(&waker);
    let mut fut = Box::pin(wake_control.cancelled());
    assert!(matches!(Pin::as_mut(&mut fut).poll(&mut cx), Poll::Pending));
    wake_control.cancel();
    assert!(flag.0.load(Ordering::Acquire));
    assert!(matches!(
        Pin::as_mut(&mut fut).poll(&mut cx),
        Poll::Ready(())
    ));

    // 3. Pre-cancelled search opens 0 files and reads 0 bytes.
    let dir = TestTempDir::new("sage-search-cancel");
    let body = "export const filler = 'nothing_here_yet';\n".repeat(30_000); // ~1.26 MiB each
    let total_files = 48usize;
    for idx in 0..total_files {
        fs::write(dir.join(format!("big_{idx:03}.ts")), &body).unwrap();
    }
    let total_bytes = (body.len() * total_files) as u64;
    let ws = Workspace::open("proj-cancel", "root-1", &dir).unwrap();
    let pre = SearchControl::default();
    pre.cancel();
    assert!(matches!(
        search_workspaces_detailed(
            std::slice::from_ref(&ws),
            "needle_that_matches_nothing",
            &WorkspaceSearchOptions::default(),
            &pre,
        ),
        Err(AppError::TaskInterrupted(_))
    ));
    assert_eq!(pre.files_opened(), 0);
    assert_eq!(pre.bytes_read(), 0);
    assert_eq!(pre.matches_found(), 0);

    // 4. Mid-scan cancellation stops workers before reading all 48 x 1.26 MiB files.
    let live = SearchControl::default();
    let canceller = {
        let control = live.clone();
        thread::spawn(move || {
            for _ in 0..2_000 {
                if control.bytes_read() > 0 {
                    control.cancel();
                    return;
                }
                thread::sleep(Duration::from_micros(200));
            }
            control.cancel();
        })
    };
    let result = search_workspaces_detailed(
        &[ws],
        "needle_that_matches_nothing",
        &WorkspaceSearchOptions::default(),
        &live,
    );
    canceller.join().unwrap();
    assert!(matches!(result, Err(AppError::TaskInterrupted(_))));
    assert_eq!(live.matches_found(), 0);
    assert!(
        live.bytes_read() < total_bytes,
        "mid-scan cancel must stop before reading full corpus ({} vs {})",
        live.bytes_read(),
        total_bytes
    );
}
