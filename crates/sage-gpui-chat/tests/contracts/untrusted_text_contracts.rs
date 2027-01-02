//! What a terminal program, a chat link or a project file may make Sage do.

use std::path::Path;
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::WindowSize;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use gpui::Modifiers;
use sage_domain::resource::ResourceRef;
use sage_gpui_chat::agent::md_links::{MarkdownLinkTarget, classify_markdown_link};
use sage_gpui_core::browser::validate_and_normalize_url;
use sage_gpui_core::file_actions::is_safe_external_open_path;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::terminal::events::{
    OSC52_COOLDOWN, Osc7Scanner, TerminalEventListener, TerminalUiEvent,
    admit_osc52_clipboard_write,
};
use sage_gpui_core::terminal::links::{
    TerminalLinkTarget, classify_link_token, detect_link_at_cell, resolve_relative_path_with_cwd,
};
use sage_gpui_core::terminal::selection::{
    encode_mouse_for_mode, encode_wheel_for_mode, needs_multiline_paste_guard,
};
use sage_test_support::TestTempDir;

struct Size;

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        24
    }
    fn screen_lines(&self) -> usize {
        24
    }
    fn columns(&self) -> usize {
        80
    }
}

fn terminal() -> (TerminalEventListener, Term<TerminalEventListener>) {
    let size = WindowSize {
        num_lines: 24,
        num_cols: 80,
        cell_width: 8,
        cell_height: 18,
    };
    let listener = TerminalEventListener::new(true, size);
    let term = Term::new(Config::default(), &Size, listener.clone());
    (listener, term)
}

#[test]
fn a_terminal_program_gets_its_answers_but_never_the_clipboard() {
    let (listener, mut term) = terminal();
    let mut parser: Processor = Processor::new();
    for (asked, answer) in [
        (&b"hello\x1b[6n"[..], "\x1b[1;6R"),
        (b"\x1b[18t", "\x1b[8;24;80t"),
        (b"\x1b]10;?\x07", "rgb:"),
    ] {
        parser.advance(&mut term, asked);
        let events = listener.drain_events();
        let is_answered = events.iter().any(
            |event| matches!(event, TerminalUiEvent::PtyWrite(reply) if reply.contains(answer)),
        );
        assert!(is_answered, "{answer:?} is not in {events:?}");
    }
    parser.advance(&mut term, b"\x1b]52;c;aGk=\x07\x1b]52;c;?\x07");
    let events = listener.drain_events();
    assert_eq!(events, [TerminalUiEvent::ClipboardStore("hi".into())]);

    let now = Instant::now();
    let soon = now + Duration::from_secs(1);
    for (is_visible, is_focused, is_active, last, at, is_admitted) in [
        (true, true, true, None, now, true),
        (false, true, true, None, now, false),
        (true, false, true, None, now, false),
        (true, true, false, None, now, false),
        (true, true, true, Some(now), soon, false),
        (true, true, true, Some(now), now + OSC52_COOLDOWN, true),
    ] {
        assert_eq!(
            admit_osc52_clipboard_write(is_visible, is_focused, is_active, last, at),
            is_admitted,
            "visible {is_visible} focused {is_focused} active {is_active} last {last:?}"
        );
    }
}

#[test]
fn mouse_and_paste_reach_a_terminal_program_in_the_form_it_asked_for() {
    let plain = Modifiers::default();
    let clicks = TermMode::MOUSE_REPORT_CLICK;
    let sgr = clicks | TermMode::SGR_MOUSE;
    let click = |mode| encode_mouse_for_mode(mode, 0, 4, 2, true, plain);
    assert_eq!(click(sgr).unwrap(), b"\x1b[<0;5;3M");
    assert_eq!(click(clicks).unwrap(), [0x1b, b'[', b'M', 32, 37, 35]);

    let scrolls = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
    for (mode, sent) in [
        (sgr, Some(&b"\x1b[<64;2;3M"[..])),
        (scrolls, Some(b"\x1b[A")),
        (scrolls | TermMode::APP_CURSOR, Some(b"\x1bOA")),
        (TermMode::NONE, None),
    ] {
        let wheel = encode_wheel_for_mode(mode, true, 1, 2, plain);
        assert_eq!(wheel.as_deref(), sent, "{mode:?}");
    }

    for (text, is_bracketed, asks) in [
        ("echo a\necho b", false, true),
        ("echo a\recho b", false, true),
        ("echo a\necho b", true, false),
        ("echo single", false, false),
    ] {
        assert_eq!(
            needs_multiline_paste_guard(text, is_bracketed),
            asks,
            "{text:?} bracketed {is_bracketed}"
        );
    }
}

#[test]
fn terminal_links_open_web_pages_and_project_files_only() {
    let (_, mut term) = terminal();
    let mut parser: Processor = Processor::new();
    parser.advance(
        &mut term,
        b"\x1b]8;;https://example.com/docs\x07Docs\x1b]8;;\x07 see https://sage.dev/app and src/main.rs:42:7",
    );
    let url = |url: &str| TerminalLinkTarget::Url(url.into());
    let file = TerminalLinkTarget::FilePath {
        path: "src/main.rs".into(),
        line: Some(42),
        col: Some(7),
    };
    for (column, link) in [
        (1, url("https://example.com/docs")),
        (15, url("https://sage.dev/app")),
        (42, file),
    ] {
        let at = Point::new(Line(0), Column(column));
        assert_eq!(detect_link_at_cell(&term, at), Some(link));
    }
    for unsafe_link in [r"\\server\share\secret.txt", "../../etc/passwd:1"] {
        assert_eq!(classify_link_token(unsafe_link), None, "{unsafe_link}");
    }

    let mut scanner = Osc7Scanner::default();
    assert_eq!(scanner.push(b"prompt\x1b]7;file:///D:/Sa"), None);
    let folder = scanner.push(b"ge/apps/sage-gpui\x07more").unwrap();
    assert!(folder.ends_with("apps/sage-gpui"));
    let root = Path::new(if cfg!(windows) { "D:/Sage" } else { "/D:/Sage" });
    let resolve = |path| resolve_relative_path_with_cwd(root, Some(&folder), path);
    assert_eq!(
        resolve("src/lib.rs"),
        ["apps/sage-gpui/src/lib.rs", "src/lib.rs"]
    );
    let from_root = resolve_relative_path_with_cwd(root, None, "../secret.txt");
    assert!(from_root.is_empty());
}

