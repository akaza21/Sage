use super::bounds::*;
use super::*;
use sage_core::limits::BROWSER_LIMITS;

struct Port(BrowserResult);

impl BrowserCapability for Port {
    fn perform(&mut self, _: &BrowserRequest) -> Result<BrowserResult, BrowserFailure> {
        Ok(self.0.clone())
    }
}

fn request(tab_id: u64, command: BrowserCommand) -> BrowserRequest {
    BrowserRequest {
        scope: BrowserScope {
            session_id: "session-1".into(),
            tab_id,
        },
        command,
    }
}

fn respond(result: BrowserResult) -> Result<BrowserResponse, BrowserFailure> {
    let snapshot = request(1, BrowserCommand::SnapshotPage {});
    dispatch(&mut Port(result), snapshot)
}

fn handle() -> ElementHandle {
    ElementHandle::from_token("opaque-handle".into())
}

fn page(text: &str, nodes: Vec<SnapshotNode>) -> BrowserResult {
    BrowserResult::SnapshotPage {
        navigation_epoch: 1,
        text: text.into(),
        nodes,
    }
}

fn node(name: &str) -> SnapshotNode {
    SnapshotNode {
        handle: handle(),
        role: "textbox".into(),
        name: name.into(),
    }
}

fn console(text: &str, count: usize) -> BrowserResult {
    let entry = ConsoleEntry {
        cursor: 1,
        level: "error".into(),
        text: text.into(),
    };
    BrowserResult::ReadConsole {
        next_cursor: 1,
        entries: vec![entry; count],
    }
}

fn network(url: &str, count: usize) -> BrowserResult {
    let entry = NetworkEntry {
        cursor: 1,
        method: "GET".into(),
        url: url.into(),
        status: 200,
    };
    BrowserResult::ReadNetwork {
        next_cursor: 1,
        entries: vec![entry; count],
    }
}

#[test]
fn only_public_web_addresses_are_opened() {
    let validate = |tab_id, url: &str| {
        let url = url.to_owned();
        let command = match tab_id {
            0 => BrowserCommand::OpenTab { url },
            _ => BrowserCommand::Navigate { url },
        };
        validate_request(&request(tab_id, command))
    };
    for tab_id in [0, 1] {
        for url in ["https://example.com/path", "http://example.com/"] {
            assert_eq!(validate(tab_id, url), Ok(()));
        }
        for url in [
            "file:///secret",
            "data:text/html,hi",
            "javascript:alert(1)",
            "https://user:password@example.com/",
            "https://example.com/\nnext",
        ] {
            let refused = validate(tab_id, url);
            assert_eq!(refused, Err(BrowserFailure::InvalidRequest), "{url}");
        }
    }
    let url = "https://example.com/".into();
    let in_a_tab = request(1, BrowserCommand::OpenTab { url });
    assert_eq!(
        validate_request(&in_a_tab),
        Err(BrowserFailure::InvalidRequest)
    );
}

