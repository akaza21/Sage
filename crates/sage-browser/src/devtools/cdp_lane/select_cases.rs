use serde_json::json;

use super::{CSRF_CANARY, Lane, PASSWORD_CANARY, annotate_helpers::cdp};
use crate::annotate::Frame;
use sage_acp_service::browser::element::{self, PageElement};

const EMAIL_CANARY: &str = "CANARY-EMAIL-1c90e2";
const NOTES_CANARY: &str = "CANARY-NOTES-6b2f71";
const SHIP_CANARY: &str = "CANARY-SHIP-2a7c58";
const SELECT_CANARY: &str = "CANARY-SELECT-4e8a13";

pub fn backend_of(lane: &mut Lane, selector: &str) -> u64 {
    let root = cdp(lane, "DOM.getDocument", json!({"depth": 0}));
    let node = cdp(
        lane,
        "DOM.querySelector",
        json!({"nodeId": root["root"]["nodeId"], "selector": selector}),
    )["nodeId"]
        .clone();
    cdp(lane, "DOM.describeNode", json!({"nodeId": node}))["node"]["backendNodeId"]
        .as_u64()
        .unwrap_or_else(|| panic!("{selector} has no backend node"))
}

pub fn item_of(lane: &mut Lane, selector: &str) -> (PageElement, Frame, element::BrowserElement) {
    lane.capability.port_mut().start_inspect().unwrap();
    let backend = backend_of(lane, selector);
    let picked = lane.capability.port_mut().pick_element(backend).unwrap();
    let url = lane.site.url("/annotate.html");
    let item = element::pick(&picked.page, &picked.role, &picked.name, "browser-1", &url)
        .and_then(|picked| element::confirm(&picked, 1, ""))
        .unwrap_or_else(|error| panic!("item for {selector}: {error}"));
    (picked.page, picked.frame, item)
}

pub fn run_pick_never_reads_form_values(mut lane: Lane) {
    for (field, canary) in [("email", EMAIL_CANARY), ("notes", NOTES_CANARY)] {
        lane.evaluate(&format!("document.getElementById('{field}').focus(); true"));
        cdp(&mut lane, "Input.insertText", json!({"text": canary}));
    }
    assert_eq!(
        lane.evaluate("document.getElementById('email').value"),
        json!(EMAIL_CANARY)
    );
    lane.capability.port_mut().start_inspect().unwrap();
    let url = lane.site.url("/form.html");
    let mut items = Vec::new();
    for (selector, sensitive) in [
        ("form", false),
        ("#email", false),
        ("#password", true),
        ("input[type=hidden]", true),
        ("#notes", false),
    ] {
        let backend = backend_of(&mut lane, selector);
        let picked = lane
            .capability
            .port_mut()
            .pick_element(backend)
            .unwrap_or_else(|error| panic!("pick {selector}: {error:?}"));
        assert_eq!(picked.page.sensitive, sensitive, "{selector}");
        let item = element::pick(&picked.page, &picked.role, &picked.name, "browser-1", &url)
            .and_then(|picked| element::confirm(&picked, 1, ""))
            .unwrap_or_else(|error| panic!("item for {selector}: {error}"));
        if sensitive {
            assert_eq!(item.name, "", "{selector} keeps its role only");
        }
        items.push((selector, item));
        lane.capability.port_mut().start_inspect().unwrap();
    }
    let form = &items[0].1;
    assert_eq!(form.text, "Email Password Notes Submit");
    let all =
        serde_json::to_string(&items.iter().map(|(_, item)| item).collect::<Vec<_>>()).unwrap();
    for canary in [PASSWORD_CANARY, CSRF_CANARY, EMAIL_CANARY, NOTES_CANARY] {
        assert!(!all.contains(canary), "{canary} reached an item: {all}");
    }
    lane.capability.port_mut().stop_inspect().unwrap();
}

