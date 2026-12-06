use super::BrowserTabs;
pub(super) use sage_browser::favicon::{MAX_FAVICON_BYTES, admitted_data_url};

impl<T> BrowserTabs<T> {
    pub(super) fn set_favicon_png(
        &mut self,
        label: &str,
        url: &str,
        navigation_id: u64,
        bytes: Option<&[u8]>,
    ) -> bool {
        let favicon = match bytes {
            Some(bytes) => match admitted_data_url(bytes) {
                Some(data_url) => Some(data_url),
                None => return false,
            },
            None => None,
        };
        let Some(tab) = self.entries.get_mut(label) else {
            return false;
        };
        if tab.loading
            || tab.last_error.is_some()
            || tab.committed_url.as_deref() != Some(url)
            || tab.navigation_id != Some(navigation_id)
            || tab.favicon == favicon
        {
            return false;
        }
        tab.favicon = favicon;
        tab.revision = tab.revision.wrapping_add(1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_png() -> Vec<u8> {
        let mut bytes = vec![137, 80, 78, 71, 13, 10, 26, 10];
        bytes.extend_from_slice(&[0, 0, 0, 13, 73, 72, 68, 82]);
        bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        bytes.extend_from_slice(&[0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130]);
        bytes
    }

    #[test]
    fn favicon_projection_accepts_only_the_current_committed_navigation() {
        let mut tabs = BrowserTabs::<usize>::new();
        tabs.insert("browser-1".into(), 1, false);
        assert!(tabs.start_navigation("browser-1", 1, "https://example.com/"));
        assert!(tabs.finish_navigation("browser-1", 1, Some("https://example.com/")));
        let before = tabs.snapshot("browser-1").unwrap().revision;
        let png = sample_png();
        assert!(tabs.set_favicon_png("browser-1", "https://example.com/", 1, Some(&png)));
        let snapshot = tabs.snapshot("browser-1").unwrap();
        assert!(
            snapshot
                .favicon
                .as_deref()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert!(snapshot.revision > before);
        assert!(!tabs.set_favicon_png("browser-1", "https://old.example/", 1, Some(&png)));
        assert!(tabs.start_navigation("browser-1", 2, "https://next.example/"));
        assert_eq!(tabs.snapshot("browser-1").unwrap().favicon, None);
        assert!(!tabs.set_favicon_png("browser-1", "https://example.com/", 1, Some(&png)));
    }
}
