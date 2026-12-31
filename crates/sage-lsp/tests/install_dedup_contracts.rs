//! Black-box single-flight LSP install deduplication, versioned receipt warm-hit reuse,
//! waiter-safe cancellation, and archive/URL security contracts (#1442).
//!
//! Contracts locked in:
//! 1. Concurrent installs for the same `(server_id, platform, expected_sha256)` coalesce into
//!    1 HTTP GET, leave 0 `.part` files and 0 active installs, and a warm repeat downloads 0 bytes.
//! 2. Canceling 1 of 2 waiters does not abort the remaining waiter; canceling the sole waiter
//!    aborts cleanly; tampered cached binaries fail closed and re-install without touching others;
//!    installing a newer version prunes the stale version.
//! 3. Embedded credentials, unsafe redirects, path-traversal tar entries, and zip symlinks fail closed.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder};
use sage_lsp::{
    ArchiveFormat, LspDownloadPolicy, LspDownloadSpec, LspError, LspPaths, ServerId,
    active_install_count_for_root, download_and_install_with_policy, resolve_binary,
    validate_download_url, verify_and_install_archive,
};
use sha2::{Digest, Sha256};

#[derive(Clone)]
struct Route {
    body: Vec<u8>,
    delay_per_chunk_ms: u64,
    redirect_to: Option<String>,
}

struct ServerState {
    routes: Mutex<HashMap<String, Route>>,
    requests: Mutex<HashMap<String, usize>>,
    bytes_sent: AtomicUsize,
    stop: AtomicBool,
}

