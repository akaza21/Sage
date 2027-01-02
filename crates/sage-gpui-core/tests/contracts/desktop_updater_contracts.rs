//! Black-box contracts for Sage's cross-OS desktop self-updater:
//! 1. Release feed parsing, semver comparison, GitHub HTTPS + redirect allowlist, and 404 calm outcome.
//! 2. Loopback HTTP download, SHA-256 verification, bounded zip/tar.gz extraction (size cap & path traversal), and per-attempt staging isolation.
//! 3. Local binary & archive idempotency, real OS swap script happy path + rollback + relaunch-on-failure, and startup receipt reconciliation.

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use flate2::Compression;
use flate2::write::GzEncoder;
use sage_gpui_core::updater::apply::swap_files_with_rollback;
use sage_gpui_core::updater::archive::{extract_archive, is_safe_staged_filename};
use sage_gpui_core::updater::feed::{
    check_for_update, parse_github_release_json, parse_sha256_for_asset, validate_update_url,
};
use sage_gpui_core::updater::staging::{
    prune_stale_staged_dirs, reconcile_startup_install_receipt, stage_update, write_install_receipt,
};
use sage_gpui_core::updater::{
    CurrentBuild, InstallReceipt, OfferLocation, PlatformAsset, UpdateCheckOutcome, UpdateError,
    UpdateSource, UpdateStartupNotice, is_newer_version, load_local_update_dir,
    save_local_update_dir, sha256_file,
};
use sage_test_support::TestTempDir;

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    build_stored_zip_with_override(entries, None)
}

fn build_stored_zip_with_override(
    entries: &[(&str, &[u8])],
    declared_uncomp_size: Option<u32>,
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let name_b = name.as_bytes();
        let len = data.len() as u32;
        let uncomp = declared_uncomp_size.unwrap_or(len);
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&uncomp.to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_b);
        out.extend_from_slice(data);

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&uncomp.to_le_bytes());
        central.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_b);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn build_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, data) in entries {
        let mut hdr = [0u8; 512];
        let nb = name.as_bytes();
        hdr[..nb.len()].copy_from_slice(nb);
        hdr[100..107].copy_from_slice(b"0000755");
        let size_oct = format!("{:011o}", data.len());
        hdr[124..135].copy_from_slice(size_oct.as_bytes());
        hdr[156] = b'0';
        hdr[148..156].fill(b' ');
        let sum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
        let chk = format!("{sum:06o}\0 ");
        hdr[148..156].copy_from_slice(chk.as_bytes());
        tar.extend_from_slice(&hdr);
        tar.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        tar.extend(std::iter::repeat_n(0u8, pad));
    }
    tar.extend(std::iter::repeat_n(0u8, 1024));
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(&tar).unwrap();
    enc.finish().unwrap()
}

