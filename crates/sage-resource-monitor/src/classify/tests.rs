use super::classify_process;
use crate::types::ProcessCategory::*;

fn run(name: &str, command: &str) -> (crate::types::ProcessCategory, Option<String>) {
    classify_process(10, 1, name, command, None, None)
}

fn harness(group: &str) -> (crate::types::ProcessCategory, Option<String>) {
    (Harness, Some(group.to_owned()))
}

#[test]
fn root_is_app() {
    assert_eq!(
        classify_process(1, 1, "claude", "", None, None),
        (App, None)
    );
}

#[test]
fn harnesses_direct_and_through_runtimes() {
    assert_eq!(run("codex.exe", ""), harness("codex"));
    assert_eq!(
        run("node.exe", "node /x/bin/claude --acp"),
        harness("claude")
    );
    assert_eq!(run("bun", "bun /x/opencode serve"), harness("opencode"));
    assert_eq!(
        run("node", "node @mariozechner/pi-coding-agent"),
        harness("pi")
    );
    assert_eq!(run("pi.exe", ""), harness("pi"));
    assert_eq!(run("node", "node server.js"), (AppChild, None));
    assert_eq!(run("tool", r"C:\bin\gemini.exe --x"), harness("gemini"));
}

#[test]
fn descendants_inherit_harness_group() {
    let child = classify_process(11, 1, "git.exe", "git status", Some(Harness), Some("codex"));
    assert_eq!(child, (AppChild, Some("codex".to_owned())));
}

#[test]
fn terminals_and_children() {
    assert_eq!(run("pwsh.exe", ""), (Terminal, None));
    assert_eq!(run("conhost", ""), (Terminal, None));
    assert_eq!(
        classify_process(11, 1, "vim", "", Some(Terminal), None),
        (Terminal, None)
    );
    assert_eq!(run("tool", ""), (AppChild, None));
}

#[test]
fn webview_roles() {
    let edge = "msedgewebview2.exe";
    assert_eq!(run(edge, "x --type=renderer"), (WebviewRenderer, None));
    assert_eq!(run(edge, "x --type=gpu-process"), (WebviewGpu, None));
    assert_eq!(run(edge, "x --type=utility"), (WebviewUtility, None));
    assert_eq!(run(edge, "x"), (WebviewMain, None));
    assert_eq!(run("WebKitWebProcess", ""), (WebviewRenderer, None));
    assert_eq!(run("WebKitGPUProcess", ""), (WebviewGpu, None));
    assert_eq!(run("WebKitNetworkProcess", ""), (WebviewUtility, None));
    // S-016: embedded headless Chromium / Edge processes classify under Browser (Webview*).
    assert_eq!(
        run("chrome.exe", "chrome.exe --headless"),
        (WebviewMain, None)
    );
    assert_eq!(
        run("chrome.exe", "chrome.exe --type=renderer"),
        (WebviewRenderer, None)
    );
    assert_eq!(
        run("msedge.exe", "msedge.exe --type=gpu-process"),
        (WebviewGpu, None)
    );
    assert_eq!(
        classify_process(12, 1, "crashpad_handler.exe", "", Some(WebviewMain), None),
        (WebviewUtility, None)
    );
}