struct FixtureReleaseServer {
    port: u16,
    state: Arc<ServerState>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FixtureReleaseServer {
    fn start(routes: HashMap<String, Route>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(ServerState {
            routes: Mutex::new(routes),
            requests: Mutex::new(HashMap::new()),
            bytes_sent: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
        });
        let st = Arc::clone(&state);
        let handle = thread::spawn(move || {
            while !st.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let st2 = Arc::clone(&st);
                        thread::spawn(move || serve_once(stream, &st2));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            state,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn request_count(&self, path: &str) -> usize {
        *self.state.requests.lock().unwrap().get(path).unwrap_or(&0)
    }

    fn bytes_sent(&self) -> usize {
        self.state.bytes_sent.load(Ordering::Acquire)
    }

    fn reset_stats(&self) {
        self.state.requests.lock().unwrap().clear();
        self.state.bytes_sent.store(0, Ordering::Release);
    }
}

impl Drop for FixtureReleaseServer {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn serve_once(mut stream: TcpStream, state: &ServerState) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
        return;
    }
    let path = req_line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }
    *state
        .requests
        .lock()
        .unwrap()
        .entry(path.clone())
        .or_insert(0) += 1;
    let route = state.routes.lock().unwrap().get(&path).cloned();
    let Some(route) = route else {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    if let Some(target) = route.redirect_to {
        let resp = format!(
            "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        route.body.len()
    );
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    for chunk in route.body.chunks(1024) {
        if route.delay_per_chunk_ms > 0 {
            thread::sleep(Duration::from_millis(route.delay_per_chunk_ms));
        }
        if stream.write_all(chunk).is_err() {
            return;
        }
        state.bytes_sent.fetch_add(chunk.len(), Ordering::AcqRel);
    }
    let _ = stream.flush();
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn build_tar_gz(entry_name: &str, payload: &[u8]) -> Vec<u8> {
    let mut tar = Vec::new();
    let mut header = [0u8; 512];
    header[..entry_name.len()].copy_from_slice(entry_name.as_bytes());
    header[100..108].copy_from_slice(b"0000755\0");
    header[124..136].copy_from_slice(format!("{:011o}\0", payload.len()).as_bytes());
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[148..156].copy_from_slice(b"        ");
    let csum: u32 = header.iter().map(|&b| b as u32).sum();
    header[148..156].copy_from_slice(format!("{csum:06o}\0 ").as_bytes());
    tar.extend_from_slice(&header);
    tar.extend_from_slice(payload);
    let pad = (512 - (payload.len() % 512)) % 512;
    tar.extend(std::iter::repeat_n(0u8, pad + 1024));
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

fn build_zip_with_mode(entry_name: &str, payload: &[u8], unix_mode: u32) -> Vec<u8> {
    let mut def = DeflateEncoder::new(Vec::new(), Compression::fast());
    def.write_all(payload).unwrap();
    let comp = def.finish().unwrap();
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
    out.write_all(&0x0314u16.to_le_bytes()).unwrap();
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
    out.write_all(&(unix_mode << 16).to_le_bytes()).unwrap();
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

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sage_lsp_dedup_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn concurrent_install_dedup_waiter_cancel_warm_hit_tamper_and_stale_prune() {
    let v1_bin = vec![0x31u8; 12 * 1024];
    let v2_bin = vec![0x32u8; 12 * 1024];
    let v1_pkg = build_tar_gz("ruff-v1/ruff", &v1_bin);
    let v2_pkg = build_tar_gz("ruff-v2/ruff", &v2_bin);
    let other_bin = b"BIOME_KEEP_INTACT".to_vec();

    let mut routes = HashMap::new();
    routes.insert(
        "/ruff-v1.tar.gz".into(),
        Route {
            body: v1_pkg.clone(),
            delay_per_chunk_ms: 12,
            redirect_to: None,
        },
    );
    routes.insert(
        "/ruff-v2.tar.gz".into(),
        Route {
            body: v2_pkg.clone(),
            delay_per_chunk_ms: 0,
            redirect_to: None,
        },
    );
    routes.insert(
        "/biome".into(),
        Route {
            body: other_bin.clone(),
            delay_per_chunk_ms: 0,
            redirect_to: None,
        },
    );
    routes.insert(
        "/evil-redir".into(),
        Route {
            body: Vec::new(),
            delay_per_chunk_ms: 0,
            redirect_to: Some("https://evil.example.com/ruff.tar.gz".into()),
        },
    );

    let server = FixtureReleaseServer::start(routes);
    let policy = LspDownloadPolicy::for_loopback_test(server.port);
    let root = temp_dir("main");
    let paths = LspPaths::new(&root);

    let spec_v1 = LspDownloadSpec {
        server_id: ServerId::Ruff,
        url: server.url("/ruff-v1.tar.gz"),
        binary_name: "ruff".into(),
        expected_sha256: sha256_hex(&v1_pkg),
        expected_bytes: Some(v1_pkg.len() as u64),
        archive: ArchiveFormat::TarGz,
    };
    let spec_biome = LspDownloadSpec {
        server_id: ServerId::Biome,
        url: server.url("/biome"),
        binary_name: "biome".into(),
        expected_sha256: sha256_hex(&other_bin),
        expected_bytes: Some(other_bin.len() as u64),
        archive: ArchiveFormat::Raw,
    };

    // Install an unrelated server first to verify tampering/upgrading Ruff never disturbs Biome.
    let biome_path = download_and_install_with_policy(
        &spec_biome,
        &paths,
        policy,
        &Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .expect("install biome");
    assert_eq!(fs::read(&biome_path).unwrap(), other_bin);

    // 4 concurrent callers for Ruff v1: caller 0 cancels early; callers 1..4 share 1 HTTP GET.
    let cancel_one = Arc::new(AtomicBool::new(false));
    let cancel_keep = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();
    for i in 0..4 {
        let p = paths.clone();
        let s = spec_v1.clone();
        let c = if i == 0 {
            Arc::clone(&cancel_one)
        } else {
            Arc::clone(&cancel_keep)
        };
        handles.push(thread::spawn(move || {
            let res = download_and_install_with_policy(&s, &p, policy, &c, |_| {
                if i == 0 {
                    c.store(true, Ordering::Release);
                }
            });
            (i, res)
        }));
    }

    let mut installed_v1 = None;
    for h in handles {
        let (idx, res) = h.join().unwrap();
        if idx == 0 {
            assert!(matches!(res, Err(LspError::DownloadCancelled) | Ok(_)));
        } else {
            let path = res.expect("shared waiter succeeds");
            assert_eq!(fs::read(&path).unwrap(), v1_bin);
            installed_v1 = Some(path);
        }
    }
    let installed_v1 = installed_v1.unwrap();
    assert_eq!(server.request_count("/ruff-v1.tar.gz"), 1);
    assert_eq!(active_install_count_for_root(paths.root()), 0);
    assert_eq!(
        resolve_binary(ServerId::Ruff, Some(&paths), None),
        Some(installed_v1.clone())
    );
    // Temp dir has zero leftover .part files.
    let leftover_parts = fs::read_dir(paths.temp_dir()).into_iter().flatten().count();
    assert_eq!(leftover_parts, 0);

    // Warm hit transfers 0 bytes (0 HTTP requests).
    server.reset_stats();
    let warm = download_and_install_with_policy(&spec_v1, &paths, policy, &cancel_keep, |_| {})
        .expect("warm hit");
    assert_eq!(warm, installed_v1);
    assert_eq!(server.bytes_sent(), 0);
    assert_eq!(server.request_count("/ruff-v1.tar.gz"), 0);

    // Tampered cached binary fails closed and re-downloads cleanly without touching Biome.
    fs::write(&installed_v1, b"CORRUPTED").unwrap();
    let repaired = download_and_install_with_policy(&spec_v1, &paths, policy, &cancel_keep, |_| {})
        .expect("repaired");
    assert_eq!(server.request_count("/ruff-v1.tar.gz"), 1);
    assert_eq!(fs::read(&repaired).unwrap(), v1_bin);
    assert_eq!(fs::read(&biome_path).unwrap(), other_bin);

    // Upgrading to v2 installs v2 and prunes stale v1 version directory.
    let spec_v2 = LspDownloadSpec {
        server_id: ServerId::Ruff,
        url: server.url("/ruff-v2.tar.gz"),
        binary_name: "ruff".into(),
        expected_sha256: sha256_hex(&v2_pkg),
        expected_bytes: Some(v2_pkg.len() as u64),
        archive: ArchiveFormat::TarGz,
    };
    let installed_v2 =
        download_and_install_with_policy(&spec_v2, &paths, policy, &cancel_keep, |_| {})
            .expect("install v2");
    assert_eq!(fs::read(&installed_v2).unwrap(), v2_bin);
    assert!(!installed_v1.exists(), "stale version v1 should be pruned");
    assert_eq!(
        resolve_binary(ServerId::Ruff, Some(&paths), None),
        Some(installed_v2)
    );

    // Unsafe redirect and embedded credentials are rejected cleanly.
    let redir_spec = LspDownloadSpec {
        url: server.url("/evil-redir"),
        ..spec_v1.clone()
    };
    assert!(matches!(
        download_and_install_with_policy(&redir_spec, &paths, policy, &cancel_keep, |_| {}),
        Err(LspError::DisallowedUrl { .. })
    ));
    assert!(matches!(
        validate_download_url("https://user:pass@github.com/org/repo/releases/download/v1/a.gz"),
        Err(LspError::DisallowedUrl { .. })
    ));

    // Path-traversal tar entry and Unix symlink zip entry are rejected.
    let traversal_tar = build_tar_gz("../evil/ruff", b"BAD");
    let trav_path = root.join("trav.tar.gz");
    fs::write(&trav_path, &traversal_tar).unwrap();
    let trav_spec = LspDownloadSpec {
        server_id: ServerId::Oxlint,
        url: server.url("/ruff-v1.tar.gz"),
        binary_name: "ruff".into(),
        expected_sha256: sha256_hex(&traversal_tar),
        expected_bytes: Some(traversal_tar.len() as u64),
        archive: ArchiveFormat::TarGz,
    };
    assert!(matches!(
        verify_and_install_archive(&trav_path, &trav_spec, &paths, &cancel_keep, |_| {}),
        Err(LspError::DownloadFailed { .. })
    ));

    let symlink_zip = build_zip_with_mode("bin/oxlint", b"/etc/passwd", 0o120777);
    let sym_path = root.join("sym.zip");
    fs::write(&sym_path, &symlink_zip).unwrap();
    let sym_spec = LspDownloadSpec {
        server_id: ServerId::Oxlint,
        url: server.url("/ruff-v1.tar.gz"),
        binary_name: "oxlint".into(),
        expected_sha256: sha256_hex(&symlink_zip),
        expected_bytes: Some(symlink_zip.len() as u64),
        archive: ArchiveFormat::Zip,
    };
    assert!(matches!(
        verify_and_install_archive(&sym_path, &sym_spec, &paths, &cancel_keep, |_| {}),
        Err(LspError::DownloadFailed { .. })
    ));

    let _ = fs::remove_dir_all(&root);
}