#[test]
fn feed_url_allowlist_semver_checksum_and_size_cap_enforce_boundaries() {
    assert!(
        validate_update_url(
            "https://api.github.com/repos/akaza21/Sage/releases/latest",
            false
        )
        .is_ok()
    );
    assert!(validate_update_url("https://objects.githubusercontent.com/pkg.zip", false).is_ok());
    assert!(validate_update_url("http://github.com/akaza21/Sage", false).is_err());
    assert!(validate_update_url("https://evil.example/sage.zip", false).is_err());
    assert!(validate_update_url("https://user:pass@github.com/x", false).is_err());
    assert!(validate_update_url("http://127.0.0.1:8080/release.json", false).is_err());
    assert!(validate_update_url("http://127.0.0.1:8080/release.json", true).is_ok());

    for (cur, cand, expected) in [
        ("0.1.0", "v0.2.0", true),
        ("0.1.0", "0.1.1", true),
        ("0.1.0", "v0.1.0", false),
        ("0.2.0", "v0.1.9", false),
        ("0.1.0", "invalid", false),
    ] {
        assert_eq!(is_newer_version(cur, cand), expected, "{cur} vs {cand}");
    }

    let sha = "a".repeat(64);
    let sums = format!("{sha}  sage-gpui-windows-x86_64.zip\n");
    assert_eq!(
        parse_sha256_for_asset(&sums, "sage-gpui-windows-x86_64.zip"),
        Some(sha)
    );
    assert_eq!(parse_sha256_for_asset(&sums, "other.zip"), None);

    let json = serde_json::json!({
        "tag_name": "v0.2.0",
        "html_url": "https://github.com/akaza21/Sage/releases/tag/v0.2.0",
        "assets": [
            {
                "name": "sage-gpui-windows-x86_64.zip",
                "size": 12345,
                "browser_download_url": "https://github.com/akaza21/Sage/releases/download/v0.2.0/sage-gpui-windows-x86_64.zip"
            },
            {
                "name": "SHA256SUMS.txt",
                "browser_download_url": "https://github.com/akaza21/Sage/releases/download/v0.2.0/SHA256SUMS.txt"
            }
        ]
    })
    .to_string();
    let parsed = parse_github_release_json(&json, PlatformAsset::WindowsX64Zip).unwrap();
    assert_eq!(parsed.tag_name, "v0.2.0");
    assert_eq!(parsed.checksum_urls.len(), 1);
    assert!(parse_github_release_json(&json, PlatformAsset::MacOsTarGz).is_err());

    assert_eq!(
        is_safe_staged_filename("./sage-gpui.exe", "sage-gpui.exe"),
        Some("sage-gpui.exe".to_owned())
    );
    assert_eq!(
        is_safe_staged_filename("sage-host-linux-x86_64", "sage-gpui"),
        Some("sage-host-linux-x86_64".to_owned())
    );
    assert_eq!(
        is_safe_staged_filename("../evil.exe", "sage-gpui.exe"),
        None
    );
    assert_eq!(is_safe_staged_filename("/etc/passwd", "sage-gpui"), None);
    assert_eq!(
        is_safe_staged_filename("C:\\Windows\\x.exe", "sage-gpui.exe"),
        None
    );

    let dir = TestTempDir::new("sage-updater-cap");
    let oversized =
        build_stored_zip_with_override(&[("sage-gpui.exe", b"tiny")], Some(300 * 1024 * 1024));
    let zip_path = dir.join("oversized.zip");
    fs::write(&zip_path, oversized).unwrap();
    assert!(matches!(
        extract_archive(
            &zip_path,
            dir.path(),
            "sage-gpui.exe",
            true,
            &AtomicBool::new(false)
        ),
        Err(UpdateError::InvalidArchive(_))
    ));
}

