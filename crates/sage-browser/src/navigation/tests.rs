use super::{TabNavigation, outcome};
use crate::browsing_history::BrowsingHistory;

fn recorded_tab() -> (TabNavigation, BrowsingHistory) {
    let history = BrowsingHistory::in_memory();
    let nav = TabNavigation::new(true);
    (nav, history)
}

fn visits(history: &BrowsingHistory) -> Vec<(String, Option<String>)> {
    history
        .page(String::new(), None, 100)
        .unwrap()
        .visits
        .into_iter()
        .rev()
        .map(|visit| (visit.url, visit.title))
        .collect()
}

fn visit(url: &str, title: Option<&str>) -> (String, Option<String>) {
    (url.to_owned(), title.map(str::to_owned))
}

fn sample_png() -> Vec<u8> {
    let mut bytes = vec![137, 80, 78, 71, 13, 10, 26, 10];
    bytes.extend_from_slice(&[0, 0, 0, 13, 73, 72, 68, 82]);
    bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes.extend_from_slice(&[0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130]);
    bytes
}

#[test]
fn each_newly_committed_page_is_one_visit_named_by_its_title() {
    let (mut nav, history) = recorded_tab();
    assert!(nav.start(1, "https://a.example/"));
    assert!(nav.finish("browser-1", 1, Some("https://a.example/"), &history));
    assert!(nav.set_document_title("browser-1", "https://a.example/", "Alpha", &history));
    assert!(nav.start(2, "https://a.example/"));
    assert!(nav.finish("browser-1", 2, Some("https://a.example/"), &history));
    assert!(nav.set_document_title("browser-1", "https://a.example/", "Alpha", &history));
    assert!(nav.start(3, "https://b.example/"));
    assert!(nav.finish("browser-1", 3, Some("https://b.example/"), &history));
    assert_eq!(
        visits(&history),
        [
            visit("https://a.example/", Some("Alpha")),
            visit("https://b.example/", None),
        ]
    );
}

#[test]
fn a_same_document_change_keeps_the_page_title_and_folds_into_a_fresh_visit() {
    let (mut nav, history) = recorded_tab();
    assert!(nav.start(1, "https://a.example/"));
    assert!(nav.finish("browser-1", 1, Some("https://a.example/"), &history));
    assert!(nav.set_document_title("browser-1", "https://a.example/", "Alpha", &history));
    assert!(nav.source_changed("browser-1", "https://a.example/#two", &history));
    assert_eq!(nav.traverse(-1).unwrap(), "https://a.example/");
    assert!(nav.source_changed("browser-1", "https://a.example/", &history));
    assert_eq!(
        visits(&history),
        [visit("https://a.example/", Some("Alpha"))]
    );
}

#[test]
fn failed_cancelled_and_refused_navigations_record_nothing() {
    let (mut nav, history) = recorded_tab();
    assert!(nav.start(1, "https://a.example/"));
    assert!(nav.finish("browser-1", 1, None, &history));
    assert!(nav.start(2, "https://b.example/"));
    assert!(!nav.finish("browser-1", 2, Some("file:///C:/secret"), &history));
    assert_eq!(
        nav.settle(
            "browser-1",
            2,
            outcome::Completion {
                success: false,
                web_error: outcome::WEB_ERROR_OPERATION_CANCELED,
                source: None,
            },
            &history
        ),
        Some(outcome::Settled::Abandoned)
    );
    assert!(visits(&history).is_empty());
}

#[test]
fn a_same_document_change_adopted_when_a_navigation_is_abandoned_moves_the_visit() {
    let (mut nav, history) = recorded_tab();
    assert!(nav.start(1, "https://a.example/"));
    assert!(nav.finish("browser-1", 1, Some("https://a.example/"), &history));
    assert!(nav.start(2, "https://a.example/file.bin"));
    assert_eq!(
        nav.settle(
            "browser-1",
            2,
            outcome::Completion {
                success: false,
                web_error: outcome::WEB_ERROR_OPERATION_CANCELED,
                source: Some("https://a.example/#moved"),
            },
            &history
        ),
        Some(outcome::Settled::Abandoned)
    );
    assert_eq!(visits(&history), [visit("https://a.example/#moved", None)]);
}

