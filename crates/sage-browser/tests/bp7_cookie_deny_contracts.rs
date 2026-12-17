//! BP-7 security contract: agent CDP allowlist never exposes cookie-reading methods.

use std::sync::Arc;

use sage_browser::{
    BrowserAuthority, BrowserCapabilityDispatch, BrowserCommand, BrowserDispatchPermit,
    BrowserFailure, BrowserPermissionChoice, BrowserPermissionGate, BrowserRequest, BrowserScope,
    CdpAuditEntry, DeveloperModePolicy, PendingBrowserResult, allowed_methods, dispatch,
};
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
fn bp7_agent_cdp_allowlist_denies_cookie_methods() {
    let allowed = allowed_methods();
    let scope = BrowserScope {
        session_id: "sess-bp7".to_owned(),
        tab_id: 1,
    };
    let authority =
        BrowserAuthority::attached(scope.clone(), "https://example.com", 1).expect("attached");
    let mut gate = BrowserPermissionGate::new(
        PanicIfDispatched,
        |_: &_| BrowserPermissionChoice::AllowDeveloperMode,
        authority,
    )
    .with_developer_mode(Arc::new(AllowAllDevPolicy));

    for forbidden in [
        "Network.getCookies",
        "Network.getAllCookies",
        "Network.setCookie",
        "Storage.getCookies",
        "Storage.clearCookies",
    ] {
        assert!(
            !allowed.contains(&forbidden),
            "BP-7: {forbidden} must never appear in developer::ALLOWED"
        );
        let req = BrowserRequest {
            scope: scope.clone(),
            command: BrowserCommand::Cdp {
                method: forbidden.to_owned(),
                params: Map::new(),
            },
        };
        assert_eq!(
            dispatch(&mut gate, req),
            Err(BrowserFailure::Denied),
            "BP-7: agent CDP gate must deny {forbidden}"
        );
    }
}

