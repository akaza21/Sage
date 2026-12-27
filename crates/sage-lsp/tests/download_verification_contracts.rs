use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder};
use sage_lsp::download::{
    parse_github_release_api_json, resolve_latest_github_release, save_download,
};
use sage_lsp::{
    ArchiveFormat, LspDownloadSpec, LspError, LspPaths, ServerId, is_allowed_download_host,
    validate_download_url, verify_and_install_archive, verify_sha256,
};
use sha2::{Digest, Sha256};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sage_lsp_dl_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

fn build_tar_gz(entry_name: &str, payload: &[u8]) -> Vec<u8> {
    let mut tar = Vec::new();
    let mut header = [0u8; 512];
    header[..entry_name.len()].copy_from_slice(entry_name.as_bytes());
    header[100..108].copy_from_slice(b"0000755\0");
    let size_str = format!("{:011o}\0", payload.len());
    header[124..136].copy_from_slice(size_str.as_bytes());
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[148..156].copy_from_slice(b"        ");
    let csum: u32 = header.iter().map(|&b| b as u32).sum();
    let csum_str = format!("{csum:06o}\0 ");
    header[148..156].copy_from_slice(csum_str.as_bytes());

    tar.extend_from_slice(&header);
    tar.extend_from_slice(payload);
    let pad = (512 - (payload.len() % 512)) % 512;
    tar.extend(std::iter::repeat_n(0u8, pad));
    tar.extend(std::iter::repeat_n(0u8, 1024));

    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&tar).expect("gz write");
    gz.finish().expect("gz finish")
}

fn build_zip(entry_name: &str, payload: &[u8]) -> Vec<u8> {
    let mut deflater = DeflateEncoder::new(Vec::new(), Compression::fast());
    deflater.write_all(payload).expect("deflate");
    let comp = deflater.finish().expect("finish");

    let mut out = Cursor::new(Vec::new());
    let local_offset = out.position() as u32;
    out.write_all(b"PK\x03\x04").unwrap();
    out.write_all(&20u16.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&8u16.to_le_bytes()).unwrap();
    out.write_all(&0u32.to_le_bytes()).unwrap();
    out.write_all(&0u32.to_le_bytes()).unwrap();
    out.write_all(&(comp.len() as u32).to_le_bytes()).unwrap();
    out.write_all(&(payload.len() as u32).to_le_bytes())
        .unwrap();
    out.write_all(&(entry_name.len() as u16).to_le_bytes())
        .unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(entry_name.as_bytes()).unwrap();
    out.write_all(&comp).unwrap();

    let cd_offset = out.position() as u32;
    out.write_all(b"PK\x01\x02").unwrap();
    out.write_all(&20u16.to_le_bytes()).unwrap();
    out.write_all(&20u16.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&8u16.to_le_bytes()).unwrap();
    out.write_all(&0u32.to_le_bytes()).unwrap();
    out.write_all(&0u32.to_le_bytes()).unwrap();
    out.write_all(&(comp.len() as u32).to_le_bytes()).unwrap();
    out.write_all(&(payload.len() as u32).to_le_bytes())
        .unwrap();
    out.write_all(&(entry_name.len() as u16).to_le_bytes())
        .unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&0u32.to_le_bytes()).unwrap();
    out.write_all(&local_offset.to_le_bytes()).unwrap();
    out.write_all(entry_name.as_bytes()).unwrap();
    let cd_size = out.position() as u32 - cd_offset;

    out.write_all(b"PK\x05\x06").unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&1u16.to_le_bytes()).unwrap();
    out.write_all(&1u16.to_le_bytes()).unwrap();
    out.write_all(&cd_size.to_le_bytes()).unwrap();
    out.write_all(&cd_offset.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.into_inner()
}