#[test]
fn a_failed_load_that_moved_the_screen_is_not_a_visit() {
    let (mut nav, history) = recorded_tab();
    assert!(nav.start(1, "https://bank.example/"));
    assert!(nav.finish("browser-1", 1, Some("https://bank.example/"), &history));
    assert!(nav.start(2, "https://evil.example/"));
    assert_eq!(
        nav.settle(
            "browser-1",
            2,
            outcome::Completion {
                success: false,
                web_error: 12,
                source: Some("https://evil.example/"),
            },
            &history
        ),
        Some(outcome::Settled::Adopted)
    );
    assert!(!nav.set_document_title("browser-1", "https://evil.example/", "Evil", &history));
    assert_eq!(visits(&history), [visit("https://bank.example/", None)]);
}

#[test]
fn retrying_a_page_that_failed_on_screen_records_it_and_names_it_alone() {
    let (mut nav, history) = recorded_tab();
    assert!(nav.start(1, "https://a.example/"));
    assert!(nav.finish("browser-1", 1, Some("https://a.example/"), &history));
    assert!(nav.set_document_title("browser-1", "https://a.example/", "Alpha", &history));
    assert!(nav.start(2, "https://b.example/"));
    assert_eq!(
        nav.settle(
            "browser-1",
            2,
            outcome::Completion {
                success: false,
                web_error: 12,
                source: Some("https://b.example/"),
            },
            &history
        ),
        Some(outcome::Settled::Adopted)
    );
    assert!(nav.start(3, "https://b.example/"));
    assert!(nav.finish("browser-1", 3, Some("https://b.example/"), &history));
    assert!(nav.set_document_title("browser-1", "https://b.example/", "Bravo", &history));
    assert!(nav.source_changed("browser-1", "https://b.example/#more", &history));
    assert_eq!(
        visits(&history),
        [
            visit("https://a.example/", Some("Alpha")),
            visit("https://b.example/#more", Some("Bravo")),
        ]
    );
}

#[test]
fn a_page_whose_visit_was_dropped_never_renames_or_moves_the_previous_one() {
    let (mut nav, history) = recorded_tab();
    assert!(nav.start(1, "https://a.example/"));
    assert!(nav.finish("browser-1", 1, Some("https://a.example/"), &history));
    assert!(nav.start(2, "https://b.example/"));
    assert!(nav.finish("browser-1", 2, Some("https://b.example/"), &history));
    nav.visited_url = None;
    assert!(nav.set_document_title("browser-1", "https://b.example/", "Bravo", &history));
    assert!(nav.source_changed("browser-1", "https://b.example/#more", &history));
    assert!(nav.start(3, "https://b.example/#more"));
    assert!(nav.finish("browser-1", 3, Some("https://b.example/#more"), &history));
    assert_eq!(
        visits(&history),
        [
            visit("https://a.example/", None),
            visit("https://b.example/", None),
            visit("https://b.example/#more", Some("Bravo")),
        ]
    );
}

#[test]
fn favicon_projection_accepts_only_the_current_committed_navigation() {
    let (mut nav, history) = recorded_tab();
    assert!(nav.start(1, "https://example.com/"));
    assert!(nav.finish("browser-1", 1, Some("https://example.com/"), &history));
    let before = nav.revision;
    let png = sample_png();
    assert!(nav.set_favicon_png("https://example.com/", 1, Some(&png)));
    assert!(
        nav.favicon
            .as_deref()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    assert!(nav.revision > before);
    assert!(!nav.set_favicon_png("https://old.example/", 1, Some(&png)));
    assert!(nav.start(2, "https://next.example/"));
    assert_eq!(nav.favicon, None);
    assert!(!nav.set_favicon_png("https://example.com/", 1, Some(&png)));
}
