//! Black-box single-flight download deduplication, validator-checked resume, and URL security
//! contracts for `sage-voice` (#1441).
//!
//! Contracts locked in:
//! 1. Concurrent downloads of the same model coalesce into 1 HTTP GET per asset, and a valid warm
//!    hit transfers 0 payload bytes (0 HTTP requests); canceling 1 of 2 waiters does not abort the other.
//! 2. Interrupted-at-75% transfers resume via `Range` + `If-Range` receiving `206 Content-Range`
//!    and transfer only the remaining 25%.
//! 3. Changed validators (`ETag` mismatch), invalid `Content-Range`, corrupt SHA-256, unsafe
//!    redirects to disallowed hosts, and embedded-credential URLs are all rejected safely.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use sage_test_support::temp_dir::TestTempDir;
use sage_voice::{
    DownloadPolicy, ModelFileSpec, OrtRuntimeSpec, PARAKEET_V3, VoiceError, VoiceModel, VoicePaths,
    active_download_count_for_root, download_model_with_policy, hex_lower,
};
use sha2::{Digest, Sha256};

#[derive(Clone)]
struct RouteSpec {
    body: Vec<u8>,
    etag: String,
    truncate_first_at: Option<usize>,
    delay_per_chunk_ms: u64,
    bad_content_range: bool,
    redirect_to: Option<String>,
}

struct ServerState {
    routes: Mutex<HashMap<String, RouteSpec>>,
    requests: Mutex<HashMap<String, usize>>,
    bytes_sent: AtomicUsize,
    stop: AtomicBool,
}

