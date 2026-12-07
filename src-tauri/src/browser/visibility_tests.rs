use std::cell::Cell;

use super::PageVisibility;
use crate::browser::annotate::{Annotate, Exit};

fn interleave_hide(cover: bool) {
    let visibility = PageVisibility::default();
    let annotate = Annotate::default();
    visibility.place();
    annotate.placed("browser-1");
    let sampled_cover = annotate.is_covered("browser-1");
    assert!(!sampled_cover);

    // The main-thread hide lands after zoom's sample, before its release.
    visibility.hide();
    assert_eq!(
        annotate.hiding("browser-1", cover),
        if cover { None } else { Some(Exit::Hidden) }
    );
    let shown = Cell::new(false);
    let focused = Cell::new(false);
    if !sampled_cover {
        visibility
            .reveal(|| {
                shown.set(true);
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
        visibility
            .reveal(|| {
                focused.set(true);
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
    }
    assert!(!shown.get(), "a stale zoom sample must not reveal the page");
    assert!(!focused.get(), "a hidden page must not take focus");

    visibility.place();
    visibility
        .reveal(|| {
            shown.set(true);
            Ok::<(), std::convert::Infallible>(())
        })
        .unwrap();
    assert!(shown.get());
}

#[test]
fn a_real_hide_between_zoom_sample_and_release_keeps_the_page_hidden() {
    interleave_hide(false);
}

#[test]
fn a_cover_between_zoom_sample_and_release_keeps_the_page_hidden() {
    interleave_hide(true);
}

#[test]
fn an_unplaced_webview_cannot_be_revealed_by_a_release() {
    let visibility = PageVisibility::default();
    visibility
        .reveal(|| -> Result<(), std::convert::Infallible> { panic!("unplaced page shown") })
        .unwrap();
}

#[test]
fn placing_wakes_a_page_only_after_a_real_hide() {
    let visibility = PageVisibility::default();
    // A new page starts asleep, so its first placement wakes it.
    assert!(visibility.place());
    // A move or resize places it again without waking it.
    assert!(!visibility.place());
    // A toolbar popover only covers it for a moment.
    visibility.hide();
    assert!(!visibility.place());
    // Leaving the page puts it to sleep; showing it again wakes it once.
    visibility.hide();
    visibility.sleep();
    assert!(visibility.place());
    assert!(!visibility.place());
}
