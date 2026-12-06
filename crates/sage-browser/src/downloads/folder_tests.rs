use super::*;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "sage-download-folder-{name}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(admit_folder(&path).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn free(_: &Path) -> bool {
    false
}

#[test]
fn slow_reservation_conflicts_stop_at_the_deadline_and_release_admission() {
    use crate::downloads::{MAX_ACTIVE_DOWNLOADS, io::Executor};
    use std::{
        io,
        sync::mpsc,
        time::{Duration, Instant},
    };

    let folder = Scratch::new("slow-conflict");
    let executor = Executor::new(Duration::from_secs(2));
    let held = (0..MAX_ACTIVE_DOWNLOADS - 1)
        .map(|_| executor.acquire(&folder.0).unwrap())
        .collect::<Vec<_>>();
    let destination = executor.acquire(&folder.0).unwrap();
    assert!(executor.acquire(&folder.0).is_none());
    let path = folder.0.clone();
    let (finished, work_done) = mpsc::sync_channel(1);
    let (done, completion) = mpsc::sync_channel(1);
    assert!(destination.run(
        move |_, deadline| {
            let mut first = true;
            let reserved =
                unique_destination_with(&path, "report.txt", free, deadline, |candidate| {
                    if first {
                        first = false;
                        while deadline.check().is_ok() {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(io::ErrorKind::AlreadyExists.into())
                    } else {
                        placeholder::create(candidate)
                    }
                });
            let selected = reserved.as_ref().map(|value| value.path.clone());
            if let Some(reserved) = reserved {
                reserved.delete_if_empty();
            }
            finished.send(selected).unwrap();
            deadline.check()
        },
        move |result| {
            done.send(result).ok();
        },
        |_| {},
    ));
    assert_eq!(
        completion
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut,
    );
    let selected = work_done.recv_timeout(Duration::from_secs(5)).unwrap();
    let limit = Instant::now() + Duration::from_secs(2);
    let next = loop {
        if let Some(next) = executor.acquire(&folder.0) {
            break next;
        }
        assert!(
            Instant::now() < limit,
            "expired planning retained admission"
        );
        std::thread::yield_now();
    };
    drop((next, held));
    assert_eq!(selected, None, "expiry must stop the reservation search");
    assert!(!folder.0.join("report (1).txt").exists());
}

#[test]
fn a_saved_path_that_became_a_file_asks_again() {
    let parent = Scratch::new("became-file");
    let path = parent.0.join("downloads");
    std::fs::write(&path, b"not a folder").unwrap();
    assert!(matches!(
        plan(Some(&path), "a.txt", None, free),
        Plan::Ask { remember: true, .. }
    ));
}

#[test]
fn ordinary_types_are_not_dangerous() {
    for name in [
        "report.pdf",
        "archive.zip",
        "photo.jpeg",
        "README",
        ".env",
        "data.csv",
    ] {
        assert!(!is_dangerous(name), "{name}");
    }
    for name in [
        "a.EXE", "b.cmd", "c.vbs", "d.msix", "e.hta", "f.reg", "g.jar",
    ] {
        assert!(is_dangerous(name), "{name}");
    }
}

#[test]
fn file_names_lose_traversal_separators_and_reserved_forms() {
    let cases = [
        ("../../etc/passwd", "passwd"),
        (r"..\..\Windows\win.ini", "win.ini"),
        ("..", "download"),
        ("", "download"),
        ("   ", "download"),
        ("a:b*c?.txt", "a_b_c_.txt"),
        ("name.txt. . ", "name.txt"),
        ("CON.txt", "_CON.txt"),
        ("lpt1", "_lpt1"),
        ("COM\u{b9}.txt", "_COM\u{b9}.txt"),
        ("conout$", "_conout$"),
        ("nul .tar.gz", "_nul .tar.gz"),
        ("evil\u{202e}gpj.exe", "evilgpj.exe"),
        ("tab\tname\n.txt", "tabname.txt"),
        ("console.log", "console.log"),
    ];
    for (input, expected) in cases {
        assert_eq!(sanitize_file_name(input), expected, "{input:?}");
    }
}

#[test]
fn long_file_names_are_bounded_and_keep_their_extension() {
    let name = format!("{}.pdf", "é".repeat(300));
    let sanitized = sanitize_file_name(&name);
    assert!(sanitized.len() <= MAX_NAME_BYTES);
    assert!(sanitized.ends_with(".pdf"));
    let name = format!("a.{}", "x".repeat(400));
    assert!(sanitize_file_name(&name).len() <= MAX_NAME_BYTES);
}

#[test]
fn every_destination_is_a_direct_child_of_the_folder() {
    let folder = Scratch::new("child");
    for name in ["../escape.txt", r"..\escape.txt", "/abs.txt", "C:evil.txt"] {
        let Plan::Silent(Placeholder { path, .. }) = plan(Some(&folder.0), name, None, free) else {
            panic!("{name} asked");
        };
        assert_eq!(path.parent(), Some(folder.0.as_path()), "{name}");
    }
}

#[test]
fn a_relative_stored_folder_is_never_used() {
    assert!(matches!(
        plan(Some(Path::new("downloads")), "a.txt", None, free),
        Plan::Ask { remember: true, .. }
    ));
}

#[cfg(unix)]
#[test]
fn a_read_only_saved_folder_asks_again() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Scratch::new("read-only");
    std::fs::set_permissions(&folder.0, std::fs::Permissions::from_mode(0o555)).unwrap();
    let writable = is_writable(&folder.0);
    let planned = plan(Some(&folder.0), "a.txt", None, free);
    std::fs::set_permissions(&folder.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    if writable {
        assert!(matches!(planned, Plan::Silent(_)));
    } else {
        assert!(matches!(planned, Plan::Ask { remember: true, .. }));
    }
}

#[test]
fn a_silent_save_reserves_its_name_on_disk() {
    let folder = Scratch::new("reserve");
    let Plan::Silent(first) = plan(Some(&folder.0), "a.txt", None, free) else {
        panic!("asked");
    };
    assert_eq!(std::fs::metadata(&first.path).unwrap().len(), 0);
    let Plan::Silent(second) = plan(Some(&folder.0), "a.txt", None, free) else {
        panic!("asked");
    };
    assert_eq!(second.path, folder.0.join("a (1).txt"));
}

#[test]
fn a_dangerous_content_type_asks_whatever_the_name_says() {
    let folder = Scratch::new("mime");
    for mime in [
        "application/x-msdownload",
        "Application/X-MSDownload; charset=binary",
        "application/vnd.microsoft.portable-executable",
        "application/x-msi",
    ] {
        assert!(
            matches!(
                plan(Some(&folder.0), "report.pdf", Some(mime), free),
                Plan::Ask {
                    remember: false,
                    ..
                }
            ),
            "{mime}"
        );
    }
    assert!(matches!(
        plan(Some(&folder.0), "report.pdf", Some("application/pdf"), free),
        Plan::Silent(_)
    ));
}

#[test]
fn office_add_ins_and_other_installers_are_dangerous() {
    for name in [
        "addin.vsto",
        "x.ocx",
        "x.cab",
        "x.appinstaller",
        "x.msixbundle",
        "x.settingcontent-ms",
        "x.xlam",
        "x.wsf",
        "x.cpl",
        "x.application",
    ] {
        assert!(is_dangerous(name), "{name}");
    }
}

#[test]
fn the_write_probe_leaves_nothing_behind() {
    let folder = Scratch::new("probe");
    assert!(admit_folder(&folder.0).is_some());
    let left: Vec<_> = std::fs::read_dir(&folder.0).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_unix_write_check_creates_nothing_and_follows_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Scratch::new("access");
    assert!(is_writable(&folder.0));
    std::fs::set_permissions(&folder.0, std::fs::Permissions::from_mode(0o555)).unwrap();
    let read_only = is_writable(&folder.0);
    std::fs::set_permissions(&folder.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    assert_eq!(read_only, root, "only root may write to a 0o555 folder");
    assert!(!is_writable(&folder.0.join("missing")));
    let left: Vec<_> = std::fs::read_dir(&folder.0).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}