#[test]
fn remote_feed_handles_404_redirect_rejection_sha256_tampering_and_staging_isolation() {
    let dir = TestTempDir::new("sage-updater-remote");
    let cancel = AtomicBool::new(false);
    let zip_bytes = build_stored_zip(&[
        ("sage-gpui.exe", b"new-windows-binary-v2"),
        ("sage-host-linux-x86_64", b"helper-v2"),
        ("../escape.txt", b"must-be-ignored"),
    ]);
    let zip_path = dir.join("tmp.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_file(&zip_path).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let release_json = serde_json::json!({
        "tag_name": "v0.2.0",
        "html_url": format!("{base_url}/tag"),
        "assets": [
            {"name": "sage-gpui-windows-x86_64.zip", "size": zip_bytes.len(), "browser_download_url": format!("{base_url}/pkg.zip")},
            {"name": "SHA256SUMS.txt", "browser_download_url": format!("{base_url}/SHA256SUMS.txt")}
        ]
    })
    .to_string();
    let sums_body = format!("{zip_sha}  sage-gpui-windows-x86_64.zip\n");
    let routes = [
        (
            "/latest".to_owned(),
            (200u16, None, release_json.into_bytes()),
        ),
        (
            "/SHA256SUMS.txt".to_owned(),
            (200, None, sums_body.into_bytes()),
        ),
        ("/pkg.zip".to_owned(), (200, None, zip_bytes.clone())),
        (
            "/bad.zip".to_owned(),
            (200, None, b"tampered-bytes".to_vec()),
        ),
        ("/empty".to_owned(), (404, None, Vec::new())),
        (
            "/evil-redir".to_owned(),
            (
                302,
                Some("https://evil.example/pkg.zip".to_owned()),
                Vec::new(),
            ),
        ),
    ];
    let srv = std::thread::spawn(move || {
        for _ in 0..7 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut req = [0u8; 2048];
            let n = stream.read(&mut req).unwrap_or(0);
            let path = String::from_utf8_lossy(&req[..n])
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_owned();
            if let Some((_, (code, loc, body))) = routes.iter().find(|(p, _)| *p == path) {
                let mut hdr = format!(
                    "HTTP/1.1 {code} OK\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                if let Some(loc) = loc {
                    hdr.push_str(&format!("Location: {loc}\r\n"));
                }
                hdr.push_str("\r\n");
                let _ = stream.write_all(hdr.as_bytes());
                let _ = stream.write_all(body);
            }
        }
    });

    let current = CurrentBuild {
        version: "0.1.0".to_owned(),
        exe_path: dir.join("cur.exe"),
        exe_sha256: None,
    };
    assert!(matches!(
        check_for_update(
            &UpdateSource::GitHubRelease {
                api_url: format!("{base_url}/empty")
            },
            &current,
            Some(PlatformAsset::WindowsX64Zip),
            &cancel
        ),
        Ok(UpdateCheckOutcome::NoPublishedRelease)
    ));
    assert!(matches!(
        check_for_update(
            &UpdateSource::GitHubRelease {
                api_url: format!("{base_url}/evil-redir")
            },
            &current,
            Some(PlatformAsset::WindowsX64Zip),
            &cancel
        ),
        Err(UpdateError::DisallowedUrl(_))
    ));
    assert!(matches!(
        check_for_update(
            &UpdateSource::GitHubRelease {
                api_url: format!("{base_url}/latest")
            },
            &current,
            None,
            &cancel
        ),
        Err(UpdateError::NoMatchingAsset(_))
    ));

    let UpdateCheckOutcome::Available(offer) = check_for_update(
        &UpdateSource::GitHubRelease {
            api_url: format!("{base_url}/latest"),
        },
        &current,
        Some(PlatformAsset::WindowsX64Zip),
        &cancel,
    )
    .unwrap() else {
        panic!("expected Available offer");
    };
    let profile = dir.join("profile");
    let staged1 = stage_update(
        &profile,
        &offer,
        PlatformAsset::WindowsX64Zip,
        true,
        &cancel,
        &mut |_, _| {},
    )
    .unwrap();
    let staged2 = stage_update(
        &profile,
        &offer,
        PlatformAsset::WindowsX64Zip,
        true,
        &cancel,
        &mut |_, _| {},
    )
    .unwrap();
    assert_ne!(
        staged1.staged_dir, staged2.staged_dir,
        "each staging attempt must use a distinct directory"
    );
    assert_eq!(
        fs::read(&staged1.staged_binary).unwrap(),
        b"new-windows-binary-v2"
    );
    assert_eq!(staged1.helper_binaries.len(), 1);
    assert!(
        !staged1
            .staged_dir
            .parent()
            .unwrap()
            .join("escape.txt")
            .exists()
    );

    let mut bad_offer = offer;
    bad_offer.location = OfferLocation::RemoteUrl(format!("{base_url}/bad.zip"));
    assert!(matches!(
        stage_update(
            &profile,
            &bad_offer,
            PlatformAsset::WindowsX64Zip,
            true,
            &cancel,
            &mut |_, _| {}
        ),
        Err(UpdateError::ChecksumMismatch { .. })
    ));
    let _ = srv.join();

    prune_stale_staged_dirs(&profile);
    assert!(!staged1.staged_dir.exists() && !staged2.staged_dir.exists());

    let tgz_path = dir.join("linux.tar.gz");
    let tgz = build_tar_gz(&[
        ("./sage-gpui", b"linux-bin-v2"),
        ("./sage-host-linux-x86_64", b"linux-helper-v2"),
        ("../outside", b"nope"),
    ]);
    fs::write(&tgz_path, tgz).unwrap();
    let tgz_out = dir.join("tgz-out");
    fs::create_dir_all(&tgz_out).unwrap();
    extract_archive(&tgz_path, &tgz_out, "sage-gpui", false, &cancel).unwrap();
    assert_eq!(
        fs::read(tgz_out.join("sage-gpui")).unwrap(),
        b"linux-bin-v2"
    );
    assert_eq!(
        fs::read(tgz_out.join("sage-host-linux-x86_64")).unwrap(),
        b"linux-helper-v2"
    );
    assert!(!dir.join("outside").exists());
}