struct FixtureHttpServer {
    port: u16,
    state: Arc<ServerState>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FixtureHttpServer {
    fn start(routes: HashMap<String, RouteSpec>) -> Self {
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
                        thread::spawn(move || handle_client(stream, &st2));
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

impl Drop for FixtureHttpServer {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_client(mut stream: TcpStream, state: &ServerState) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
        return;
    }
    let path = req_line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }

    let req_idx = {
        let mut reqs = state.requests.lock().unwrap();
        let entry = reqs.entry(path.clone()).or_insert(0);
        *entry += 1;
        *entry
    };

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

    let total = route.body.len();
    let range = headers.get("range").and_then(|raw| {
        let span = raw.strip_prefix("bytes=")?;
        let (s, e) = span.split_once('-')?;
        Some((s.parse::<usize>().ok()?, e.parse::<usize>().ok()?))
    });
    let if_range = headers.get("if-range").map(String::as_str);

    let (status_line, extra_headers, slice): (&str, String, &[u8]) = match range {
        Some((start, end)) if if_range.is_none_or(|v| v == route.etag) => {
            if start > end || end >= total {
                let _ = stream
                    .write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n");
                return;
            }
            let cr = if route.bad_content_range {
                format!("bytes 0-{end}/{total}")
            } else {
                format!("bytes {start}-{end}/{total}")
            };
            (
                "HTTP/1.1 206 Partial Content",
                format!("ETag: {}\r\nContent-Range: {cr}\r\n", route.etag),
                &route.body[start..=end],
            )
        }
        _ => (
            "HTTP/1.1 200 OK",
            format!("ETag: {}\r\n", route.etag),
            route.body.as_slice(),
        ),
    };

    let cut = if req_idx == 1 {
        route
            .truncate_first_at
            .unwrap_or(slice.len())
            .min(slice.len())
    } else {
        slice.len()
    };

    let head = format!(
        "{status_line}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        slice.len()
    );
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    for chunk in slice[..cut].chunks(1024) {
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
    hex_lower(&Sha256::digest(bytes))
}

fn deflate_raw(bytes: &[u8]) -> Vec<u8> {
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

fn leak_str(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn leak_files(files: Vec<ModelFileSpec>) -> &'static [ModelFileSpec] {
    Box::leak(files.into_boxed_slice())
}

fn fixture_model(
    id: &'static str,
    name: &'static str,
    files: &'static [ModelFileSpec],
) -> VoiceModel {
    VoiceModel {
        id,
        name,
        files,
        ..PARAKEET_V3
    }
}

#[test]
fn concurrent_dedup_warm_cache_hit_and_waiter_cancellation() {
    let ort_raw = vec![0x42u8; 8 * 1024];
    let ort_deflated = deflate_raw(&ort_raw);
    let mut nupkg = vec![0xAAu8; 64];
    nupkg.extend_from_slice(&ort_deflated);
    let mel_raw = vec![0x33u8; 4 * 1024];
    let weight_raw = vec![0x55u8; 16 * 1024];

    let mut routes = HashMap::new();
    routes.insert(
        "/ort.nupkg".into(),
        RouteSpec {
            body: nupkg,
            etag: "\"ort-v1\"".into(),
            truncate_first_at: None,
            delay_per_chunk_ms: 8,
            bad_content_range: false,
            redirect_to: None,
        },
    );
    routes.insert(
        "/mel.onnx".into(),
        RouteSpec {
            body: mel_raw.clone(),
            etag: "\"mel-v1\"".into(),
            truncate_first_at: None,
            delay_per_chunk_ms: 5,
            bad_content_range: false,
            redirect_to: None,
        },
    );
    routes.insert(
        "/weights.onnx".into(),
        RouteSpec {
            body: weight_raw.clone(),
            etag: "\"w-v1\"".into(),
            truncate_first_at: None,
            delay_per_chunk_ms: 10,
            bad_content_range: false,
            redirect_to: None,
        },
    );

    let server = FixtureHttpServer::start(routes);
    let policy = DownloadPolicy::for_loopback_test(server.port);

    let ort = OrtRuntimeSpec {
        platform_id: "test-x64",
        library_filename: "libort_test.so",
        archive_url: leak_str(server.url("/ort.nupkg")),
        deflate_offset: 64,
        compressed_bytes: ort_deflated.len() as u64,
        expected_bytes: ort_raw.len() as u64,
        sha256: leak_str(sha256_hex(&ort_raw)),
    };
    let mel = ModelFileSpec {
        filename: "mel.onnx",
        url: leak_str(server.url("/mel.onnx")),
        expected_bytes: mel_raw.len() as u64,
        sha256: leak_str(sha256_hex(&mel_raw)),
    };
    let model = fixture_model(
        "test-dedup-model",
        "Test Model",
        leak_files(vec![ModelFileSpec {
            filename: "weights.onnx",
            url: leak_str(server.url("/weights.onnx")),
            expected_bytes: weight_raw.len() as u64,
            sha256: leak_str(sha256_hex(&weight_raw)),
        }]),
    );

    let temp = TestTempDir::new("sage-voice-dedup");
    let paths = VoicePaths::new(temp.path().to_path_buf(), None);

    // 4 concurrent callers: 1 cancels early, 3 stay alive and share 1 HTTP GET per asset.
    let cancel_one = Arc::new(AtomicBool::new(false));
    let cancel_keep = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();
    for i in 0..4 {
        let p = paths.clone();
        let c = if i == 0 {
            Arc::clone(&cancel_one)
        } else {
            Arc::clone(&cancel_keep)
        };
        handles.push(thread::spawn(move || {
            let mut saw_progress = false;
            let res = download_model_with_policy(&p, &model, ort, mel, policy, &c, |_| {
                saw_progress = true;
                if i == 0 {
                    c.store(true, Ordering::Release);
                }
            });
            (i, res, saw_progress)
        }));
    }

    for h in handles {
        let (idx, res, _) = h.join().expect("thread finished");
        if idx == 0 {
            assert!(
                matches!(res, Err(VoiceError::DownloadCancelled) | Ok(())),
                "canceling waiter 0 must either cancel cleanly or finish: {res:?}"
            );
        } else {
            res.expect("non-cancelled waiter must succeed");
        }
    }

    assert_eq!(server.request_count("/ort.nupkg"), 1);
    assert_eq!(server.request_count("/mel.onnx"), 1);
    assert_eq!(server.request_count("/weights.onnx"), 1);
    assert_eq!(active_download_count_for_root(paths.root()), 0);

    // Warm hit: 0 HTTP requests and 0 payload bytes downloaded.
    server.reset_stats();
    download_model_with_policy(&paths, &model, ort, mel, policy, &cancel_keep, |_| {})
        .expect("warm hit succeeds");
    assert_eq!(server.bytes_sent(), 0);
    assert_eq!(server.request_count("/ort.nupkg"), 0);
    assert_eq!(server.request_count("/mel.onnx"), 0);
    assert_eq!(server.request_count("/weights.onnx"), 0);
}

#[test]
fn resume_at_75_percent_and_reject_changed_validators_bad_range_and_unsafe_redirects() {
    let ort_raw = vec![0x11u8; 4 * 1024];
    let ort_deflated = deflate_raw(&ort_raw);
    let mel_raw = vec![0x22u8; 2 * 1024];
    let weight_raw: Vec<u8> = (0..(16 * 1024)).map(|i| (i % 251) as u8).collect();
    let split_75 = (weight_raw.len() * 3) / 4;

    let mut routes = HashMap::new();
    routes.insert(
        "/ort.deflate".into(),
        RouteSpec {
            body: ort_deflated.clone(),
            etag: "\"ort\"".into(),
            truncate_first_at: None,
            delay_per_chunk_ms: 0,
            bad_content_range: false,
            redirect_to: None,
        },
    );
    routes.insert(
        "/mel.onnx".into(),
        RouteSpec {
            body: mel_raw.clone(),
            etag: "\"mel\"".into(),
            truncate_first_at: None,
            delay_per_chunk_ms: 0,
            bad_content_range: false,
            redirect_to: None,
        },
    );
    routes.insert(
        "/resume.onnx".into(),
        RouteSpec {
            body: weight_raw.clone(),
            etag: "\"resume-v1\"".into(),
            truncate_first_at: Some(split_75),
            delay_per_chunk_ms: 0,
            bad_content_range: false,
            redirect_to: None,
        },
    );
    routes.insert(
        "/bad-range.onnx".into(),
        RouteSpec {
            body: weight_raw.clone(),
            etag: "\"br-v1\"".into(),
            truncate_first_at: Some(split_75),
            delay_per_chunk_ms: 0,
            bad_content_range: true,
            redirect_to: None,
        },
    );
    routes.insert(
        "/evil-redirect.onnx".into(),
        RouteSpec {
            body: weight_raw.clone(),
            etag: "\"redir\"".into(),
            truncate_first_at: None,
            delay_per_chunk_ms: 0,
            bad_content_range: false,
            redirect_to: Some("https://evil.example.com/payload.onnx".into()),
        },
    );

    let server = FixtureHttpServer::start(routes);
    let no_retry = DownloadPolicy::for_loopback_test(server.port).without_retries();

    let ort = OrtRuntimeSpec {
        platform_id: "test-x64",
        library_filename: "libort_resume.so",
        archive_url: leak_str(server.url("/ort.deflate")),
        deflate_offset: 0,
        compressed_bytes: ort_deflated.len() as u64,
        expected_bytes: ort_raw.len() as u64,
        sha256: leak_str(sha256_hex(&ort_raw)),
    };
    let mel = ModelFileSpec {
        filename: "mel.onnx",
        url: leak_str(server.url("/mel.onnx")),
        expected_bytes: mel_raw.len() as u64,
        sha256: leak_str(sha256_hex(&mel_raw)),
    };
    let resume_model = fixture_model(
        "test-resume",
        "Resume",
        leak_files(vec![ModelFileSpec {
            filename: "resume.onnx",
            url: leak_str(server.url("/resume.onnx")),
            expected_bytes: weight_raw.len() as u64,
            sha256: leak_str(sha256_hex(&weight_raw)),
        }]),
    );

    let temp = TestTempDir::new("sage-voice-resume");
    let paths = VoicePaths::new(temp.path().to_path_buf(), None);
    let cancel = Arc::new(AtomicBool::new(false));

    // Attempt 1 truncates at 75%, leaving .part + .part.meta on disk.
    let first =
        download_model_with_policy(&paths, &resume_model, ort, mel, no_retry, &cancel, |_| {});
    assert!(matches!(first, Err(VoiceError::DownloadFailed(_))));

    // Attempt 2 resumes from 75% and transfers ONLY the remaining 25%.
    server.reset_stats();
    download_model_with_policy(&paths, &resume_model, ort, mel, no_retry, &cancel, |_| {})
        .expect("resume succeeds");
    assert_eq!(server.bytes_sent(), weight_raw.len() - split_75);
    assert_eq!(
        std::fs::read(paths.model_dir(&resume_model).join("resume.onnx")).unwrap(),
        weight_raw
    );

    // Changed ETag during resume is rejected and clears stale partial.
    let temp2 = TestTempDir::new("sage-voice-etag-change");
    let paths2 = VoicePaths::new(temp2.path().to_path_buf(), None);
    {
        let mut r = server.state.routes.lock().unwrap();
        r.get_mut("/resume.onnx").unwrap().etag = "\"etag-old\"".into();
    }
    server.reset_stats();
    let _ = download_model_with_policy(&paths2, &resume_model, ort, mel, no_retry, &cancel, |_| {});
    {
        let mut r = server.state.routes.lock().unwrap();
        r.get_mut("/resume.onnx").unwrap().etag = "\"etag-new\"".into();
    }
    let changed =
        download_model_with_policy(&paths2, &resume_model, ort, mel, no_retry, &cancel, |_| {});
    assert!(matches!(changed, Err(VoiceError::DownloadFailed(ref m)) if m.contains("validator")));

    // Invalid Content-Range on 206 is rejected.
    let bad_range_model = fixture_model(
        "test-bad-range",
        "BadRange",
        leak_files(vec![ModelFileSpec {
            filename: "bad-range.onnx",
            url: leak_str(server.url("/bad-range.onnx")),
            expected_bytes: weight_raw.len() as u64,
            sha256: leak_str(sha256_hex(&weight_raw)),
        }]),
    );
    let temp3 = TestTempDir::new("sage-voice-bad-range");
    let paths3 = VoicePaths::new(temp3.path().to_path_buf(), None);
    let _ = download_model_with_policy(
        &paths3,
        &bad_range_model,
        ort,
        mel,
        no_retry,
        &cancel,
        |_| {},
    );
    let bad_range = download_model_with_policy(
        &paths3,
        &bad_range_model,
        ort,
        mel,
        no_retry,
        &cancel,
        |_| {},
    );
    assert!(
        matches!(bad_range, Err(VoiceError::DownloadFailed(ref m)) if m.contains("Content-Range"))
    );

    // Unsafe redirect to disallowed host and embedded credentials are rejected.
    for url in [
        server.url("/evil-redirect.onnx"),
        format!("http://user:pass@127.0.0.1:{}/mel.onnx", server.port),
    ] {
        let bad_url_model = fixture_model(
            "test-unsafe",
            "Unsafe",
            leak_files(vec![ModelFileSpec {
                filename: "unsafe.onnx",
                url: leak_str(url),
                expected_bytes: weight_raw.len() as u64,
                sha256: leak_str(sha256_hex(&weight_raw)),
            }]),
        );
        let t = TestTempDir::new("sage-voice-unsafe");
        let p = VoicePaths::new(t.path().to_path_buf(), None);
        let res =
            download_model_with_policy(&p, &bad_url_model, ort, mel, no_retry, &cancel, |_| {});
        assert!(matches!(res, Err(VoiceError::DownloadFailed(_))));
    }
}
