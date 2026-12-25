use super::*;

const SOURCE: &str = "https://example.com/file";

fn registry() -> DownloadRegistry {
    let mut downloads = DownloadRegistry::default();
    downloads.set_provenance("browser-1", NavigationProvenance::User);
    downloads.set_provenance("browser-2", NavigationProvenance::User);
    downloads
}

#[test]
fn a_download_shows_its_site_and_saved_name_but_never_its_folder() {
    let folder = std::env::temp_dir().join("sage-saved-as");
    let mut downloads = registry();
    assert!(
        downloads
            .begin("browser-1", "file:///secret", "secret")
            .is_err()
    );
    let id = downloads.begin("browser-1", SOURCE, "report.pdf").unwrap();
    let view = &downloads.views("browser-1")[0];
    assert_eq!(view.source, "https://example.com");
    assert_eq!(view.file_name, "report.pdf");

    assert!(!downloads.destination_chosen(id));
    assert!(!downloads.progress(id, 4, Some(8)));
    assert_eq!(downloads.views("browser-1")[0].state, "choosingDestination");
    assert!(downloads.record_destination(id, folder.join("report (1).pdf")));
    assert_eq!(downloads.views("browser-1")[0].file_name, "report (1).pdf");
    assert!(downloads.destination_chosen(id));
    assert!(downloads.progress(id, 4, Some(8)));
    assert_eq!(downloads.views("browser-1")[0].received_bytes, 4);
    assert!(downloads.saved_as(id, &folder.join("report (2).pdf")));
    assert!(!downloads.saved_as(id, &folder.join("bad\u{7}name.pdf")));
    assert_eq!(downloads.folder_for_completed("browser-1", id), None);

    assert!(downloads.settle(id, "completed"));
    assert!(!downloads.progress(id, 8, Some(8)));
    let view = &downloads.views("browser-1")[0];
    assert_eq!(view.file_name, "report (2).pdf");
    let json = serde_json::to_string(view).unwrap();
    assert!(!json.contains("sage-saved-as"), "{json}");
    assert_eq!(downloads.folder_for_completed("browser-2", id), None);
    let opened = downloads.folder_for_completed("browser-1", id);
    assert_eq!(opened, Some(folder));
}

#[test]
fn a_download_name_cannot_hide_its_extension() {
    let mut downloads = registry();
    let id = downloads
        .begin("browser-1", SOURCE, "invoice\u{202e}fdp.exe")
        .unwrap();
    assert_eq!(downloads.views("browser-1")[0].file_name, "invoicefdp.exe");
    let chosen = std::env::temp_dir().join("a\u{2066}b\u{200f}.txt");
    assert!(downloads.record_destination(id, chosen));
    assert_eq!(downloads.views("browser-1")[0].file_name, "ab.txt");
    let empty = downloads.begin("browser-1", SOURCE, "\u{202e}\u{2069}");
    assert!(empty.is_err());
}

#[test]
fn all_tabs_share_the_active_downloads_cap_until_one_ends() {
    for end in ["canceled", "error", "completed"] {
        let mut downloads = registry();
        for _ in 0..MAX_ACTIVE_DOWNLOADS {
            downloads.begin("browser-1", SOURCE, "file.txt").unwrap();
        }
        for tab in ["browser-1", "browser-2"] {
            assert!(downloads.begin(tab, SOURCE, "file.txt").is_err());
        }
        assert_eq!(downloads.views("browser-1").len(), MAX_ACTIVE_DOWNLOADS);
        assert!(downloads.settle(1, end));
        let next = downloads.begin("browser-2", SOURCE, "file.txt");
        assert!(next.is_ok(), "{end}");
    }
}

#[test]
fn only_the_own_tab_cancels_a_download_which_then_never_restarts() {
    let mut downloads = registry();
    let id = downloads.begin("browser-1", SOURCE, "file.txt").unwrap();
    assert!(!downloads.cancel("browser-2", id));
    assert!(downloads.cancel("browser-1", id));
    assert!(!downloads.cancel("browser-1", id));
    let late_choice = std::env::temp_dir().join("file.txt");
    assert!(!downloads.record_destination(id, late_choice));
    assert!(!downloads.destination_chosen(id));
    assert_eq!(downloads.views("browser-1")[0].state, "canceled");
}

#[test]
fn closing_a_tab_cancels_its_active_downloads_and_revokes_provenance() {
    let mut downloads = registry();
    let first = downloads.begin("browser-1", SOURCE, "a.txt").unwrap();
    downloads.begin("browser-2", SOURCE, "b.txt").unwrap();
    assert_eq!(downloads.cancel_tab("browser-1"), vec![first]);
    assert_eq!(downloads.views("browser-1")[0].state, "canceled");
    assert_eq!(downloads.views("browser-2")[0].state, "choosingDestination");
    assert!(downloads.begin("browser-1", SOURCE, "a.txt").is_err());
}

#[test]
fn an_agent_page_cannot_download_until_a_user_navigation_completes() {
    let next = "https://example.com/next";
    let mut downloads = registry();
    let is_denied = |downloads: &mut DownloadRegistry| {
        downloads.begin("browser-1", SOURCE, "file.txt").is_err()
    };
    downloads.set_provenance("browser-1", NavigationProvenance::Agent);
    assert!(is_denied(&mut downloads));
    downloads.request_user_navigation("browser-1", next);
    assert!(is_denied(&mut downloads));
    downloads.start_user_navigation("browser-1", 42, next);
    assert!(is_denied(&mut downloads));
    downloads.finish_user_navigation("browser-1", 43, true);
    assert!(is_denied(&mut downloads));
    downloads.finish_user_navigation("browser-1", 42, true);
    assert!(!is_denied(&mut downloads));

    downloads.request_user_navigation("browser-1", next);
    downloads.start_user_navigation("browser-1", 44, next);
    downloads.set_provenance("browser-1", NavigationProvenance::Agent);
    downloads.finish_user_navigation("browser-1", 44, true);
    assert!(is_denied(&mut downloads));
}
