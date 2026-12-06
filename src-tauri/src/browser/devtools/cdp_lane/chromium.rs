use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use sage_browser::devtools::cdp_lane::Chromium;

const DEFAULT_CHROMIUM: &str = "/opt/pw-browsers/chromium";

pub(super) fn launch() -> Chromium {
    let binary = std::env::var_os("SAGE_TEST_CHROMIUM")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CHROMIUM));
    assert!(
        Path::new(&binary).is_file(),
        "the cdp-lane feature needs Chromium at {}; set SAGE_TEST_CHROMIUM",
        binary.display()
    );
    let profile =
        std::env::temp_dir().join(format!("sage-cdp-lane-{}", uuid::Uuid::new_v4().simple()));
    let child = Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#)
        .arg(&binary)
        .args([
            "--headless=new",
            "--force-device-scale-factor=1",
            "--remote-debugging-pipe",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--mute-audio",
        ])
        .args(running_as_root().then_some("--no-sandbox"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("about:blank")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("launch Chromium");
    Chromium::from_child(child, profile)
}

fn running_as_root() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").is_ok_and(|process| process.uid() == 0)
}