#[test]
fn requests_and_results_over_their_cap_are_refused() {
    let limits = BROWSER_LIMITS;
    let text = |cap| "x-".repeat(cap)[..cap].to_owned();
    for extra in [0, 1] {
        let wait = BrowserCommand::WaitFor {
            condition: WaitCondition::Text {
                text: "ready".into(),
            },
            timeout_ms: limits.wait_timeout_ms + extra as u32,
        };
        let read = BrowserCommand::ReadNetwork {
            cursor: None,
            limit: limits.diagnostic_entries + extra,
        };
        let scroll = BrowserAction::Scroll {
            handle: handle(),
            delta_x: limits.scroll_delta + extra as i32,
            delta_y: 0,
        };
        let fill = BrowserAction::Fill {
            handle: handle(),
            value: FillSecret::new(text(limits.fill_bytes + extra)),
        };
        let expected = if extra == 0 {
            Ok(())
        } else {
            Err(BrowserFailure::Capacity)
        };
        for command in [
            wait,
            read,
            BrowserCommand::Act { action: scroll },
            BrowserCommand::Act { action: fill },
        ] {
            let request = request(1, command);
            assert_eq!(validate_request(&request), expected, "{request:?}");
        }
        let url = format!("https://example.com/?safe={}", text(limits.url_bytes));
        for (what, result) in [
            (
                "nodes",
                page("", vec![node("Open"); limits.snapshot_nodes + extra]),
            ),
            (
                "text",
                page(&text(limits.snapshot_text_bytes + extra), vec![]),
            ),
            (
                "console",
                console("ready", limits.diagnostic_entries + extra),
            ),
            (
                "network",
                network("https://example.com", limits.diagnostic_entries + extra),
            ),
            ("url", network(&url[..limits.url_bytes + extra], 1)),
        ] {
            assert_eq!(respond(result).map(drop), expected, "{what}");
        }
        assert_eq!(
            admit_screenshot(
                limits.screenshot_width,
                limits.screenshot_height + extra as u32,
                1
            ),
            expected
        );
    }
}

#[test]
fn a_filled_secret_is_never_shown() {
    let request = request(
        1,
        BrowserCommand::Act {
            action: BrowserAction::Fill {
                handle: handle(),
                value: FillSecret::new("do-not-echo".into()),
            },
        },
    );
    for shown in [
        format!("{request:?}"),
        serde_json::to_string(&request).unwrap(),
    ] {
        assert!(!shown.contains("do-not-echo"), "{shown}");
    }
}

#[test]
fn secrets_of_the_page_are_redacted_before_a_result_is_returned() {
    let long_token = format!(
        "https://example.com/?token={}",
        "x".repeat(BROWSER_LIMITS.url_bytes)
    );
    for (result, kept) in [
        (
            network(
                "https://user:pass@example.com/?access_token=SECRET&safe=ok#sig=SECRET",
                1,
            ),
            "safe=ok",
        ),
        (
            network(
                "https://example.com/?safe=ok;token=SECRET&%61pi_key=SECRET",
                1,
            ),
            "safe=ok",
        ),
        (network(&long_token, 1), "redacted"),
        (
            BrowserResult::Navigate {
                url: "https://user:pass@example.com/?token=SECRET&safe=ok".into(),
                navigation_epoch: 2,
            },
            "safe=ok",
        ),
        (
            page(
                "Page https://user:pass@example.com/?token=SECRET Authorization: Bearer SECRET",
                vec![node("api-key: SECRET")],
            ),
            "opaque-handle",
        ),
        (
            console(
                "failed https://user:pass@example.com/?token=SECRET#session=SECRET auth=SECRET safe=ok",
                1,
            ),
            "safe=ok",
        ),
        (
            console(
                "data:text/plain,SECRET javascript:alert('SECRET') file:///private/SECRET",
                1,
            ),
            "[redacted]",
        ),
        (
            console(
                "Authorization: Basic SECRET\nPROXY-AUTHORIZATION : Digest SECRET\nx-api-key: SECRET\nAuthorization: Custom SECRET",
                1,
            ),
            "[redacted]",
        ),
        (
            console(
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1c2VyIn0.SECRET123 ghp_SECRETjklmnopqrstuvwx github_pat_SECRETjklmnopqrstuvwx sk-ant-SECRETjklmnopqrstuvwx xoxb-SECRETjklmnopqrstuvwx AKIASECRETGHIJKLMNOP request denied",
                1,
            ),
            "request denied",
        ),
    ] {
        let response = respond(result).unwrap();
        let json = serde_json::to_string(&response).unwrap();
        for secret in ["user:", "pass@", "SECRET", "xxxxxxxx", "eyJ"] {
            assert!(!json.contains(secret), "leaked {secret}: {json}");
        }
        assert!(json.contains(kept), "{json}");
    }
}