#[test]
fn local_archive_and_binary_swap_and_receipt_reconcile_cleanly() {
    let dir = TestTempDir::new("sage-updater-local");
    let profile = dir.join("profile");
    let install_dir = dir.join("install");
    let feed_dir = dir.join("feed");
    fs::create_dir_all(&install_dir).unwrap();
    fs::create_dir_all(&feed_dir).unwrap();

    let asset = PlatformAsset::current().expect("supported test arch");
    let bin_name = asset.binary_name();
    let target_exe = install_dir.join(bin_name);
    let target_helper = install_dir.join("sage-host-linux-x86_64");
    fs::write(&target_exe, b"sage-binary-v1").unwrap();
    fs::write(&target_helper, b"helper-v1").unwrap();

    let archive_bytes = if asset.is_zip() {
        build_stored_zip(&[
            (bin_name, b"sage-binary-v2"),
            ("sage-host-linux-x86_64", b"helper-v2"),
        ])
    } else {
        build_tar_gz(&[
            (bin_name, b"sage-binary-v2"),
            ("sage-host-linux-x86_64", b"helper-v2"),
        ])
    };
    let archive_path = feed_dir.join(asset.archive_name());
    fs::write(&archive_path, &archive_bytes).unwrap();
    fs::write(feed_dir.join("source.txt"), "deadbeef12345678\n").unwrap();
    let arch_sha = sha256_file(&archive_path).unwrap();
    fs::write(
        feed_dir.join("SHA256SUMS.txt"),
        format!("{arch_sha}  {}\n", asset.archive_name()),
    )
    .unwrap();

    save_local_update_dir(&profile, Some(&feed_dir.to_string_lossy())).unwrap();
    assert_eq!(
        load_local_update_dir(&profile).as_deref(),
        Some(feed_dir.to_string_lossy().as_ref())
    );

    let cancel = AtomicBool::new(false);
    let cur_v1 = CurrentBuild {
        version: "0.1.0".to_owned(),
        exe_path: target_exe.clone(),
        exe_sha256: Some(sha256_file(&target_exe).unwrap()),
    };
    let UpdateCheckOutcome::Available(offer) = check_for_update(
        &UpdateSource::LocalFolder(feed_dir.clone()),
        &cur_v1,
        Some(asset),
        &cancel,
    )
    .unwrap() else {
        panic!("expected local archive offer");
    };
    assert_eq!(offer.version, "deadbeef");
    let staged = stage_update(&profile, &offer, asset, false, &cancel, &mut |_, _| {}).unwrap();

    let prev_sha = sha256_file(&target_exe).unwrap();
    let receipt = InstallReceipt {
        from_version: "0.1.0".to_owned(),
        from_sha256: Some(prev_sha),
        target_version: staged.version.clone(),
        target_sha256: staged.binary_sha256.clone(),
        target_exe: target_exe.display().to_string(),
        staged_dir: staged.staged_dir.display().to_string(),
        started_at_ms: 1,
    };
    write_install_receipt(&profile, &receipt).unwrap();
    swap_files_with_rollback(&target_exe, &staged.staged_dir, bin_name).unwrap();
    assert_eq!(fs::read(&target_exe).unwrap(), b"sage-binary-v2");
    assert_eq!(fs::read(&target_helper).unwrap(), b"helper-v2");

    let cur_v2 = CurrentBuild {
        version: "0.1.0".to_owned(),
        exe_path: target_exe.clone(),
        exe_sha256: Some(sha256_file(&target_exe).unwrap()),
    };
    assert_eq!(
        check_for_update(
            &UpdateSource::LocalFolder(feed_dir),
            &cur_v2,
            Some(asset),
            &cancel
        )
        .unwrap(),
        UpdateCheckOutcome::UpToDate,
        "local release archive matching current binary must report UpToDate"
    );
    let notice = reconcile_startup_install_receipt(&profile, &cur_v2);
    assert_eq!(
        notice,
        Some(UpdateStartupNotice::Succeeded {
            version: "deadbeef".to_owned()
        })
    );
    assert!(!Path::new(&format!("{}.prev", target_exe.display())).exists());
    assert!(!staged.staged_dir.exists());

    write_install_receipt(&profile, &receipt).unwrap();
    let failed_prev = reconcile_startup_install_receipt(&profile, &cur_v1);
    assert_eq!(
        failed_prev,
        Some(UpdateStartupNotice::Failed {
            target_version: "deadbeef".to_owned(),
            detail:
                "Sage restarted on the previous build; the update did not replace the executable."
                    .to_owned(),
        })
    );

    write_install_receipt(&profile, &receipt).unwrap();
    let cur_other = CurrentBuild {
        version: "0.1.0".to_owned(),
        exe_path: target_exe.clone(),
        exe_sha256: Some("0".repeat(64)),
    };
    let failed_other = reconcile_startup_install_receipt(&profile, &cur_other);
    assert_eq!(
        failed_other,
        Some(UpdateStartupNotice::Failed {
            target_version: "deadbeef".to_owned(),
            detail: "The installed build does not match the update.".to_owned(),
        })
    );

    let rb_dir = TestTempDir::new("sage-swap-rollback");
    let rb_install = rb_dir.join("install");
    let rb_staged = rb_dir.join("staged");
    fs::create_dir_all(&rb_install).unwrap();
    fs::create_dir_all(&rb_staged).unwrap();
    let rb_target = rb_install.join(bin_name);
    fs::write(&rb_target, b"original-v1").unwrap();
    fs::write(rb_install.join("sage-host-bad"), b"helper-v1").unwrap();
    fs::create_dir_all(rb_install.join("sage-host-bad.prev")).unwrap();
    fs::write(rb_install.join("sage-host-bad.prev").join("keep"), b"dir").unwrap();
    fs::write(rb_staged.join(bin_name), b"new-v2").unwrap();
    fs::write(rb_staged.join("sage-host-bad"), b"helper-v2").unwrap();
    assert!(
        swap_files_with_rollback(&rb_target, &rb_staged, bin_name).is_err(),
        "helper rename over directory .prev must fail"
    );
    assert_eq!(
        fs::read(&rb_target).unwrap(),
        b"original-v1",
        "swap_files_with_rollback must restore original main binary on helper failure"
    );
    assert_eq!(
        fs::read(rb_install.join("sage-host-bad")).unwrap(),
        b"helper-v1",
        "original helper must remain intact on failure"
    );
}