#[test]
fn download_url_allowlist_and_https_enforced() {
    assert!(is_allowed_download_host("api.github.com"));
    for allowed in [
        "https://api.github.com/repos/astral-sh/ruff/releases/latest",
        "https://github.com/rust-lang/rust-analyzer/releases/download/2025-01-01/ra.gz",
        "https://objects.githubusercontent.com/github-production-release-asset/123",
        "https://releases.astral.sh/ruff/0.9.0/ruff.tar.gz",
    ] {
        assert!(validate_download_url(allowed).is_ok(), "{allowed}");
    }
    for rejected in [
        "http://github.com/rust-lang/rust-analyzer/releases/download/ra.gz",
        "file:///C:/evil.exe",
        "https://evil.example.com/ruff.tar.gz",
        "https://github.com.evil.com/ruff.tar.gz",
    ] {
        assert!(
            matches!(
                validate_download_url(rejected),
                Err(LspError::DisallowedUrl { .. })
            ),
            "expected DisallowedUrl for {rejected}"
        );
    }
}

#[test]
fn sha256_mismatch_and_cancellation_leave_no_partial_install() {
    let dir = temp_dir("verify");
    let paths = LspPaths::new(&dir);
    let payload = b"#!/bin/sh\necho ok\n";
    let archive_path = dir.join("raw.bin");
    fs::write(&archive_path, payload).expect("write");

    let bad_spec = LspDownloadSpec {
        server_id: ServerId::Biome,
        url: "https://github.com/biomejs/biome/releases/download/v1/biome".to_owned(),
        binary_name: "biome".to_owned(),
        expected_sha256: "0".repeat(64),
        expected_bytes: Some(payload.len() as u64),
        archive: ArchiveFormat::Raw,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    assert!(matches!(
        verify_and_install_archive(&archive_path, &bad_spec, &paths, &cancel, |_| {}),
        Err(LspError::DigestMismatch { .. })
    ));
    assert!(!paths.managed_binary_path(ServerId::Biome).exists());

    // Pre-cancelled installation cleans up and fails with DownloadCancelled.
    let good_spec = LspDownloadSpec {
        expected_sha256: sha256_hex(payload),
        ..bad_spec
    };
    cancel.store(true, std::sync::atomic::Ordering::Release);
    assert!(matches!(
        verify_and_install_archive(&archive_path, &good_spec, &paths, &cancel, |_| {}),
        Err(LspError::DownloadCancelled)
    ));
    assert!(!paths.temp_dir().join("biome.bin.part").exists());
    assert!(!paths.managed_binary_path(ServerId::Biome).exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn verified_archive_extraction_and_atomic_placement_contracts() {
    let dir = temp_dir("extract");
    let paths = LspPaths::new(&dir);
    let binary_bytes = b"SAGE_LSP_FIXTURE_BINARY_PAYLOAD";
    let cancel = Arc::new(AtomicBool::new(false));

    let gz_bytes = {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(binary_bytes).unwrap();
        gz.finish().unwrap()
    };
    let tar_gz_bytes = build_tar_gz("ruff-x86_64/ruff", binary_bytes);
    let zip_bytes = build_zip("bin/oxlint", binary_bytes);

    for (server_id, bin, format, archive_bytes) in [
        (
            ServerId::RustAnalyzer,
            "rust-analyzer",
            ArchiveFormat::Gz,
            gz_bytes,
        ),
        (ServerId::Ruff, "ruff", ArchiveFormat::TarGz, tar_gz_bytes),
        (ServerId::Oxlint, "oxlint", ArchiveFormat::Zip, zip_bytes),
    ] {
        let archive_path = dir.join(format!("{}.archive", server_id.id()));
        let mut f = File::create(&archive_path).unwrap();
        f.write_all(&archive_bytes).unwrap();

        let spec = LspDownloadSpec {
            server_id,
            url: "https://github.com/org/repo/releases/download/v1/pkg".to_owned(),
            binary_name: bin.to_owned(),
            expected_sha256: sha256_hex(&archive_bytes),
            expected_bytes: Some(archive_bytes.len() as u64),
            archive: format,
        };
        assert!(verify_sha256(&archive_path, spec.expected_bytes, &spec.expected_sha256).is_ok());

        let installed = verify_and_install_archive(&archive_path, &spec, &paths, &cancel, |_| {})
            .expect("install");
        assert_eq!(fs::read(&installed).expect("read installed"), binary_bytes);
        assert!(
            !paths
                .temp_dir()
                .join(format!("{}.bin.part", server_id.id()))
                .exists()
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn github_release_api_json_extracts_digest_and_checksum_asset_urls() {
    let sha = "a".repeat(64);
    let with_digest = format!(
        r#"{{
            "tag_name": "0.11.0",
            "assets": [
                {{
                    "name": "ruff-x86_64-pc-windows-msvc.zip",
                    "browser_download_url": "https://github.com/astral-sh/ruff/releases/download/0.11.0/ruff-x86_64-pc-windows-msvc.zip",
                    "size": 1024,
                    "digest": "sha256:{sha}"
                }}
            ]
        }}"#
    );
    let parsed = parse_github_release_api_json(&with_digest, "ruff-x86_64-pc-windows-msvc.zip")
        .expect("api match with digest");
    assert_eq!(parsed.tag_name.as_deref(), Some("0.11.0"));
    assert_eq!(parsed.digest_sha256.as_deref(), Some(sha.as_str()));
    assert_eq!(parsed.expected_bytes, Some(1024));
    assert_eq!(
        parsed.asset_url,
        "https://github.com/astral-sh/ruff/releases/download/0.11.0/ruff-x86_64-pc-windows-msvc.zip"
    );

    let without_digest = r#"{
        "tag_name": "v1.9.4",
        "assets": [
            {
                "name": "SHA256SUMS",
                "browser_download_url": "https://github.com/biomejs/biome/releases/download/v1.9.4/SHA256SUMS"
            },
            {
                "name": "biome-win32-x64.exe",
                "browser_download_url": "https://github.com/biomejs/biome/releases/download/v1.9.4/biome-win32-x64.exe"
            },
            {
                "name": "biome-win32-x64.exe.sha256",
                "browser_download_url": "https://github.com/biomejs/biome/releases/download/v1.9.4/biome-win32-x64.exe.sha256"
            }
        ]
    }"#;
    let fallback =
        parse_github_release_api_json(without_digest, "biome-win32-x64.exe").expect("api match");
    assert_eq!(fallback.digest_sha256, None);
    assert_eq!(
        fallback.checksum_urls,
        vec![
            "https://github.com/biomejs/biome/releases/download/v1.9.4/biome-win32-x64.exe.sha256",
            "https://github.com/biomejs/biome/releases/download/v1.9.4/SHA256SUMS",
        ]
    );
}

#[test]
fn extraction_caps_reject_oversized_tar_and_gzip_fixtures_and_cancel_aborts() {
    let dir = temp_dir("caps");
    let paths = LspPaths::new(&dir);
    let cancel = Arc::new(AtomicBool::new(false));

    // 1. Tar.gz entry claiming > 256 MiB in header is rejected immediately without inflating.
    let mut tar = Vec::new();
    let mut header = [0u8; 512];
    header[..4].copy_from_slice(b"ruff");
    header[100..108].copy_from_slice(b"0000755\0");
    let huge_octal = format!("{:011o}\0", 256u64 * 1024 * 1024 + 512);
    header[124..136].copy_from_slice(huge_octal.as_bytes());
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[148..156].copy_from_slice(b"        ");
    let csum: u32 = header.iter().map(|&b| b as u32).sum();
    header[148..156].copy_from_slice(format!("{csum:06o}\0 ").as_bytes());
    tar.extend_from_slice(&header);
    tar.extend(std::iter::repeat_n(0u8, 1024));
    let mut tar_gz = GzEncoder::new(Vec::new(), Compression::fast());
    tar_gz.write_all(&tar).unwrap();
    let tar_gz_bytes = tar_gz.finish().unwrap();
    let tar_path = dir.join("bomb.tar.gz");
    fs::write(&tar_path, &tar_gz_bytes).unwrap();
    let tar_spec = LspDownloadSpec {
        server_id: ServerId::Ruff,
        url: "https://github.com/astral-sh/ruff/releases/download/v1/ruff.tar.gz".to_owned(),
        binary_name: "ruff".to_owned(),
        expected_sha256: sha256_hex(&tar_gz_bytes),
        expected_bytes: Some(tar_gz_bytes.len() as u64),
        archive: ArchiveFormat::TarGz,
    };
    assert!(matches!(
        verify_and_install_archive(&tar_path, &tar_spec, &paths, &cancel, |_| {}),
        Err(LspError::DownloadFailed { .. })
    ));
    assert!(!paths.temp_dir().join("ruff.bin.part").exists());

    // 2. Small compressed gzip stream expanding past 256 MiB is rejected during bounded copy.
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    let zero_chunk = vec![0u8; 1024 * 1024];
    for _ in 0..257 {
        gz.write_all(&zero_chunk).unwrap();
    }
    let gz_bytes = gz.finish().unwrap();
    assert!(gz_bytes.len() < 1024 * 1024, "fixture must stay compact");
    let gz_path = dir.join("bomb.gz");
    fs::write(&gz_path, &gz_bytes).unwrap();
    let gz_spec = LspDownloadSpec {
        server_id: ServerId::RustAnalyzer,
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/v1/ra.gz".to_owned(),
        binary_name: "rust-analyzer".to_owned(),
        expected_sha256: sha256_hex(&gz_bytes),
        expected_bytes: Some(gz_bytes.len() as u64),
        archive: ArchiveFormat::Gz,
    };
    assert!(matches!(
        verify_and_install_archive(&gz_path, &gz_spec, &paths, &cancel, |_| {}),
        Err(LspError::DownloadFailed { .. })
    ));
    assert!(!paths.managed_binary_path(ServerId::RustAnalyzer).exists());

    // 3. Pre-cancelled GitHub resolution aborts immediately without network I/O.
    let pre_cancel = Arc::new(AtomicBool::new(true));
    assert!(matches!(
        resolve_latest_github_release(ServerId::Ruff, &pre_cancel),
        Err(LspError::DownloadCancelled)
    ));

    let _ = fs::remove_dir_all(&dir);
}

struct HangingBody(Option<Vec<u8>>);

impl Read for HangingBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let Some(piece) = self.0.take() else {
            std::thread::sleep(Duration::from_secs(20));
            return Ok(0);
        };
        buf[..piece.len()].copy_from_slice(&piece);
        Ok(piece.len())
    }
}

#[test]
fn cancel_ends_a_download_that_hangs() {
    let dir = temp_dir("hang");
    let spec = LspDownloadSpec {
        server_id: ServerId::Biome,
        url: String::new(),
        binary_name: "biome".to_owned(),
        expected_sha256: String::new(),
        expected_bytes: None,
        archive: ArchiveFormat::Raw,
    };
    let (part, cancel) = (dir.join("part"), AtomicBool::new(false));
    let started = Instant::now();
    let mut seen = 0;
    let saved = save_download(
        HangingBody(Some(b"first".to_vec())),
        &spec,
        &part,
        None,
        &cancel,
        &mut |progress| {
            seen = progress.bytes_downloaded;
            cancel.store(true, Ordering::Release);
        },
    );
    assert!(matches!(saved, Err(LspError::DownloadCancelled)));
    assert_eq!(seen, 5);
    assert!(started.elapsed() < Duration::from_secs(5));

    let whole = Cursor::new(vec![7u8; 200_000]);
    let cancel = AtomicBool::new(false);
    save_download(whole, &spec, &part, None, &cancel, &mut |_| {}).unwrap();
    assert_eq!(fs::read(&part).unwrap(), vec![7u8; 200_000]);
    let _ = fs::remove_dir_all(&dir);
}
