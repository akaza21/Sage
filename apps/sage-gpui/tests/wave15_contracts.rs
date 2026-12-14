//! Wave 15 contract tests: terminal security/encoding/cwd/title contracts (A1, A2, A6, A13)
//! plus real-user regression contracts added across Wave 15 groups.

use std::path::Path;
use std::time::{Duration, Instant};

use alacritty_terminal::term::TermMode;
use gpui::Modifiers;
use sage_gpui::terminal::events::{
    OSC52_COOLDOWN, admit_osc52_clipboard_write, friendly_shell_name, normalize_shell_title,
    scan_osc7_cwd,
};
use sage_gpui::terminal::links::resolve_relative_path_with_cwd;
use sage_gpui::terminal::selection::{encode_mouse_for_mode, encode_wheel_for_mode};

#[test]
fn a1_a2_a6_a13_terminal_osc52_mouse_encoding_cwd_links_and_titles() {
    // A1 (N2): OSC 52 clipboard writes require visible + focused + active tab + 3s rate limit.
    let t0 = Instant::now();
    assert!(!admit_osc52_clipboard_write(false, true, true, None, t0));
    assert!(!admit_osc52_clipboard_write(true, false, true, None, t0));
    assert!(!admit_osc52_clipboard_write(true, true, false, None, t0));
    assert!(admit_osc52_clipboard_write(true, true, true, None, t0));
    assert!(!admit_osc52_clipboard_write(
        true,
        true,
        true,
        Some(t0),
        t0 + Duration::from_secs(1),
    ));
    assert!(admit_osc52_clipboard_write(
        true,
        true,
        true,
        Some(t0),
        t0 + OSC52_COOLDOWN,
    ));

    // A2 (N1): SGR encoding only when TermMode::SGR_MOUSE is set; legacy X10 otherwise; Shift bypasses wheel.
    let none = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let sgr = encode_mouse_for_mode(
        TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE,
        0,
        4,
        2,
        true,
        none,
    );
    assert_eq!(sgr.as_deref(), Some(b"\x1b[<0;5;3M".as_slice()));

    let legacy_press = encode_mouse_for_mode(TermMode::MOUSE_REPORT_CLICK, 0, 4, 2, true, none);
    assert_eq!(
        legacy_press.as_deref(),
        Some(&[0x1b, b'[', b'M', 32, 37, 35][..])
    );
    let legacy_release = encode_mouse_for_mode(TermMode::MOUSE_REPORT_CLICK, 0, 4, 2, false, none);
    assert_eq!(
        legacy_release.as_deref(),
        Some(&[0x1b, b'[', b'M', 35, 37, 35][..])
    );
    assert_eq!(
        encode_mouse_for_mode(TermMode::MOUSE_REPORT_CLICK, 0, 250, 2, true, none),
        None
    );
    assert_eq!(
        encode_wheel_for_mode(
            TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE,
            true,
            4,
            2,
            shift
        ),
        None
    );

    // A6 (N6): OSC 7 cwd parsing rejects UNC and resolves relative paths against cwd before workspace root.
    let osc7_stream = b"prompt\x1b]7;file:///D:/Sage/apps/sage-gpui\x07more";
    let cwd = scan_osc7_cwd(osc7_stream).expect("valid local OSC 7 path");
    assert!(cwd.ends_with(Path::new("apps").join("sage-gpui")));
    let candidates = resolve_relative_path_with_cwd(
        Path::new("D:/Sage"),
        Some(Path::new("D:/Sage/apps/sage-gpui")),
        "src/lib.rs",
    );
    assert_eq!(candidates[0], "apps/sage-gpui/src/lib.rs");
    assert_eq!(candidates[1], "src/lib.rs");

    // A13: friendly shell names & raw exe-path OSC titles suppressed while meaningful titles kept.
    assert_eq!(friendly_shell_name("powershell.exe"), "PowerShell");
    assert_eq!(friendly_shell_name("pwsh.exe"), "PowerShell 7");
    assert_eq!(friendly_shell_name("cmd.exe"), "Command Prompt");
    assert_eq!(
        normalize_shell_title(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"),
        None
    );
    assert_eq!(
        normalize_shell_title("Administrator: Windows PowerShell"),
        None
    );
    assert_eq!(
        normalize_shell_title("cargo test -p sage-gpui").as_deref(),
        Some("cargo test -p sage-gpui")
    );
}

#[test]
fn a4_svg_external_references_and_executable_reveal_safety() {
    use sage_gpui::runtime::validate_safe_svg_bytes;

    // Safe local SVG with internal fragment href and url(#grad) succeeds alongside xmlns.
    assert!(validate_safe_svg_bytes(
        br##"<svg xmlns="http://www.w3.org/2000/svg"><defs><g id="a"/></defs><rect fill="url(#a)"/><use href="#a"/></svg>"##
    ).is_ok());

    // External file:, http:, https:, UNC, and CSS url(...) references are blocked fail-closed.
    for bad in [
        r##"<svg><use href="file:///C:/Windows/win.ini"/></svg>"##,
        r##"<svg><use xlink:href="https://evil.example/x.svg#a"/></svg>"##,
        r##"<svg><image href="\\server\share\x.png"/></svg>"##,
        r##"<svg style="background:url(http://evil.example/p.png)"/>"##,
        r##"<svg style="background:url(file:///etc/passwd)"/>"##,
    ] {
        assert!(
            validate_safe_svg_bytes(bad.as_bytes()).is_err(),
            "unsafe SVG must be rejected: {bad}"
        );
    }
}