#[test]
fn bp8_download_folder_refuses_unc_and_registry_enforces_caps() {
    use std::path::Path;
    use std::time::Duration;

    use sage_browser::{
        DownloadDeadline, DownloadRegistry, MAX_ACTIVE_DOWNLOADS, MAX_DOWNLOADS,
        NavigationProvenance, admit_download_folder_before, is_dangerous, is_unc_download_path,
        sanitize_file_name,
    };

    let deadline = DownloadDeadline::after(Duration::from_secs(3));
    for bad in [
        r"\\fileserver\share\downloads",
        "//fileserver/share/downloads",
        r"\\?\UNC\fileserver\share\downloads",
        "relative/downloads",
    ] {
        assert!(
            admit_download_folder_before(Path::new(bad), deadline).is_none(),
            "BP-8: must refuse non-local/UNC folder {bad}"
        );
    }
    assert!(is_unc_download_path(Path::new(r"\\host\share\a")));
    let local = std::env::temp_dir().join(format!("sage-bp8-folder-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&local);
    assert!(admit_download_folder_before(&local, deadline).is_some());
    assert_eq!(sanitize_file_name("../../evil name.txt"), "evil name.txt");
    assert!(is_dangerous("installer.exe") && !is_dangerous("notes.txt"));

    let mut reg = DownloadRegistry::default();
    reg.set_provenance("t1", NavigationProvenance::User);
    for i in 0..MAX_ACTIVE_DOWNLOADS {
        reg.begin("t1", "https://example.com/a", &format!("f{i}.txt"))
            .expect("within active cap");
    }
    assert!(
        reg.begin("t1", "https://example.com/a", "overflow.txt")
            .is_err(),
        "BP-8: 9th concurrent download must be rejected"
    );
    let first_id = *reg.entries.keys().next().unwrap();
    assert!(reg.settle(first_id, "completed"));
    assert!(reg.remove_finished(first_id));
    for i in 0..(MAX_DOWNLOADS + 4) {
        let id = reg
            .begin("t1", "https://example.com/a", &format!("done{i}.txt"))
            .expect("settled frees active slot");
        assert!(reg.settle(id, "completed"));
    }
    assert!(reg.entries.len() <= MAX_DOWNLOADS);
    assert!(!reg.clear_finished().is_empty());
    let _ = std::fs::remove_dir_all(&local);
}

#[test]
fn wave47_staging_cross_volume_replace_and_opaque_origin_contracts() {
    use sage_browser::{
        DownloadDeadline, DownloadPublishMode, DownloadRegistry, NavigationProvenance,
        publish_staged,
    };
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    let base = std::env::temp_dir().join(format!("sage-w47-stg-{}", uuid::Uuid::new_v4()));
    let src_dir = base.join("src");
    let dst_dir = base.join("dst");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::create_dir_all(&dst_dir).unwrap();

    // P2-1 / P3-1: public publish_staged streams multi-MB file cleanly with zero orphans.
    let payload = vec![0x5Au8; 2 * 1024 * 1024];
    let staged_ok = src_dir.join("large.bin");
    std::fs::write(&staged_ok, &payload).unwrap();
    let cancel = AtomicBool::new(false);
    let mut progress_calls = 0usize;
    let landed = publish_staged(
        &staged_ok,
        &dst_dir,
        "large.bin",
        DownloadPublishMode::Unique,
        DownloadDeadline::after(Duration::from_secs(3)),
        &cancel,
        &mut |_, _| progress_calls += 1,
    )
    .expect("public publish_staged succeeds");
    assert_eq!(std::fs::read(&landed).unwrap().len(), payload.len());
    assert!(!staged_ok.exists(), "source removed only after Ok publish");
    let orphans: Vec<_> = std::fs::read_dir(&dst_dir)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".sage-download-")
        })
        .collect();
    assert!(
        orphans.is_empty(),
        "P2-1: zero .sage-download-* orphans: {orphans:?}"
    );

    // P2-1 / P3-2 / P3-3: canceled publish preserves staged source, returns Interrupted, leaves 0 orphans.
    let staged_fail = src_dir.join("retryable.bin");
    std::fs::write(&staged_fail, b"keep-for-retry").unwrap();
    let canceled = AtomicBool::new(true);
    let err = publish_staged(
        &staged_fail,
        &dst_dir,
        "retryable.bin",
        DownloadPublishMode::Unique,
        DownloadDeadline::after(Duration::from_secs(3)),
        &canceled,
        &mut |_, _| {},
    )
    .expect_err("canceled publish must fail");
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    assert_eq!(
        std::fs::read(&staged_fail).unwrap(),
        b"keep-for-retry",
        "P2-1/P3-3: staged source must survive publish failure"
    );
    let orphans2: Vec<_> = std::fs::read_dir(&dst_dir)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".sage-download-")
        })
        .collect();
    assert!(
        orphans2.is_empty(),
        "P2-1: cleanup removes temp dir on failure"
    );

    // P3-1: ReplaceConfirmed overwrites an existing target; Unique allocates (1).
    let staged_rep = src_dir.join("replace.txt");
    std::fs::write(&staged_rep, b"v2").unwrap();
    std::fs::write(dst_dir.join("target.txt"), b"v1").unwrap();
    let out = publish_staged(
        &staged_rep,
        &dst_dir,
        "target.txt",
        DownloadPublishMode::ReplaceConfirmed,
        DownloadDeadline::after(Duration::from_secs(3)),
        &cancel,
        &mut |_, _| {},
    )
    .expect("confirmed Save As replacement succeeds");
    assert_eq!(out, dst_dir.join("target.txt"));
    assert_eq!(std::fs::read(&out).unwrap(), b"v2");

    // P3-13: opaque data:/blob: source stores empty origin (no fake about.blank), while file: fails.
    let mut reg = DownloadRegistry::default();
    reg.set_provenance("t1", NavigationProvenance::User);
    let id = reg
        .begin("t1", "", "blob.txt")
        .expect("opaque empty source admitted");
    assert_eq!(reg.entries.get(&id).unwrap().source, "");
    assert!(
        reg.begin("t1", "file:///C:/Windows/win.ini", "x.txt")
            .is_err()
    );

    // W49-P3-14: black-box public publish_staged contract (cancel returns Interrupted without
    // consuming source; normal publish delivers full payload cleanly).
    let big_src = src_dir.join("big.bin");
    let big_bytes = vec![0xA5u8; 256 * 1024];
    std::fs::write(&big_src, &big_bytes).unwrap();
    let canceled = AtomicBool::new(true);
    let err = publish_staged(
        &big_src,
        &dst_dir,
        "big.bin",
        DownloadPublishMode::Unique,
        DownloadDeadline::after(Duration::from_secs(3)),
        &canceled,
        &mut |_, _| {},
    )
    .expect_err("canceled publish_staged must return Interrupted");
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    assert!(
        big_src.exists(),
        "canceled publish_staged keeps source intact"
    );
    let published = publish_staged(
        &big_src,
        &dst_dir,
        "big.bin",
        DownloadPublishMode::Unique,
        DownloadDeadline::after(Duration::from_secs(3)),
        &cancel,
        &mut |_, _| {},
    )
    .expect("uncanceled publish_staged delivers full payload");
    assert_eq!(std::fs::read(&published).unwrap().len(), big_bytes.len());

    // W55-P2-4: rate-bounded title coalescing flushes the FINAL title ("Tick 100") on next
    // navigation/commit (never losing late titles or flooding writes), and SPA same-document
    // visits reset title tracking so route B records its own title ("Video X"), not "Home".
    {
        let hist = sage_browser::BrowsingHistory::open(base.join("hist.sqlite"));
        let mut nav = sage_browser::TabNavigation::new(false);
        assert!(nav.start(1));
        assert!(nav.finish("browser-1", 1, Some("https://ticker.example/page"), &hist));
        assert!(nav.set_document_title(
            "browser-1",
            "https://ticker.example/page",
            "Initial Title",
            &hist,
        ));
        for i in 1..=100 {
            assert!(nav.set_document_title(
                "browser-1",
                "https://ticker.example/page",
                &format!("Tick {i}"),
                &hist,
            ));
        }
        assert_eq!(nav.title.as_deref(), Some("Tick 100"));
        assert!(nav.start(2));
        assert!(nav.finish("browser-1", 2, Some("https://spa.example/home"), &hist));
        assert!(nav.set_document_title("browser-1", "https://spa.example/home", "Home", &hist));
        nav.source_changed_with_kind("browser-1", "https://spa.example/watch?v=1", true, &hist);
        assert!(nav.set_document_title(
            "browser-1",
            "https://spa.example/watch?v=1",
            "Video X",
            &hist,
        ));
        assert!(nav.start(3));
        assert!(nav.finish("browser-1", 3, Some("https://api.example/raw.json"), &hist));
        assert!(!nav.set_document_title("browser-1", "https://api.example/raw.json", "", &hist));
        let visits = hist.page(String::new(), None, 16).unwrap().visits;
        let ticker = visits
            .iter()
            .find(|v| v.url == "https://ticker.example/page")
            .expect("ticker visit present");
        assert_eq!(
            ticker.title.as_deref(),
            Some("Tick 100"),
            "W55-P2-4: coalesced history title must flush the final title on navigation"
        );
        let spa_b = visits
            .iter()
            .find(|v| v.url == "https://spa.example/watch?v=1")
            .expect("SPA route B visit present");
        assert_eq!(
            spa_b.title.as_deref(),
            Some("Video X"),
            "W55-P2-4: SPA same-document route must record its own title, not previous page's"
        );
        let raw_json = visits
            .iter()
            .find(|v| v.url == "https://api.example/raw.json")
            .expect("untitled JSON visit present");
        assert_eq!(raw_json.title, None);
    }

    // M6 (already working, now locked by a black-box contract test): >4 KiB multibyte UTF-8
    // console output never panics and preserves valid UTF-8 boundaries.
    {
        let mut rings = sage_browser::DiagnosticRings::default();
        let long_cjk = "東京🚀".repeat(1500);
        rings.push_console("log", &long_cjk);
        let (_, entries) = rings.console(None, 8).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].text.is_empty() && entries[0].text.len() <= long_cjk.len());
    }

    let _ = std::fs::remove_dir_all(&base);
}