pub fn run_name_embedding_form_value_excluded(mut lane: Lane) {
    lane.evaluate("document.getElementById('ship').focus(); true");
    cdp(&mut lane, "Input.insertText", json!({"text": SHIP_CANARY}));
    lane.evaluate("document.getElementById('speed').selectedIndex = 1; true");
    for selector in ["#wrapped-input", "#wrapped-select", "#ship"] {
        let (page, _, item) = item_of(&mut lane, selector);
        let wraps = selector != "#ship";
        assert_eq!(page.controls, wraps, "{selector}");
        assert_eq!(
            item.name.trim(),
            if wraps { "" } else { "Ship to" },
            "{selector}"
        );
        let all = serde_json::to_string(&item).unwrap();
        for canary in [SHIP_CANARY, SELECT_CANARY] {
            assert!(!all.contains(canary), "{canary} reached {selector}: {all}");
        }
    }
    let (page, _, item) = item_of(&mut lane, "#press");
    assert!(!page.controls);
    assert_eq!(item.name, "Press me");
}

pub fn run_hidden_text_never_reaches_item(mut lane: Lane) {
    let (_, _, item) = item_of(&mut lane, "#hidden-text");
    assert_eq!(item.text, "Visible words");
}

pub fn run_contenteditable_preserves_text_and_redacts_sensitive(mut lane: Lane) {
    let (heading_page, _, heading_item) = item_of(&mut lane, "#doc-heading");
    assert!(!heading_page.controls);
    assert!(!heading_page.sensitive);
    assert_eq!(heading_item.text, "Architecture Overview");
    assert_eq!(heading_item.name, "Architecture Overview");

    let (para_page, _, para_item) = item_of(&mut lane, "#doc-para");
    assert!(!para_page.controls);
    assert_eq!(para_item.text, "Keep Rust and SQLite as durable truth.");

    let (bullet_page, _, bullet_item) = item_of(&mut lane, "#doc-bullet");
    assert!(!bullet_page.controls);
    assert_eq!(bullet_item.text, "Stream workspace walks cleanly");

    let (table_page, _, table_item) = item_of(&mut lane, "#doc-table");
    assert!(!table_page.controls);
    assert_eq!(table_item.text, "Latency budget 120ms");

    let (pw_page, _, pw_item) = item_of(&mut lane, "#doc-password");
    assert!(pw_page.sensitive);
    assert_eq!(pw_item.text, "");
    assert_eq!(pw_item.name, "");

    let (card_page, _, card_item) = item_of(&mut lane, "#doc-card");
    assert!(card_page.sensitive);
    assert_eq!(card_item.text, "");
    assert_eq!(card_item.name, "");
    assert!(
        !serde_json::to_string(&card_item)
            .unwrap()
            .contains("CANARY-CARD-4111")
    );
    assert!(
        !serde_json::to_string(&pw_item)
            .unwrap()
            .contains("CANARY-DOC-PW-9a1b2c")
    );
}

pub fn run_text_selection_captures_contenteditable_and_iframes(mut lane: Lane) {
    lane.evaluate(
        r#"(() => {
            const range = document.createRange();
            range.setStartBefore(document.getElementById('doc-heading'));
            range.setEndAfter(document.getElementById('doc-para'));
            const sel = window.getSelection();
            sel.removeAllRanges();
            sel.addRange(range);
            return true;
        })()"#,
    );
    let picked = lane
        .capability
        .port_mut()
        .pick_text_selection()
        .expect("selection read")
        .expect("selection present");
    assert!(picked.page.text.contains("Architecture Overview"));
    assert!(
        picked
            .page
            .text
            .contains("Keep Rust and SQLite as durable truth.")
    );
    assert!(picked.page.text.contains('\n'));
    assert!(!picked.page.sensitive);

    let frame_top: f64 = lane
        .evaluate(
            r#"(() => {
                window.getSelection().removeAllRanges();
                const frame = document.getElementById('doc-frame');
                const fdoc = frame.contentDocument;
                const para = fdoc.getElementById('iframe-para');
                const range = fdoc.createRange();
                range.selectNodeContents(para);
                const sel = frame.contentWindow.getSelection();
                sel.removeAllRanges();
                sel.addRange(range);
                return frame.getBoundingClientRect().top + window.scrollY;
            })()"#,
        )
        .as_f64()
        .expect("iframe top");
    let iframe_picked = lane
        .capability
        .port_mut()
        .pick_text_selection()
        .expect("iframe selection read")
        .expect("iframe selection present");
    assert_eq!(iframe_picked.page.text, "Nested iframe editable paragraph");
    assert!(
        iframe_picked.page.rect.y >= frame_top + 4.0,
        "iframe selection rect y={} should include iframe offset >= {}",
        iframe_picked.page.rect.y,
        frame_top + 4.0
    );
}
