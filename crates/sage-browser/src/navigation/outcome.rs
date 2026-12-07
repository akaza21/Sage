use sage_core::browser_url::admit_url;

pub const WEB_ERROR_UNKNOWN: i32 = 0;
pub const WEB_ERROR_OPERATION_CANCELED: i32 = 14;

#[derive(Clone, Copy, Debug)]
pub struct Completion<'a> {
    pub success: bool,
    pub web_error: i32,
    pub source: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Commit {
    Document,
    ErrorPage,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome<'a> {
    Committed(&'a str),
    Abandoned,
    Failed(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    Committed,
    Adopted,
    Abandoned,
    Failed,
}

impl Settled {
    pub fn own_commit(settled: Option<Self>) -> bool {
        settled == Some(Self::Committed)
    }

    pub fn shows_new_document(settled: Option<Self>) -> bool {
        matches!(settled, Some(Self::Committed | Self::Adopted))
    }
}

pub(crate) fn classify<'a>(completion: Completion<'a>, commit: Option<Commit>) -> Outcome<'a> {
    let source = completion.source.filter(|source| admit_url(source).is_ok());
    let reason = failure_reason(completion.web_error);
    if completion.success || commit == Some(Commit::Document) {
        return source.map_or(Outcome::Failed(reason), Outcome::Committed);
    }
    match commit {
        Some(_) => Outcome::Failed(reason),
        None => Outcome::Abandoned,
    }
}

pub(crate) fn failure_reason(web_error: i32) -> &'static str {
    match web_error {
        1..=5 => "The site's security certificate is not trusted",
        6 | 9..=12 => "The site could not be reached",
        7 => "The site took too long to respond",
        13 => "The site's address could not be found",
        15 => "The site redirected too many times",
        17 | 18 => "The site requires authentication",
        _ => "The page could not be loaded",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://example.com/page";

    fn failed(web_error: i32, source: &str) -> Completion<'_> {
        Completion {
            success: false,
            web_error,
            source: Some(source),
        }
    }

    #[test]
    fn nothing_committed_is_abandoned_whatever_the_status() {
        for web_error in [
            WEB_ERROR_UNKNOWN,
            9,
            11,
            12,
            WEB_ERROR_OPERATION_CANCELED,
            16,
        ] {
            assert_eq!(
                classify(failed(web_error, PAGE), None),
                Outcome::Abandoned,
                "status {web_error}"
            );
        }
        let drifted = failed(WEB_ERROR_OPERATION_CANCELED, "https://example.com/page#x");
        assert_eq!(classify(drifted, None), Outcome::Abandoned);
    }

    #[test]
    fn committed_error_pages_are_reported() {
        assert_eq!(
            classify(
                failed(13, "https://missing.example/"),
                Some(Commit::ErrorPage)
            ),
            Outcome::Failed("The site's address could not be found")
        );
        assert_eq!(
            classify(failed(12, PAGE), Some(Commit::ErrorPage)),
            Outcome::Failed("The site could not be reached")
        );
        assert_eq!(
            classify(
                failed(WEB_ERROR_OPERATION_CANCELED, PAGE),
                Some(Commit::ErrorPage)
            ),
            Outcome::Failed("The page could not be loaded")
        );
    }

    #[test]
    fn committed_documents_keep_their_url_whatever_the_status() {
        for web_error in [WEB_ERROR_UNKNOWN, WEB_ERROR_OPERATION_CANCELED, 17, 18] {
            assert_eq!(
                classify(failed(web_error, PAGE), Some(Commit::Document)),
                Outcome::Committed(PAGE)
            );
        }
        assert_eq!(
            classify(
                failed(WEB_ERROR_UNKNOWN, "file:///C:/secret"),
                Some(Commit::Document)
            ),
            Outcome::Failed("The page could not be loaded")
        );
    }
}