#[test]
fn chat_links_never_leave_the_project_or_hide_where_they_go() {
    let folder = TestTempDir::new("sage-links");
    std::fs::create_dir_all(folder.join("crates/demo")).unwrap();
    std::fs::write(folder.join("crates/demo/lib.rs"), "fn main() {}\n").unwrap();
    let roots = vec![("r1".to_owned(), folder.path().to_owned())];
    let target = |link: &str| classify_markdown_link(link, &roots, false);

    let file = MarkdownLinkTarget::WorkspaceFile {
        root_id: "r1".into(),
        rel_path: "crates/demo/lib.rs".into(),
        line: Some(1),
    };
    let demo = MarkdownLinkTarget::WorkspaceDir {
        root_id: "r1".into(),
        rel_path: "crates/demo".into(),
    };
    assert_eq!(target("crates/demo/lib.rs:1"), file);
    assert_eq!(target("crates/demo"), demo);
    for link in ["https://example.com/docs", "mailto:u@e.co?subject=Hi%20You"] {
        assert_eq!(target(link), MarkdownLinkTarget::WebUrl(link.into()));
    }
    let oversized = format!("mailto:u@e.co?body={}", "a".repeat(2050));
    for dead in [
        "crates/does-not-exist",
        "../outside.rs",
        r"\\server\share\file.rs",
        "https://trusted.com@evil.com",
        "https://user:pass@evil.com/login",
        "https://@evil.com",
        "mailto:u@e.co\r\nBcc:x@e.co",
        "mailto:u@e.co\0x",
        "mailto:u@e.co%0d%0aBcc:x@e.co",
        "mailto:u@e.co?subject=hi%0ABcc:x@e.co",
        "mailto:",
        &oversized,
    ] {
        assert_eq!(target(dead), MarkdownLinkTarget::Dead, "{dead}");
    }

    assert!(validate_and_normalize_url("https://example.com/@user").is_ok());
    for hidden in ["https://t.co@e.co", "https://:p@e.co", "t.co@e.co"] {
        assert!(validate_and_normalize_url(hidden).is_err(), "{hidden}");
    }
}

#[test]
fn only_documents_and_media_open_in_another_program() {
    let folder = if cfg!(windows) { r"D:\repo\" } else { "/repo/" };
    let is_safe = |name: &str| is_safe_external_open_path(Path::new(&format!("{folder}{name}")));
    for name in [
        "README.md",
        "diagram.png",
        "spec.pdf",
        "data.csv",
        "demo.mp4",
    ] {
        assert!(is_safe(name), "{name}");
    }
    for name in [
        "script.py",
        "deploy.ps1",
        "evil.vbs",
        "app.js",
        "app.hta",
        "build.cmd",
        "build.bat",
        "run.exe",
        "legacy.com",
        "setup.msi",
        "shortcut.lnk",
        "site.url",
        "saver.scr",
        "tool.jar",
        "keys.reg",
        "run.sh",
        "hook.dll",
        "macro.docm",
        "sheet.xlsm",
        "../escape.txt",
    ] {
        assert!(!is_safe(name), "{name}");
    }
    for elsewhere in [r"\\evil\share\notes.txt", "//evil/share/notes.txt"] {
        let elsewhere = Path::new(elsewhere);
        assert!(!is_safe_external_open_path(elsewhere));
        assert!(sage_acp_core::reveal_local_path(elsewhere).is_err());
    }
    for unusable in [
        "relative/notes.txt",
        "/repo/bad\"quote.txt",
        "/repo/bad\nline.txt",
    ] {
        let path = Path::new(unusable);
        assert!(
            sage_acp_core::reveal_local_path(path).is_err(),
            "{unusable:?}"
        );
    }
}

#[test]
fn a_picture_of_the_project_loads_nothing_from_elsewhere() {
    let folder = TestTempDir::new("sage-pictures");
    let repo = folder.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let project = runtime.create_project(&repo).unwrap().project.unwrap();
    let picture = ResourceRef {
        root_id: project.roots[0].id.clone(),
        relative_path: "picture.svg".into(),
    };
    for (content, is_shown) in [
        (
            r##"<defs><g id="a"/></defs><rect fill="url(#a)"/><use href="#a"/>"##,
            true,
        ),
        (r#"<image href="\\server\share\x.png"/>"#, false),
        (r#"<use href="\\server\share\x.png#a"/>"#, false),
        (r#"<use xlink:href="file:///dev/zero#a"/>"#, false),
        (r#"<use xlink:href="https://evil.example/x.svg#a"/>"#, false),
        (
            r#"<g style="background:url(http://evil.example/p.png)"/>"#,
            false,
        ),
        (r#"<g style="background:url(file:///etc/passwd)"/>"#, false),
    ] {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{content}</svg>"#);
        std::fs::write(repo.join("picture.svg"), svg).unwrap();
        let read = runtime.read_image_file(&project.id, &picture);
        assert_eq!(read.is_ok(), is_shown, "{content}");
    }
}
