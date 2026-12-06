use super::super::BrowserTabs;

#[test]
fn late_metadata_keeps_the_settled_document_an_attached_agent_holds() {
    let mut tabs = BrowserTabs::<usize>::new();
    let url = "https://example.com/";
    tabs.insert("browser-1".into(), 1, false);
    assert!(tabs.start_navigation("browser-1", 1, url));
    assert!(tabs.finish_navigation("browser-1", 1, Some(url)));
    let settled = tabs.settled_tab("browser-1").unwrap();
    assert_eq!(settled, (url.to_owned(), 2));
    let before = tabs.snapshot("browser-1").unwrap().revision;
    assert!(tabs.set_document_title("browser-1", url, "Late title"));
    let mut png = vec![0_u8; 45];
    png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    png[16..20].copy_from_slice(&1_u32.to_be_bytes());
    png[20..24].copy_from_slice(&1_u32.to_be_bytes());
    png[33..].copy_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
    assert!(tabs.set_favicon_png("browser-1", url, 1, Some(&png)));
    assert!(tabs.set_zoom_percent("browser-1", 125));
    assert!(tabs.snapshot("browser-1").unwrap().revision > before);
    assert_eq!(tabs.settled_tab("browser-1").unwrap(), settled);
}
