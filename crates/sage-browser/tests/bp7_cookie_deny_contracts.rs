use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use sage_browser::{
    BrowserAuthority, BrowserCapabilityDispatch, BrowserCommand, BrowserDispatchPermit,
    BrowserFailure, BrowserPermissionChoice, BrowserPermissionGate, BrowserRequest, BrowserScope,
    BrowsingHistory, CdpAuditEntry, DeveloperModePolicy, DownloadDeadline, DownloadPublishMode,
    DownloadRegistry, MAX_DOWNLOADS, NavigationProvenance, PendingBrowserResult, TabNavigation,
    admit_download_folder_before, dispatch, is_dangerous, publish_by_copy, publish_staged,
    sanitize_file_name,
};
use sage_test_support::temp_dir::TestTempDir;
use serde_json::Map;

struct AllowAllDevPolicy;
impl DeveloperModePolicy for AllowAllDevPolicy {
    fn enabled(&self) -> bool {
        true
    }
    fn granted(&self, _session: &str, _origin: &str) -> bool {
        true
    }
    fn grant(&self, _session: &str, _origin: &str) -> bool {
        true
    }
    fn audit(&self, _entry: CdpAuditEntry) -> bool {
        true
    }
}

struct PanicIfDispatched;
impl BrowserCapabilityDispatch for PanicIfDispatched {
    fn dispatch(
        &mut self,
        request: &BrowserRequest,
        _permit: BrowserDispatchPermit,
    ) -> Result<PendingBrowserResult, BrowserFailure> {
        panic!("forbidden CDP command must never reach dispatch: {request:?}")
    }
}

#[test]
fn developer_mode_never_lets_an_agent_reach_cookies() {
    let scope = BrowserScope {
        session_id: "session-1".into(),
        tab_id: 1,
    };
    let mut gate = BrowserPermissionGate::new(
        PanicIfDispatched,
        |_: &_| BrowserPermissionChoice::AllowDeveloperMode,
        BrowserAuthority::attached(scope.clone(), "https://example.com", 1).unwrap(),
    )
    .with_developer_mode(Arc::new(AllowAllDevPolicy));
    for method in [
        "Network.getCookies",
        "Network.getAllCookies",
        "Network.setCookie",
        "Storage.getCookies",
        "Storage.clearCookies",
    ] {
        let request = BrowserRequest {
            scope: scope.clone(),
            command: BrowserCommand::Cdp {
                method: method.into(),
                params: Map::new(),
            },
        };
        let outcome = dispatch(&mut gate, request);
        assert_eq!(outcome, Err(BrowserFailure::Denied), "{method}");
    }
}

#[test]
fn downloads_only_go_to_a_local_folder_under_a_safe_name() {
    let deadline = DownloadDeadline::after(Duration::from_secs(3));
    for folder in [
        r"\\fileserver\share\downloads",
        "//fileserver/share/downloads",
        r"\\?\UNC\fileserver\share\downloads",
        "relative/downloads",
    ] {
        let admitted = admit_download_folder_before(Path::new(folder), deadline);
        assert!(admitted.is_none(), "{folder}");
    }
    let local = TestTempDir::new("sage-downloads");
    assert!(admit_download_folder_before(&local, deadline).is_some());
    assert_eq!(sanitize_file_name("../../evil name.txt"), "evil name.txt");
    assert!(is_dangerous("installer.exe") && !is_dangerous("notes.txt"));
}

#[test]
fn finished_downloads_are_bounded_and_can_be_cleared() {
    let mut downloads = DownloadRegistry::default();
    downloads.set_provenance("t1", NavigationProvenance::User);
    for index in 0..MAX_DOWNLOADS + 4 {
        let name = format!("done{index}.txt");
        let id = downloads
            .begin("t1", "https://example.com/a", &name)
            .unwrap();
        assert!(downloads.settle(id, "completed"));
    }
    assert_eq!(downloads.entries.len(), MAX_DOWNLOADS);
    assert_eq!(downloads.clear_finished().len(), MAX_DOWNLOADS);
    assert!(downloads.entries.is_empty());
}