#[test]
fn update_swap_gate_hands_over_once_and_blocks_concurrent_exit_during_swap() {
    use sage_gpui_core::shell_shared::close_guard::UpdateSwapGate;
    use sage_gpui_core::updater::StagedUpdate;
    use std::path::PathBuf;
    use std::sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    let gate = Arc::new(UpdateSwapGate::new());
    let staged = StagedUpdate {
        version: "0.2.0".to_owned(),
        label: "v0.2.0".to_owned(),
        staged_dir: PathBuf::from("/tmp/staged"),
        staged_binary: PathBuf::from("/tmp/staged/sage-gpui"),
        binary_sha256: "a".repeat(64),
        helper_binaries: vec![],
    };
    gate.arm(PathBuf::from("/tmp/profile"), staged);

    let runs = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(Barrier::new(2));
    let swap_done = Arc::new(AtomicBool::new(false));

    let g1 = Arc::clone(&gate);
    let r1 = Arc::clone(&runs);
    let e1 = Arc::clone(&entered);
    let d1 = Arc::clone(&swap_done);
    let t1 = std::thread::spawn(move || {
        g1.run_once(|_, _| {
            r1.fetch_add(1, Ordering::SeqCst);
            e1.wait();
            std::thread::sleep(std::time::Duration::from_millis(80));
            d1.store(true, Ordering::Release);
        })
    });

    entered.wait();
    let second_ran = gate.run_once(|_, _| {
        runs.fetch_add(1, Ordering::SeqCst);
    });
    assert!(
        swap_done.load(Ordering::Acquire),
        "concurrent caller must wait until the in-flight swap finishes"
    );
    assert!(!second_ran, "second caller must not run the swap again");
    assert!(t1.join().unwrap(), "first caller must run the swap");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[test]
fn tampered_staged_binary_or_helper_is_refused_before_swap() {
    use sage_gpui_core::updater::apply::spawn_update_swapper;
    use sage_gpui_core::updater::staging::verify_staged_update;

    let dir = TestTempDir::new("sage-tamper-before-swap");
    let profile = dir.join("profile");
    let install = dir.join("install");
    let feed = dir.join("feed");
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&feed).unwrap();

    let asset = PlatformAsset::current().unwrap_or(PlatformAsset::LinuxX64TarGz);
    let bin_name = asset.binary_name();
    let target_exe = install.join(bin_name);
    let target_helper = install.join("sage-host-linux-x86_64");
    fs::write(&target_exe, b"original-bin").unwrap();
    fs::write(&target_helper, b"original-helper").unwrap();

    let src_bin = feed.join(bin_name);
    let src_helper = feed.join("sage-host-linux-x86_64");
    fs::write(&src_bin, b"verified-bin-v2").unwrap();
    fs::write(&src_helper, b"verified-helper-v2").unwrap();
    let offer = sage_gpui_core::updater::ReleaseOffer {
        version: "0.2.0".to_owned(),
        label: "v0.2.0".to_owned(),
        location: OfferLocation::LocalBinary(src_bin),
        expected_sha256: sha256_file(&feed.join(bin_name)).unwrap(),
        expected_bytes: None,
        release_url: None,
    };
    let cancel = AtomicBool::new(false);
    let staged = stage_update(&profile, &offer, asset, false, &cancel, &mut |_, _| {}).unwrap();
    assert!(verify_staged_update(&staged).is_ok());

    fs::write(&staged.staged_binary, b"verified-bin-v2-tampered").unwrap();
    assert!(matches!(
        spawn_update_swapper(&target_exe, &staged, 0, false, None),
        Err(UpdateError::ChecksumMismatch { .. })
    ));
    assert_eq!(fs::read(&target_exe).unwrap(), b"original-bin");

    fs::write(&staged.staged_binary, b"verified-bin-v2").unwrap();
    fs::write(&staged.helper_binaries[0].path, b"tampered-helper").unwrap();
    assert!(matches!(
        spawn_update_swapper(&target_exe, &staged, 0, false, None),
        Err(UpdateError::ChecksumMismatch { .. })
    ));
    assert_eq!(fs::read(&target_helper).unwrap(), b"original-helper");

    fs::write(&staged.helper_binaries[0].path, b"verified-helper-v2").unwrap();
    fs::write(staged.staged_dir.join("sage-host-extra"), b"injected").unwrap();
    assert!(matches!(
        spawn_update_swapper(&target_exe, &staged, 0, false, None),
        Err(UpdateError::InvalidArchive(_))
    ));
    assert_eq!(fs::read(&target_exe).unwrap(), b"original-bin");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_swap_script_swaps_and_rolls_back_on_failure() {
    use sage_gpui_core::updater::{StagedHelper, StagedUpdate, apply::spawn_update_swapper};

    let dir = TestTempDir::new("sage-macos-swap-script");
    let install = dir.join("install");
    let staged = dir.join("staged");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&staged).unwrap();
    let target = install.join("sage-gpui");
    fs::write(&target, b"old-mac-v1").unwrap();
    let staged_bin = staged.join("sage-gpui");
    fs::write(&staged_bin, b"new-mac-v2").unwrap();
    let update = StagedUpdate {
        version: "0.2.0".to_owned(),
        label: "v0.2.0".to_owned(),
        staged_dir: staged.clone(),
        staged_binary: staged_bin.clone(),
        binary_sha256: sha256_file(&staged_bin).unwrap(),
        helper_binaries: vec![],
    };
    let child = spawn_update_swapper(&target, &update, 0, false, None)
        .unwrap()
        .unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    assert_eq!(fs::read(&target).unwrap(), b"new-mac-v2");

    fs::write(&target, b"stable-mac-v2").unwrap();
    fs::write(install.join("sage-host-bad"), b"helper-v2").unwrap();
    fs::create_dir_all(install.join("sage-host-bad.prev")).unwrap();
    fs::write(install.join("sage-host-bad.prev").join("keep"), b"dir").unwrap();
    fs::write(&staged_bin, b"broken-mac-v3").unwrap();
    let staged_helper = staged.join("sage-host-bad");
    fs::write(&staged_helper, b"helper-v3").unwrap();
    let rollback_update = StagedUpdate {
        version: "0.3.0".to_owned(),
        label: "v0.3.0".to_owned(),
        staged_dir: staged.clone(),
        staged_binary: staged_bin.clone(),
        binary_sha256: sha256_file(&staged_bin).unwrap(),
        helper_binaries: vec![StagedHelper {
            sha256: sha256_file(&staged_helper).unwrap(),
            path: staged_helper,
        }],
    };
    let child = spawn_update_swapper(&target, &rollback_update, 0, false, None)
        .unwrap()
        .unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    assert_eq!(fs::read(&target).unwrap(), b"stable-mac-v2");
    assert_eq!(
        fs::read(install.join("sage-host-bad")).unwrap(),
        b"helper-v2"
    );
}

