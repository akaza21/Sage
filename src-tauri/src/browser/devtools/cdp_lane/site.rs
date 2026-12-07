pub(super) fn page(path: &str) -> Option<&'static str> {
    Some(match path {
        "/form.html" => include_str!("../../../../testdata/browser-site/form.html"),
        "/annotate.html" => include_str!("../../../../testdata/browser-site/annotate.html"),
        "/injection.html" => include_str!("../../../../testdata/browser-site/injection.html"),
        "/shared-old.html" => include_str!("../../../../testdata/browser-site/shared-old.html"),
        "/shared-new.html" => include_str!("../../../../testdata/browser-site/shared-new.html"),
        "/hostile.html" => include_str!("../../../../testdata/browser-site/hostile.html"),
        "/includes.html" => include_str!("../../../../testdata/browser-site/includes.html"),
        "/navigates.html" => include_str!("../../../../testdata/browser-site/navigates.html"),
        "/landing.html" => include_str!("../../../../testdata/browser-site/landing.html"),
        _ => return None,
    })
}