/// W57-P2-4: deterministic mid-copy cancel on any single volume. Cancel is raised from the
/// first progress callback, so the chunked copy stops at a known chunk with no busy-spin.
#[test]
fn w57_mid_copy_cancel_is_interrupted_without_partial_output() {
    use sage_browser::{DownloadPublishMode, publish_by_copy};
    use std::sync::atomic::{AtomicBool, Ordering};

    let base = std::env::temp_dir().join(format!("sage-w57-midcopy-{}", uuid::Uuid::new_v4()));
    let dst = base.join("dst");
    std::fs::create_dir_all(&dst).unwrap();
    let src = base.join("big.bin");
    std::fs::write(&src, vec![0x5Au8; 1024 * 1024]).unwrap();
    let cancel = AtomicBool::new(false);
    let mut progress = Vec::new();
    let err = publish_by_copy(
        &src,
        &dst,
        "big.bin",
        DownloadPublishMode::Unique,
        &cancel,
        &mut |done, total| {
            progress.push((done, total));
            cancel.store(true, Ordering::Release);
        },
    )
    .expect_err("mid-copy cancel must fail the publish");
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    assert_eq!(
        progress,
        [(64 * 1024, 1024 * 1024)],
        "stopped after one chunk"
    );
    assert_eq!(std::fs::metadata(&src).unwrap().len(), 1024 * 1024);
    assert_eq!(
        std::fs::read_dir(&dst).unwrap().count(),
        0,
        "no destination file and no .sage-download-* staging left behind"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// W57-P2-6(c): a coalesced history title still pending when the tab closes is flushed by
/// the close/hide/idle flush and lands as the final title exactly once.
#[test]
fn w57_pending_history_title_flushes_on_tab_close() {
    let base = std::env::temp_dir().join(format!("sage-w57-title-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let hist = sage_browser::BrowsingHistory::open(base.join("hist.sqlite"));
    let mut nav = sage_browser::TabNavigation::new(false);
    let url = "https://close.example/page";
    assert!(nav.start(1) && nav.finish("browser-9", 1, Some(url), &hist));
    for title in ["First", "Second", "Final"] {
        assert!(nav.set_document_title("browser-9", url, title, &hist));
    }
    assert!(
        nav.has_pending_title(),
        "later titles coalesce while rate-bound"
    );
    nav.flush_pending_title("browser-9", &hist);
    assert!(!nav.has_pending_title());
    nav.flush_pending_title("browser-9", &hist);
    let visits = hist.page(String::new(), None, 16).unwrap().visits;
    let visit = visits
        .iter()
        .find(|v| v.url == url)
        .expect("visit recorded");
    assert_eq!(visit.title.as_deref(), Some("Final"));
    let _ = std::fs::remove_dir_all(&base);
}