fn publish(
    source: &Path,
    folder: &Path,
    mode: DownloadPublishMode,
    cancelled: bool,
) -> io::Result<PathBuf> {
    publish_staged(
        source,
        folder,
        "report.bin",
        mode,
        DownloadDeadline::after(Duration::from_secs(3)),
        &AtomicBool::new(cancelled),
        &mut |_, _| {},
    )
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_staged_download_is_published_whole_or_stays_staged() {
    let base = TestTempDir::new("sage-publish");
    let folder = base.join("folder");
    fs::create_dir(&folder).unwrap();
    let staged = base.join("staged.bin");
    let unique = DownloadPublishMode::Unique;
    let payload = vec![0x5A; 2 * 1024 * 1024];
    fs::write(&staged, &payload).unwrap();

    let cancelled = publish(&staged, &folder, unique, true).unwrap_err();
    assert_eq!(cancelled.kind(), io::ErrorKind::Interrupted);
    assert!(names(&folder).is_empty());
    assert_eq!(fs::read(&staged).unwrap(), payload);

    let landed = publish(&staged, &folder, unique, false).unwrap();
    assert_eq!(fs::read(&landed).unwrap(), payload);
    assert!(!staged.exists());

    fs::write(&staged, b"v2").unwrap();
    let replace = DownloadPublishMode::ReplaceConfirmed;
    let replaced = publish(&staged, &folder, replace, false).unwrap();
    assert_eq!(replaced, landed);
    assert_eq!(fs::read(&replaced).unwrap(), b"v2");
    assert_eq!(names(&folder), ["report.bin"]);
}

#[test]
fn a_copy_cancelled_partway_leaves_no_partial_file() {
    let base = TestTempDir::new("sage-publish");
    let folder = base.join("folder");
    fs::create_dir(&folder).unwrap();
    let source = base.join("big.bin");
    fs::write(&source, vec![0x5A; 1024 * 1024]).unwrap();
    let cancel = AtomicBool::new(false);
    let mut progress = Vec::new();
    let error = publish_by_copy(
        &source,
        &folder,
        "big.bin",
        DownloadPublishMode::Unique,
        &cancel,
        &mut |done, total| {
            progress.push((done, total));
            cancel.store(true, Ordering::Release);
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert_eq!(progress, [(64 * 1024, 1024 * 1024)]);
    assert_eq!(fs::metadata(&source).unwrap().len(), 1024 * 1024);
    assert!(names(&folder).is_empty());
}

#[test]
fn history_keeps_the_last_title_of_each_page() {
    let base = TestTempDir::new("sage-titles");
    let history = BrowsingHistory::open(base.join("history.sqlite"));
    let mut tab = TabNavigation::new(false);
    let ticker = "https://ticker.example/page";
    let home = "https://spa.example/home";
    let video = "https://spa.example/watch?v=1";
    let untitled = "https://api.example/raw.json";
    let closing = "https://close.example/page";

    assert!(tab.start(1) && tab.finish("browser-1", 1, Some(ticker), &history));
    for index in 0..=100 {
        let title = format!("Tick {index}");
        assert!(tab.set_document_title("browser-1", ticker, &title, &history));
    }
    assert!(tab.start(2) && tab.finish("browser-1", 2, Some(home), &history));
    assert!(tab.set_document_title("browser-1", home, "Home", &history));
    tab.source_changed_with_kind("browser-1", video, true, &history);
    assert!(tab.set_document_title("browser-1", video, "Video", &history));
    assert!(tab.start(3) && tab.finish("browser-1", 3, Some(untitled), &history));
    assert!(!tab.set_document_title("browser-1", untitled, "", &history));
    assert!(tab.start(4) && tab.finish("browser-1", 4, Some(closing), &history));
    for title in ["First", "Final"] {
        assert!(tab.set_document_title("browser-1", closing, title, &history));
    }
    assert!(tab.has_pending_title());
    tab.flush_pending_title("browser-1", &history);
    assert!(!tab.has_pending_title());

    let visits = history.page(String::new(), None, 16).unwrap().visits;
    for (url, title) in [
        (ticker, Some("Tick 100")),
        (video, Some("Video")),
        (untitled, None),
        (closing, Some("Final")),
    ] {
        let visit = visits.iter().find(|visit| visit.url == url).unwrap();
        assert_eq!(visit.title.as_deref(), title, "{url}");
    }
}