#[cfg(windows)]
#[test]
fn windows_swap_script_swaps_rolls_back_on_failure_and_always_relaunches() {
    use sage_gpui_core::updater::{StagedHelper, StagedUpdate, apply::spawn_update_swapper};

    let dir = TestTempDir::new("sage-win-swap-script");
    let install = dir.join("install");
    let staged = dir.join("staged");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&staged).unwrap();

    let target = install.join("sage-gpui.exe");
    let helper = install.join("sage-host-linux-x86_64");
    fs::write(&target, b"old-exe-v1").unwrap();
    fs::write(&helper, b"old-helper-v1").unwrap();
    let staged_bin = staged.join("sage-gpui.exe");
    let staged_helper = staged.join("sage-host-linux-x86_64");
    fs::write(&staged_bin, b"new-exe-v2").unwrap();
    fs::write(&staged_helper, b"new-helper-v2").unwrap();
    let update = StagedUpdate {
        version: "0.2.0".to_owned(),
        label: "v0.2.0".to_owned(),
        staged_dir: staged.clone(),
        staged_binary: staged_bin.clone(),
        binary_sha256: sha256_file(&staged_bin).unwrap(),
        helper_binaries: vec![StagedHelper {
            sha256: sha256_file(&staged_helper).unwrap(),
            path: staged_helper,
        }],
    };
    let child = spawn_update_swapper(&target, &update, 0, false, Some(1))
        .unwrap()
        .unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    assert_eq!(fs::read(&target).unwrap(), b"new-exe-v2");
    assert_eq!(fs::read(&helper).unwrap(), b"new-helper-v2");
    assert_eq!(
        fs::read(format!("{}.prev", target.display())).unwrap(),
        b"old-exe-v1"
    );

    let marker = dir.join("relaunched.txt");
    let src = dir.join("stub.rs");
    let stub = install.join("sage-stub.exe");
    fs::write(
        &src,
        format!(
            "fn main() {{ std::fs::write({:?}, \"v1-alive\").unwrap(); }}",
            marker.to_string_lossy()
        ),
    )
    .unwrap();
    assert!(
        std::process::Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&stub)
            .status()
            .unwrap()
            .success()
    );
    let stub_orig = fs::read(&stub).unwrap();

    let bad_staged = dir.join("bad-staged");
    fs::create_dir_all(&bad_staged).unwrap();
    let bad_bin = bad_staged.join("sage-stub.exe");
    let bad_helper = bad_staged.join("sage-host-broken");
    fs::write(&bad_bin, b"broken-v2-bytes").unwrap();
    fs::write(&bad_helper, b"helper-v2").unwrap();
    let locked_helper = install.join("sage-host-broken");
    fs::write(&locked_helper, b"helper-v1").unwrap();
    let hold_helper_lock = {
        use std::os::windows::fs::OpenOptionsExt as _;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked_helper)
            .unwrap()
    };
    let bad_update = StagedUpdate {
        version: "0.3.0".to_owned(),
        label: "v0.3.0".to_owned(),
        staged_dir: bad_staged.clone(),
        staged_binary: bad_bin.clone(),
        binary_sha256: sha256_file(&bad_bin).unwrap(),
        helper_binaries: vec![StagedHelper {
            sha256: sha256_file(&bad_helper).unwrap(),
            path: bad_helper,
        }],
    };
    let child = spawn_update_swapper(&stub, &bad_update, 0, true, Some(1))
        .unwrap()
        .unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    drop(hold_helper_lock);
    assert_eq!(
        fs::read(&stub).unwrap(),
        stub_orig,
        "failed swap must roll back original executable intact"
    );
    assert_eq!(
        fs::read(&locked_helper).unwrap(),
        b"helper-v1",
        "locked helper must remain intact after rollback"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !marker.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(
        fs::read_to_string(&marker).unwrap_or_default(),
        "v1-alive",
        "failed swap must still relaunch the restored original executable"
    );
}
