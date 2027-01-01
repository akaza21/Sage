//! Black-box contracts for Sage's cross-OS desktop self-updater:
//! 1. Release feed parsing, semver comparison, and GitHub HTTPS allowlist enforcement.
//! 2. Loopback HTTP download, mandatory SHA-256 verification, and bounded zip/tar.gz extraction with path-traversal rejection.
//! 3. Local build folder discovery (idempotent when already on target SHA-256), atomic swap with helpers, and startup receipt reconciliation.

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use flate2::Compression;
use flate2::write::GzEncoder;
use sage_gpui::updater::apply::swap_files_with_rollback;
use sage_gpui::updater::archive::{extract_archive, is_safe_staged_filename};
use sage_gpui::updater::feed::{
    check_for_update, parse_github_release_json, parse_sha256_for_asset, validate_update_url,
};
use sage_gpui::updater::staging::{
    reconcile_startup_install_receipt, stage_update, write_install_receipt,
};
use sage_gpui::updater::{
    CurrentBuild, InstallReceipt, PlatformAsset, UpdateError, UpdateSource, UpdateStartupNotice,
    is_newer_version, load_local_update_dir, save_local_update_dir, sha256_file,
};
use sage_test_support::TestTempDir;

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let name_b = name.as_bytes();
        let len = data.len() as u32;
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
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
        central.extend_from_slice(&len.to_le_bytes());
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
fn feed_url_allowlist_semver_and_checksum_parsing_enforce_boundaries() {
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
        Some(sha.clone())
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
}

#[test]
fn remote_feed_downloads_verifies_sha256_extracts_archives_and_rejects_tampering() {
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
    let routes = vec![
        ("/latest".to_owned(), release_json.into_bytes()),
        ("/SHA256SUMS.txt".to_owned(), sums_body.into_bytes()),
        ("/pkg.zip".to_owned(), zip_bytes.clone()),
        ("/bad.zip".to_owned(), b"tampered-bytes".to_vec()),
    ];
    let srv = std::thread::spawn(move || {
        for _ in 0..4 {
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
            if let Some((_, body)) = routes.iter().find(|(p, _)| *p == path) {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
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
    let source = UpdateSource::GitHubRelease {
        api_url: format!("{base_url}/latest"),
    };
    let offer = check_for_update(&source, &current, PlatformAsset::WindowsX64Zip, &cancel)
        .unwrap()
        .expect("offer expected");
    assert_eq!(offer.version, "0.2.0");
    let profile = dir.join("profile");
    let mut progress_hits = 0usize;
    let staged = stage_update(
        &profile,
        &offer,
        PlatformAsset::WindowsX64Zip,
        true,
        &cancel,
        &mut |_, _| progress_hits += 1,
    )
    .unwrap();
    assert!(progress_hits >= 1);
    assert_eq!(
        fs::read(&staged.staged_binary).unwrap(),
        b"new-windows-binary-v2"
    );
    assert_eq!(staged.helper_binaries.len(), 1);
    assert!(
        !staged
            .staged_dir
            .parent()
            .unwrap()
            .join("escape.txt")
            .exists()
    );

    let mut bad_offer = offer;
    bad_offer.location =
        sage_gpui::updater::OfferLocation::RemoteUrl(format!("{base_url}/bad.zip"));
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
fn local_folder_swap_and_startup_receipt_reconcile_cleanly() {
    let dir = TestTempDir::new("sage-updater-local");
    let profile = dir.join("profile");
    let install_dir = dir.join("install");
    let feed_dir = dir.join("feed");
    fs::create_dir_all(&install_dir).unwrap();
    fs::create_dir_all(&feed_dir).unwrap();

    let asset = PlatformAsset::current();
    let bin_name = asset.binary_name();
    let target_exe = install_dir.join(bin_name);
    let target_helper = install_dir.join("sage-host-linux-x86_64");
    fs::write(&target_exe, b"sage-binary-v1").unwrap();
    fs::write(&target_helper, b"helper-v1").unwrap();

    let feed_exe = feed_dir.join(bin_name);
    fs::write(&feed_exe, b"sage-binary-v2").unwrap();
    fs::write(feed_dir.join("sage-host-linux-x86_64"), b"helper-v2").unwrap();
    fs::write(feed_dir.join("source.txt"), "deadbeef12345678\n").unwrap();
    let v2_sha = sha256_file(&feed_exe).unwrap();
    fs::write(
        feed_dir.join("SHA256SUMS.txt"),
        format!("{v2_sha}  {bin_name}\n"),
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
    let offer = check_for_update(
        &UpdateSource::LocalFolder(feed_dir.clone()),
        &cur_v1,
        asset,
        &cancel,
    )
    .unwrap()
    .expect("local update available");
    assert_eq!(offer.version, "deadbeef");
    let staged = stage_update(&profile, &offer, asset, false, &cancel, &mut |_, _| {}).unwrap();
    assert_eq!(staged.binary_sha256, v2_sha);

    let receipt = InstallReceipt {
        from_version: "0.1.0".to_owned(),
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
    assert!(Path::new(&format!("{}.prev", target_exe.display())).exists());

    let cur_v2 = CurrentBuild {
        version: "0.1.0".to_owned(),
        exe_path: target_exe.clone(),
        exe_sha256: Some(sha256_file(&target_exe).unwrap()),
    };
    assert!(
        check_for_update(
            &UpdateSource::LocalFolder(feed_dir),
            &cur_v2,
            asset,
            &cancel
        )
        .unwrap()
        .is_none(),
        "already running the same binary hash must report up to date"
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
    let failed = reconcile_startup_install_receipt(&profile, &cur_v1);
    assert!(matches!(failed, Some(UpdateStartupNotice::Failed { .. })));
}
