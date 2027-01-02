use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use sage_browser::submit_download;
use sage_gpui_core::browser::{
    DownloadRowState, browser_downloads_snapshot, cancel_download, clear_finished_downloads,
    complete_save_as_download, discard_dangerous_download, handle_cdp_download_event,
    keep_dangerous_download, open_download, retry_download, sync_download_preferences,
    take_download_toasts,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::BrowserPreferences;
use serde_json::json;

static DOWNLOADS: Mutex<()> = Mutex::new(());

fn claim_downloads() -> MutexGuard<'static, ()> {
    let guard = DOWNLOADS.lock().unwrap_or_else(PoisonError::into_inner);
    forget_downloads();
    guard
}

fn wait_for_download_worker() {
    let (done, finished) = mpsc::channel();
    assert!(submit_download(move || done.send(()).unwrap()));
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
}

fn forget_downloads() {
    for row in browser_downloads_snapshot() {
        cancel_download(row.id);
    }
    clear_finished_downloads();
    take_download_toasts();
    wait_for_download_worker();
    let _ = std::fs::remove_dir(staging_folder());
}

fn save_downloads_to(folder: &Path) {
    sync_download_preferences(&BrowserPreferences {
        download_dir: Some(folder.display().to_string()),
        ask_download: false,
        ..BrowserPreferences::default()
    });
}

fn begin_download(id: &str, url: &str, tab: &str, name: &str) {
    assert!(handle_cdp_download_event(&json!({
        "method": "Browser.downloadWillBegin",
        "params": { "guid": id, "frameId": tab, "url": url, "suggestedFilename": name }
    })));
}

fn staging_folder() -> PathBuf {
    std::env::temp_dir().join(format!("sage-downloads-staging-{}", std::process::id()))
}

fn staged_download(id: &str) -> PathBuf {
    staging_folder().join(id)
}

fn stage_download(id: &str, body: &str) {
    std::fs::create_dir_all(staging_folder()).unwrap();
    std::fs::write(staged_download(id), body).unwrap();
}

fn finish_download(id: &str, name: &str, body: &str) {
    begin_download(id, &format!("http://{id}.example/"), id, name);
    stage_download(id, body);
    assert!(handle_cdp_download_event(&json!({
        "method": "Browser.downloadProgress",
        "params": { "guid": id, "receivedBytes": body.len(), "totalBytes": body.len(), "state": "completed" }
    })));
}

fn wait_for_download(name: &str, wanted: DownloadRowState) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let rows = browser_downloads_snapshot();
        let row = rows.iter().find(|r| r.file_name == name);
        if let Some(row) = row.filter(|row| row.state == wanted) {
            return row.id;
        }
        assert!(Instant::now() < deadline, "{name} {wanted:?}: {rows:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_download_never_leaves_its_folder_replaces_a_file_or_runs_a_program() {
    let _downloads = claim_downloads();
    let folder = TestTempDir::new("sage-downloads");
    let saved = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    let network_folder = Path::new(r"\\server\share\downloads");
    save_downloads_to(&folder);

    std::fs::write(folder.join("there.txt"), "old").unwrap();
    finish_download("one", "../../evil name.txt", "first");
    wait_for_download("evil name.txt", DownloadRowState::Completed);
    finish_download("two", "../../evil name.txt", "second");
    finish_download("three", "there.txt", "new");
    wait_for_download("evil name (1).txt", DownloadRowState::Completed);
    wait_for_download("there (1).txt", DownloadRowState::Completed);
    assert_eq!(saved("evil name.txt"), "first");
    assert_eq!(saved("evil name (1).txt"), "second");
    assert_eq!(
        (saved("there.txt"), saved("there (1).txt")),
        ("old".into(), "new".into())
    );
    assert!(!staged_download("one").exists());

    let waiting = DownloadRowState::AwaitingDangerousDecision;
    finish_download("setup", "setup.exe", "MZ");
    let setup = wait_for_download("setup.exe", waiting);
    assert!(!folder.join("setup.exe").exists());
    assert!(open_download(setup).is_err());
    assert!(discard_dangerous_download(setup));
    wait_for_download_worker();
    assert!(!staged_download("setup").exists());
    finish_download("tool", "tool.exe", "MZ");
    let tool = wait_for_download("tool.exe", waiting);
    keep_dangerous_download(tool).unwrap();
    wait_for_download("tool.exe", DownloadRowState::Completed);
    assert!(folder.join("tool.exe").is_file());
    assert!(open_download(tool).is_err(), "Sage never starts a program");

    assert!(complete_save_as_download(tool, &network_folder.join("x.txt")).is_err());
    save_downloads_to(network_folder);
    finish_download("retry", "retry.txt", "kept");
    let failed = wait_for_download("retry.txt", DownloadRowState::Error);
    assert!(staged_download("retry").is_file());
    save_downloads_to(&folder);
    retry_download(failed).unwrap();
    wait_for_download("retry.txt", DownloadRowState::Completed);
    assert_eq!(saved("retry.txt"), "kept");
    forget_downloads();
}

#[test]
fn a_program_that_is_kept_asks_where_to_save_when_asking_is_on() {
    let _downloads = claim_downloads();
    sync_download_preferences(&BrowserPreferences {
        ask_download: true,
        ..BrowserPreferences::default()
    });
    finish_download("asked", "asked.exe", "MZ90");
    let program = wait_for_download("asked.exe", DownloadRowState::AwaitingDangerousDecision);
    keep_dangerous_download(program).unwrap();
    wait_for_download("asked.exe", DownloadRowState::AwaitingSaveLocation);
    assert!(keep_dangerous_download(program).is_err());
}

#[test]
fn a_site_cannot_flood_downloads() {
    let _downloads = claim_downloads();
    let told = |part: &str| {
        let toasts = take_download_toasts();
        toasts
            .iter()
            .any(|(text, error)| *error && text.contains(part))
    };
    for n in 0..3 {
        let id = format!("burst-{n}");
        begin_download(&id, "http://burst.example/", "tab", &id);
    }
    assert!(told("automatic downloads"));
    begin_download("other", "data:text/plain,hi", "other-tab", "other.txt");
    assert!(take_download_toasts().is_empty(), "another tab is not held");
    forget_downloads();
    for n in 0..9 {
        let id = format!("many-{n}");
        begin_download(&id, &format!("http://many-{n}.example/"), &id, &id);
    }
    assert!(told("8 active"));
    forget_downloads();
}

#[test]
fn a_download_cancelled_while_it_is_saved_writes_no_file_and_no_error() {
    let _downloads = claim_downloads();
    for folder_is_gone in [true, false] {
        let folder = TestTempDir::new("sage-cancelled-download");
        let id = format!("cancelled-{folder_is_gone}");
        stage_download(&id, "body");
        begin_download(&id, "https://example.com/a.zip", &id, "a.zip");
        let row = wait_for_download("a.zip", DownloadRowState::InProgress);
        let gate = Arc::new(Barrier::new(2));
        let held = Arc::clone(&gate);
        assert!(submit_download(move || {
            held.wait();
        }));
        let target = folder.join("a.zip");
        complete_save_as_download(row, &target).unwrap();
        take_download_toasts();
        if folder_is_gone {
            std::fs::remove_dir(&*folder).unwrap();
        }
        assert!(cancel_download(row));
        gate.wait();
        wait_for_download_worker();
        wait_for_download("a.zip", DownloadRowState::Canceled);
        let toasts = take_download_toasts();
        assert!(toasts.iter().all(|(_, error)| !error), "{toasts:?}");
        assert!(!target.exists());
        forget_downloads();
    }
}
