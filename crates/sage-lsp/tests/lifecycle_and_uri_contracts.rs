use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lsp_types::{
    Diagnostic, DiagnosticSeverity, FileChangeType, Position, Range, TextDocumentSyncKind,
};
use sage_lsp::catalog::{archive_format_for_url, curated_release_asset_for};
use sage_lsp::download::parse_sha256_for_asset;
use sage_lsp::transport::{MAX_FRAME_BYTES, read_lsp_frame, write_lsp_frame};
use sage_lsp::{
    ArchiveFormat::*,
    CancelHandle, DiagnosticSource, DocumentChange, DocumentChangeBatch, IncrementalEdit,
    LspActivationMode as Mode,
    LspError::{self, *},
    LspEvent, LspManager, LspManagerConfig, MAX_LIVE_LSP_SERVERS, ServerId as Srv, ServerOverride,
    canonical_uri_str_key, path_to_uri, uri_to_path,
};
#[cfg(windows)]
use sage_lsp::{path_to_uri_in_roots, uri_to_path_in_roots};
use serde_json::Value;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

const RA: Srv = Srv::RustAnalyzer;
type HvRes = Result<Option<lsp_types::Hover>, LspError>;
fn report(s: &str) {
    let mut o = std::io::stdout();
    let _ = (writeln!(o, "{s}"), o.flush());
}
fn ov() -> ServerOverride {
    let program = std::env::current_exe().unwrap();
    ServerOverride {
        program,
        args: vec!["--fixture-lsp".into()],
        init_options: None,
    }
}
fn jstr(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).unwrap()
}

struct Ctx(LspManager, PathBuf);
impl Ctx {
    fn new(tag: &str, ttl: Option<u64>) -> Self {
        let mut cfg = LspManagerConfig::default();
        if let Some(d) = ttl.map(Duration::from_millis) {
            (cfg.editor_leave_sleep_ttl, cfg.last_tab_idle_ttl) = (d, d);
        }
        cfg.overrides.insert(RA, ov());
        let ns = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("sl_{tag}_{}_{ns}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Cargo.toml"), "").unwrap();
        Self(LspManager::new(cfg), d)
    }
    fn file(&self, rel: &str, s: &str) -> PathBuf {
        let p = self.1.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, s).unwrap();
        p
    }
    async fn ens(&self, ws: &Path, m: Mode, u: bool) -> Result<sage_lsp::ServerKey, LspError> {
        self.0.ensure_server(ws, RA, m, u).await
    }
    async fn open(&self, ws: &Path, f: &Path, m: Mode, u: bool) {
        let r = self
            .0
            .open_document(ws, RA, m, u, f, "rust", "fn main() {}\n".into());
        r.await.unwrap();
    }
    async fn hv(&self, f: &Path, l: u32, c: Option<&CancelHandle>) -> HvRes {
        let p = Position::new(l, 2 * u32::from(l == 0));
        self.0.hover(&self.1, RA, f, p, c).await
    }
    async fn pid0(&self) -> u32 {
        self.0.live_servers().await[0].pid.expect("pid")
    }
    async fn trig(&self, f: &Path) -> lsp_types::Uri {
        let ch = DocumentChange {
            range: Some(Range::default()),
            text: "DIAG_TRIGGER ".into(),
            full_text: None,
        };
        self.0.change_document(&self.1, RA, f, ch).await.unwrap();
        let (uri, dl) = (
            path_to_uri(f).unwrap(),
            Instant::now() + Duration::from_secs(5),
        );
        while self
            .0
            .diagnostics()
            .file_diagnostics(&self.1, &uri)
            .is_empty()
        {
            assert!(Instant::now() < dl, "timed out");
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        uri
    }
    async fn finish(self) {
        self.0.shutdown_all().await;
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn main() {
    if std::env::args().any(|a| a == "--fixture-lsp") {
        run_fixture_lsp_server();
        return;
    }
    if std::env::args().any(|a| a == "--stand-in") {
        let _ = writeln!(std::io::stderr(), "error: the component is missing");
        std::process::exit(1);
    }
    if std::env::var_os("RUSTUP_TOOLCHAIN").is_some() {
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        let status = again.env_remove("RUSTUP_TOOLCHAIN").status().unwrap();
        std::process::exit(status.code().unwrap_or(1));
    }
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(async {
        let mut n = 0usize;
        macro_rules! run { ($($f:ident),+ $(,)?) => { $( $f().await; report(concat!("test ", stringify!($f), " ... ok")); n += 1; )+ }; }
        run!(
            contract_lifecycle_hover_definition_cancel_and_bounds, contract_lru_eviction_and_drop_reaps_children,
            contract_idle_ttl_and_editor_leave_shutdown, contract_windows_drive_uri_normalization,
            contract_live_server_overrides_and_download_resolution, contract_crash_mid_request_clears_diags_and_allows_restart,
            contract_transport_frame_caps_and_uri_security, contract_stop_restart_race_and_hung_channel_reap,
            contract_project_code_needs_permission, contract_failed_start_tells_the_reason,
            contract_server_learns_of_files_on_disk_and_of_a_second_open,
            contract_concurrent_spawn_dedup_incremental_edits_and_save_options,
        );
        report(&format!("\ntest result: ok. {n} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"));
    });
}

async fn contract_lifecycle_hover_definition_cancel_and_bounds() {
    let c = Ctx::new("lifecycle", None);
    let (ws, f, on) = (
        &c.1,
        c.file("src/main.rs", "fn main() {}\n"),
        Mode::OnDemand,
    );
    assert!(matches!(
        LspManager::admit_document(&"a".repeat(2 * 1024 * 1024 + 1)),
        Err(FileTooLarge { .. })
    ));
    assert!(matches!(
        LspManager::admit_document(&"x".repeat(10_001)),
        Err(LineTooLong { .. })
    ));
    assert!(matches!(
        c.ens(ws, on, false).await,
        Err(ActivationRequired { .. })
    ));

    c.open(ws, &f, on, true).await;
    c.open(ws, &f, on, true).await;
    let uri = c.trig(&f).await;
    let ds = c.0.diagnostics();
    let mut d = Diagnostic::new_simple(Range::default(), "lint-diag".into());
    d.severity = Some(DiagnosticSeverity::WARNING);
    ds.replace_file_diagnostics(ws, &uri, DiagnosticSource::Lint(RA), vec![d]);
    assert_eq!(
        ds.file_diagnostics(ws, &uri)[0].diagnostic.message,
        "fixture-diag"
    );

    assert!(jstr(&c.hv(&f, 0, None).await.unwrap().unwrap()).contains("snippet:false"));
    let def = c.0.definition(ws, RA, &f, Position::new(0, 2), None).await;
    assert!(jstr(&def.unwrap().unwrap()).contains("main.rs"));

    let cancel = CancelHandle::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        c2.cancel();
    });
    assert!(matches!(c.hv(&f, 99, Some(&cancel)).await, Err(Cancelled)));

    let pid = c.pid0().await;
    assert!(is_pid_alive(pid) && c.0.server_rss_bytes(ws, RA).await.is_some());
    for exp in [1, 0] {
        c.0.close_document(ws, RA, &f).await.unwrap();
        assert_eq!(c.0.live_servers().await[0].open_documents, exp);
    }
    c.0.stop_server(ws, RA).await.unwrap();
    assert!(ds.file_diagnostics(ws, &uri).is_empty());
    wait_pid_dead(pid);
    c.finish().await;
}

async fn contract_lru_eviction_and_drop_reaps_children() {
    let c = Ctx::new("lru", None);
    let mut pids = Vec::new();
    for i in 0..=MAX_LIVE_LSP_SERVERS {
        let ws = c.1.join(format!("ws_{i}"));
        std::fs::create_dir_all(&ws).unwrap();
        c.ens(&ws, Mode::Auto, false).await.unwrap();
        for s in c.0.live_servers().await {
            if s.key.workspace_root == ws {
                pids.extend(s.pid);
            }
        }
    }
    assert_eq!(c.0.live_server_count().await, MAX_LIVE_LSP_SERVERS);
    wait_pid_dead(pids[0]);
    let dir = c.1;
    drop(c.0);
    for &pid in &pids[1..] {
        wait_pid_dead(pid);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

async fn contract_idle_ttl_and_editor_leave_shutdown() {
    let c = Ctx::new("ttl", Some(60));
    let (ws1, f1) = (c.1.join("ws1"), c.file("ws1/a.rs", "fn a() {}\n"));
    c.open(&ws1, &f1, Mode::Auto, false).await;
    let pid1 = c.pid0().await;
    c.0.close_document(&ws1, RA, &f1).await.unwrap();
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(
        (c.0.reap_idle_servers().await, c.0.live_server_count().await),
        (1, 0)
    );
    wait_pid_dead(pid1);

    let (ws2, f2) = (c.1.join("ws2"), c.file("ws2/a.rs", "fn a() {}\n"));
    c.open(&ws1, &f1, Mode::Auto, false).await;
    c.open(&ws2, &f2, Mode::Auto, false).await;
    for shown in [&ws1, &ws2, &ws1, &ws2] {
        c.0.set_shown_workspaces(std::slice::from_ref(shown));
        assert_eq!(c.0.reap_idle_servers().await, 0);
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(c.0.reap_idle_servers().await, 1);
    assert_eq!(c.0.live_servers().await[0].key.workspace_root, ws2);
    c.0.stop_server(&ws2, RA).await.unwrap();

    c.0.set_shown_workspaces(std::slice::from_ref(&ws1));
    c.open(&ws1, &f1, Mode::Auto, false).await;
    assert_eq!(c.0.reap_idle_servers_with_pressure(true).await, 0);
    let pid2 = c.pid0().await;
    c.0.set_editor_active(false);
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(c.0.reap_idle_servers_with_pressure(true).await, 1);
    wait_pid_dead(pid2);
    c.finish().await;
}

async fn contract_windows_drive_uri_normalization() {
    let raw = [
        "file:///C:/repo/src/lib.rs",
        "file:///c:/repo/src/lib.rs",
        "file:///C%3A/repo/src/lib.rs",
        "file://localhost/C:/repo/src/lib.rs",
    ];
    let keys: HashSet<String> = raw.iter().map(|r| canonical_uri_str_key(r)).collect();
    assert!(keys.len() == 1 && keys.contains("file:///c:/repo/src/lib.rs"));

    #[cfg(windows)]
    {
        let plain = PathBuf::from(r"C:\repo\src\lib.rs");
        let u1 = path_to_uri(&plain).unwrap();
        let u2 = path_to_uri(&PathBuf::from(r"\\?\C:\repo\src\lib.rs")).unwrap();
        assert_eq!(u1.as_str(), "file:///c:/repo/src/lib.rs");
        assert_eq!((&u1, uri_to_path(&u1).unwrap()), (&u2, plain.clone()));
        let store = sage_lsp::DiagnosticsStore::new();
        let up = "file:///C:/repo/src/lib.rs".parse().unwrap();
        let lo = "file:///c:/repo/src/lib.rs".parse().unwrap();
        let mut d = Diagnostic::new_simple(Range::default(), "dup-check".into());
        d.severity = Some(DiagnosticSeverity::ERROR);
        store.replace_file_diagnostics(&plain, &up, DiagnosticSource::Lsp(RA), vec![d]);
        assert_eq!(store.file_diagnostics(&plain, &lo).len(), 1);
    }
    #[cfg(not(windows))]
    {
        let p = PathBuf::from("/tmp/sage_lsp_uri_test.rs");
        assert_eq!(uri_to_path(&path_to_uri(&p).unwrap()).unwrap(), p);
    }
}

async fn contract_live_server_overrides_and_download_resolution() {
    let mut c = Ctx::new("live_overrides", None);
    c.0 = LspManager::new(LspManagerConfig::default());
    let p = c.1.join("missing-ra");
    let miss = ServerOverride {
        program: p,
        args: vec![],
        init_options: None,
    };

    c.0.set_server_override(RA, None, false);
    let r = c.ens(&c.1, Mode::OnDemand, true).await;
    assert!(matches!(r, Err(ServerDisabled { .. })));
    c.0.set_server_override(RA, Some(miss), true);
    assert!(c.ens(&c.1, Mode::OnDemand, true).await.is_err());
    c.0.set_server_override(RA, Some(ov()), true);
    c.ens(&c.1, Mode::OnDemand, true).await.unwrap();
    assert_eq!(c.0.live_server_count().await, 1);
    c.0.stop_server(&c.1, RA).await.unwrap();
    c.0.set_server_override(RA, None, false);
    let r = c.ens(&c.1, Mode::OnDemand, true).await;
    assert!(matches!(r, Err(ServerDisabled { .. })));
    c.0.clear_server_override(RA);

    c.0.set_server_override(RA, Some(ov()), true);
    c.ens(&c.1, Mode::OnDemand, true).await.unwrap();
    let wf = c.hv(&c.1.join("lib.rs"), 77, None).await;
    assert!(jstr(&wf.unwrap().unwrap()).contains("workspace-folders:1"));

    let rf = "astral-sh/ruff/releases/download/0.9.0";
    let zip = "ruff-x86_64-pc-windows-msvc.zip";
    let (u1, u2) = (format!("{rf}/{zip}?dl=1"), format!("{rf}/ruff.tar.gz"));
    let u3 = "rust-lang/rust-analyzer/releases/download/2025-01-01/ra.gz";
    let u4 = "biomejs/biome/releases/download/v1/biome-win32-x64.exe";
    for (p, f) in [(u1.as_str(), Zip), (&u2, TarGz), (u3, Gz), (u4, Raw)] {
        let url = format!("https://github.com/{p}");
        assert_eq!(archive_format_for_url(&url), f);
    }
    let asset = curated_release_asset_for(Srv::Ruff, "windows", "x86_64").map(|(_, a, f)| (a, f));
    assert_eq!(asset, Some((zip.into(), Zip)));
    let sha = "a".repeat(64);
    let (b1, b2) = (
        format!("{sha}  {zip}"),
        format!(r#"<a href="ruff.zip">ruff.zip</a><span>sha256:{sha}</span>"#),
    );
    for (b, a) in [(b1.as_str(), zip), (&b2, "ruff.zip")] {
        assert_eq!(parse_sha256_for_asset(b, a), Some(sha.clone()));
    }
    c.finish().await;
}

async fn contract_crash_mid_request_clears_diags_and_allows_restart() {
    let c = Ctx::new("crash", None);
    let (mut rx, f) = (c.0.subscribe(), c.file("src/crash.rs", "fn main() {}\n"));
    c.open(&c.1, &f, Mode::OnDemand, true).await;
    let uri = c.trig(&f).await;
    assert!(matches!(c.hv(&f, 98, None).await, Err(TransportClosed)));

    let (dl, mut err, mut stop, ds) = (
        Instant::now() + Duration::from_secs(5),
        false,
        false,
        c.0.diagnostics(),
    );
    loop {
        while let Ok(ev) = rx.try_recv() {
            err |= matches!(ev, LspEvent::ServerError { .. });
            stop |= matches!(ev, LspEvent::ServerStopped { .. });
        }
        if err
            && stop
            && c.0.live_servers().await.is_empty()
            && ds.file_diagnostics(&c.1, &uri).is_empty()
        {
            break;
        }
        assert!(Instant::now() < dl, "timed out waiting for crash cleanup");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    c.open(&c.1, &f, Mode::OnDemand, true).await;
    assert_eq!(c.0.live_servers().await.len(), 1);
    c.finish().await;
}

async fn contract_transport_frame_caps_and_uri_security() {
    let (mut sink, over) = (Vec::new(), vec![b'a'; MAX_FRAME_BYTES + 1]);
    assert!(matches!(
        write_lsp_frame(&mut sink, &over).await,
        Err(FrameTooLarge { .. })
    ));
    let bad_len = format!("Content-Length: {}\r\n\r\n", MAX_FRAME_BYTES + 1);
    let r = read_lsp_frame(&mut tokio::io::BufReader::new(bad_len.as_bytes())).await;
    assert!(matches!(r, Err(FrameTooLarge { .. })));
    let bad_hdr = format!("X-Pad: {}\r\n\r\n", "a".repeat(9000));
    let r = read_lsp_frame(&mut tokio::io::BufReader::new(bad_hdr.as_bytes())).await;
    assert!(matches!(r, Err(MalformedHeader(_))));

    for u in [
        "file://evil-host/share/x.ts",
        "file://192.168.1.5/share/x.ts",
    ] {
        assert!(uri_to_path(&u.parse().unwrap()).is_err(), "{u}");
    }
    let key = canonical_uri_str_key("file:///C:/repo/packages/%40org/a%2Bb%281%29%21%2C.ts");
    assert_eq!(key, "file:///c:/repo/packages/@org/a+b(1)!,.ts");

    #[cfg(windows)]
    {
        for u in [
            "file:////server/share/x.ts",
            "file:///%5C%5Cserver%5Cshare%5Cx.ts",
        ] {
            assert!(uri_to_path(&u.parse().unwrap()).is_err(), "{u}");
        }
        let wsl = PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\proj");
        let (wf, r) = (wsl.join(r"src\main.rs"), [wsl.as_path()]);
        assert!(path_to_uri(&wf).is_err());
        let uri = path_to_uri_in_roots(&wf, &r).expect("wsl in root");
        assert_eq!(uri_to_path_in_roots(&uri, &r).expect("roundtrip"), wf);
        assert!(uri_to_path(&uri).is_err(), "bare uri_to_path rejects UNC");
        for p in [
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\other\secret.rs"),
            wsl.join(r"..\other\secret.rs"),
        ] {
            assert!(path_to_uri_in_roots(&p, &r).is_err());
        }
        for u in [
            "file://wsl.localhost/Ubuntu/home/me/proj/../other/secret.rs",
            "file://evil-host/share/x.ts",
        ] {
            assert!(uri_to_path_in_roots(&u.parse().unwrap(), &r).is_err());
        }
    }
}

async fn contract_stop_restart_race_and_hung_channel_reap() {
    let c = Ctx::new("race_and_hung", None);
    let mut rx = c.0.subscribe();
    c.file("slow_shutdown.rs", "fn main() {}\n");

    // LSP-13: Stop slow-shutdown server then immediately Start replacement; new server must survive
    // and ServerStopped must still be emitted before the replacement ServerStarted.
    c.ens(&c.1, Mode::OnDemand, true).await.unwrap();
    let pid1 = c.pid0().await;
    while rx.try_recv().is_ok() {}
    let (s, a) = tokio::join!(c.0.stop_server(&c.1, RA), c.ens(&c.1, Mode::OnDemand, true));
    let _ = (s.unwrap(), a.unwrap());
    let live = c.0.live_servers().await;
    assert_eq!((live.len(), live[0].pid != Some(pid1)), (1, true));
    wait_pid_dead(pid1);
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(
        matches!(
            events.as_slice(),
            [
                LspEvent::ServerStopped { .. },
                LspEvent::ServerStarted { .. }
            ]
        ),
        "expected ServerStopped before replacement ServerStarted, got {events:?}"
    );

    // 5060712389: Hung server stops reading stdin; filling outbound channel must not hang stop_server.
    c.0.stop_server(&c.1, RA).await.unwrap();
    let hung = Ctx::new("hung", None);
    let (hdir, hfile) = (
        c.1.join("hung_stdin"),
        c.file("hung_stdin/a.rs", "fn a() {}\n"),
    );
    hung.open(&hdir, &hfile, Mode::OnDemand, true).await;
    let hpid = hung.pid0().await;
    let big = "x".repeat(4096);
    for _ in 0..140 {
        let ch = DocumentChange {
            range: None,
            text: big.clone(),
            full_text: Some(big.clone()),
        };
        let f = hung.0.change_document(&hdir, RA, &hfile, ch);
        let _ = tokio::time::timeout(Duration::from_millis(50), f).await;
    }
    let stop = tokio::time::timeout(Duration::from_secs(5), hung.0.stop_server(&hdir, RA)).await;
    stop.expect("stop_server hung").unwrap();
    wait_pid_dead(hpid);
    drop(hung);
    c.finish().await;
}

async fn contract_project_code_needs_permission() {
    let c = Ctx::new("project_code", None);
    let f = c.file("lib.rs", "fn a() {}\n");
    let own_tools = jstr(&c.1.join("tools"));
    c.file(
        "rust-toolchain.toml",
        &format!("[toolchain]\npath = {own_tools}\n"),
    );
    let manifest = c.file("Cargo.toml", "");
    for (mode, allowed) in [
        (Mode::Auto, false),
        (Mode::Auto, true),
        (Mode::OnDemand, false),
    ] {
        c.0.set_project_tool_enabled(&c.1, RA, allowed);
        c.ens(&c.1, mode, mode == Mode::OnDemand).await.unwrap();
        assert_eq!(c.0.live_server_count().await, 1);
        let told = jstr(&c.hv(&f, 76, None).await.unwrap().unwrap());
        assert_eq!(
            told.contains("options:null settings:null"),
            allowed,
            "{told}"
        );
        let linked = plain(&serde_json::json!({ "linkedProjects": [&manifest] }));
        for limit in [
            "buildScripts:enable:false",
            "CARGO_NET_OFFLINE:true",
            &linked,
        ] {
            let told_twice = if allowed { 0 } else { 2 };
            assert_eq!(told.matches(limit).count(), told_twice, "{limit}: {told}");
        }
        let toolchain = told.split("toolchain:").nth(1).unwrap();
        assert_eq!(toolchain.starts_with("none"), allowed, "{told}");
        assert!(!toolchain.contains("tools"), "{told}");
        assert_eq!(told.contains("downloads:off"), !allowed, "{told}");
    }
    std::fs::remove_file(&manifest).unwrap();
    c.0.stop_server(&c.1, RA).await.unwrap();
    let refused = c.ens(&c.1, Mode::OnDemand, true).await;
    assert!(matches!(refused, Err(PermissionNeeded { .. })));
    c.0.set_project_tool_enabled(&c.1, RA, true);
    c.ens(&c.1, Mode::OnDemand, true).await.unwrap();
    c.finish().await;
}

async fn contract_failed_start_tells_the_reason() {
    let c = Ctx::new("stand_in", None);
    let mut stand_in = ov();
    stand_in.args = vec!["--stand-in".into()];
    c.0.set_server_override(RA, Some(stand_in), true);
    let mut rx = c.0.subscribe();
    let err = c.ens(&c.1, Mode::OnDemand, true).await.unwrap_err();
    assert!(err.to_string().contains("component is missing"), "{err}");
    let told = rx.try_recv();
    assert!(
        matches!(&told, Ok(LspEvent::ServerNotStarted { reason, .. }) if *reason == err.to_string()),
        "{told:?}"
    );
    c.finish().await;
}

async fn contract_server_learns_of_files_on_disk_and_of_a_second_open() {
    let c = Ctx::new("files_on_disk", None);
    let (ws, f) = (&c.1, c.file("src/main.rs", "fn main() {}\n"));
    let store = c.0.diagnostics();
    let messages = async |path: &Path, want: &str| {
        let (uri, deadline) = (
            path_to_uri(path).unwrap(),
            Instant::now() + Duration::from_secs(5),
        );
        loop {
            let stored = store.file_diagnostics(ws, &uri);
            let told: Vec<_> = stored
                .iter()
                .map(|d| d.diagnostic.message.as_str())
                .collect();
            if told == [want] {
                break;
            }
            assert!(Instant::now() < deadline, "{told:?} is not {want}");
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    };
    c.open(ws, &f, Mode::OnDemand, true).await;
    let gone = ws.join("src/gone.py");
    let lint = Diagnostic::new_simple(Range::default(), "lint-diag".into());
    let gone_uri = path_to_uri(&gone).unwrap();
    store.replace_file_diagnostics(ws, &gone_uri, DiagnosticSource::Lint(Srv::Ruff), vec![lint]);
    let deleted = [(gone.clone(), FileChangeType::DELETED)];
    c.0.files_changed(ws, &deleted).await;
    messages(&gone, "told:3").await;

    let newer = "DIAG_TRIGGER".to_owned();
    c.0.open_document(ws, RA, Mode::OnDemand, true, &f, "rust", newer)
        .await
        .unwrap();
    messages(&f, "fixture-diag").await;
    c.finish().await;
}

async fn contract_concurrent_spawn_dedup_incremental_edits_and_save_options() {
    // 1. 12 concurrent opens in ws1 spawn exactly 1 server, isolated from ws2; idle reap leaves 0 live.
    let c = Ctx::new("dedup_inc", Some(60));
    let ws1 = c.1.join("ws1");
    let ws2 = c.1.join("ws2");
    let files1: Vec<PathBuf> = (0..12)
        .map(|i| c.file(&format!("ws1/f_{i}.rs"), "fn f() {}\n"))
        .collect();
    let f2 = c.file("ws2/other.rs", "fn g() {}\n");

    let mgr = std::sync::Arc::new(c.0);
    let mut joins = Vec::new();
    for f in &files1 {
        let (m, ws, fp) = (std::sync::Arc::clone(&mgr), ws1.clone(), f.clone());
        joins.push(tokio::spawn(async move {
            m.open_document(
                &ws,
                RA,
                Mode::Auto,
                false,
                &fp,
                "rust",
                "fn f() {}\n".into(),
            )
            .await
            .unwrap();
        }));
    }
    let (m2, ws2_c, f2_c) = (std::sync::Arc::clone(&mgr), ws2.clone(), f2.clone());
    joins.push(tokio::spawn(async move {
        m2.open_document(
            &ws2_c,
            RA,
            Mode::Auto,
            false,
            &f2_c,
            "rust",
            "fn g() {}\n".into(),
        )
        .await
        .unwrap();
    }));
    for j in joins {
        j.await.unwrap();
    }
    assert_eq!(mgr.live_server_count().await, 2);
    assert!(mgr.is_server_live(&ws1, RA).await);
    assert!(mgr.is_server_live(&ws2, RA).await);

    // Default `textDocumentSync: 2` reports incremental, supports_did_save=true, save_include_text=false.
    let sync_info = mgr.server_sync_info(&ws1, RA).await.expect("sync info");
    assert_eq!(sync_info.sync_kind, TextDocumentSyncKind::INCREMENTAL);
    assert!(sync_info.supports_did_save);
    assert!(!sync_info.save_include_text);
    let live_info = mgr
        .live_servers()
        .await
        .into_iter()
        .find(|s| s.key.workspace_root == ws1)
        .expect("ws1 live");
    assert!(live_info.supports_did_save && !live_info.save_include_text);
    let ws1_pid = live_info.pid.expect("pid");

    // Multi-edit incremental batch sends 2 edits in 1 version bump (v1 -> v2).
    let batch = DocumentChangeBatch::incremental(vec![
        IncrementalEdit {
            range: Range::new(Position::new(0, 0), Position::new(0, 2)),
            text: "pub fn".into(),
        },
        IncrementalEdit {
            range: Range::new(Position::new(0, 6), Position::new(0, 7)),
            text: "h".into(),
        },
    ]);
    mgr.change_document_edits(&ws1, RA, &files1[0], batch)
        .await
        .unwrap();
    let f0_uri = path_to_uri(&files1[0]).unwrap();
    let dl = Instant::now() + Duration::from_secs(5);
    loop {
        let msgs: Vec<_> = mgr
            .diagnostics()
            .file_diagnostics(&ws1, &f0_uri)
            .into_iter()
            .map(|d| d.diagnostic.message)
            .collect();
        if msgs.iter().any(|m| m == "change:2:2:true") {
            break;
        }
        assert!(Instant::now() < dl, "missing multi-edit diag, saw {msgs:?}");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // `save_document` strips text when `save_include_text == false`.
    mgr.save_document(&ws1, RA, &files1[0], Some("SHOULD_NOT_SEND".into()))
        .await
        .unwrap();
    let dl2 = Instant::now() + Duration::from_secs(5);
    loop {
        let msgs: Vec<_> = mgr
            .diagnostics()
            .file_diagnostics(&ws1, &f0_uri)
            .into_iter()
            .map(|d| d.diagnostic.message)
            .collect();
        if msgs.iter().any(|m| m == "save:false") {
            break;
        }
        assert!(Instant::now() < dl2, "expected save:false, saw {msgs:?}");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Close all 12 files in ws1 + 1 in ws2, reap idle servers, verify 0 live & dead PID.
    for f in &files1 {
        mgr.close_document(&ws1, RA, f).await.unwrap();
    }
    mgr.close_document(&ws2, RA, &f2).await.unwrap();
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(mgr.reap_idle_servers().await, 2);
    assert_eq!(mgr.live_server_count().await, 0);
    wait_pid_dead(ws1_pid);

    // 2. Full-sync server with `save: { includeText: true }` falls back to `full_text` and sends save text.
    let mut full_ov = ov();
    full_ov.args.push("--sync-mode=full_save_text".into());
    mgr.set_server_override(RA, Some(full_ov), true);
    mgr.open_document(
        &ws1,
        RA,
        Mode::Auto,
        false,
        &files1[0],
        "rust",
        "fn a() {}\n".into(),
    )
    .await
    .unwrap();
    let full_info = mgr
        .server_sync_info(&ws1, RA)
        .await
        .expect("full sync info");
    assert_eq!(full_info.sync_kind, TextDocumentSyncKind::FULL);
    assert!(full_info.supports_did_save && full_info.save_include_text);

    let full_batch = DocumentChangeBatch::incremental_with_fallback(
        vec![IncrementalEdit {
            range: Range::new(Position::new(0, 0), Position::new(0, 2)),
            text: "pub fn".into(),
        }],
        Some("FULL_FALLBACK".into()),
    );
    mgr.change_document_edits(&ws1, RA, &files1[0], full_batch)
        .await
        .unwrap();
    let dl3 = Instant::now() + Duration::from_secs(5);
    loop {
        let msgs: Vec<_> = mgr
            .diagnostics()
            .file_diagnostics(&ws1, &f0_uri)
            .into_iter()
            .map(|d| d.diagnostic.message)
            .collect();
        if msgs.iter().any(|m| m == "change:2:1:false") {
            break;
        }
        assert!(Instant::now() < dl3, "expected full fallback, saw {msgs:?}");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    mgr.save_document(&ws1, RA, &files1[0], Some("FULL_FALLBACK".into()))
        .await
        .unwrap();
    let dl4 = Instant::now() + Duration::from_secs(5);
    loop {
        let msgs: Vec<_> = mgr
            .diagnostics()
            .file_diagnostics(&ws1, &f0_uri)
            .into_iter()
            .map(|d| d.diagnostic.message)
            .collect();
        if msgs.iter().any(|m| m == "save:true") {
            break;
        }
        assert!(Instant::now() < dl4, "expected save:true, saw {msgs:?}");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    mgr.stop_server(&ws1, RA).await.unwrap();

    // 3. Server with `save: false` reports `supports_did_save == false`.
    let mut no_save_ov = ov();
    no_save_ov.args.push("--sync-mode=inc_no_save".into());
    mgr.set_server_override(RA, Some(no_save_ov), true);
    mgr.open_document(
        &ws1,
        RA,
        Mode::Auto,
        false,
        &files1[0],
        "rust",
        "fn a() {}\n".into(),
    )
    .await
    .unwrap();
    let ns_info = mgr.server_sync_info(&ws1, RA).await.expect("no-save info");
    assert_eq!(ns_info.sync_kind, TextDocumentSyncKind::INCREMENTAL);
    assert!(!ns_info.supports_did_save && !ns_info.save_include_text);
    mgr.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&c.1);
}

fn is_pid_alive(pid: u32) -> bool {
    let (t, mut sys) = (Pid::from_u32(pid), System::new());
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[t]),
        false,
        ProcessRefreshKind::nothing(),
    );
    sys.process(t).is_some()
}
fn wait_pid_dead(pid: u32) {
    let dl = Instant::now() + Duration::from_secs(5);
    while is_pid_alive(pid) && Instant::now() < dl {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !is_pid_alive(pid),
        "child pid {pid} leaked after shutdown/drop"
    );
}

fn send_frame(w: &mut impl Write, s: &[u8]) {
    let _ = write!(w, "Content-Length: {}\r\n\r\n", s.len());
    let _ = (w.write_all(s), w.flush());
}
fn rjson(w: &mut impl Write, id: &Value, res: &str) {
    send_frame(
        w,
        format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{res}}}"#).as_bytes(),
    );
}
fn rmd(w: &mut impl Write, id: &Value, v: String) {
    let b = format!(r#"{{"contents":{{"kind":"markdown","value":"{v}"}}}}"#);
    rjson(w, id, &b);
}

fn run_fixture_lsp_server() {
    let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
    let (mut rdr, mut w) = (BufReader::new(stdin.lock()), stdout.lock());
    let mut options = String::new();
    let (mut shutdown_seen, mut cancelled_ids, mut snippet_support) = (false, HashSet::new(), true);
    let (slow, hung) = (
        Path::new("slow_shutdown.rs").exists(),
        Path::new("a.rs").exists(),
    );

    while let Some(body) = read_sync_frame(&mut rdr) {
        let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
            continue;
        };
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let uri = msg["params"]["textDocument"]["uri"]
            .as_str()
            .unwrap_or("file:///unknown");
        let line = msg["params"]["position"]["line"].as_u64().unwrap_or(0);
        match msg["method"].as_str().unwrap_or("") {
            "initialize" => {
                let c =
                    &msg["params"]["capabilities"]["textDocument"]["completion"]["completionItem"];
                options = plain(&msg["params"]["initializationOptions"]);
                snippet_support = c["snippetSupport"].as_bool().unwrap_or(true);
                let sync_mode = std::env::args()
                    .find_map(|a| a.strip_prefix("--sync-mode=").map(str::to_owned))
                    .unwrap_or_default();
                let sync_json = match sync_mode.as_str() {
                    "full_save_text" => {
                        r#"{"openClose":true,"change":1,"save":{"includeText":true}}"#
                    }
                    "inc_no_save" => r#"{"openClose":true,"change":2,"save":false}"#,
                    _ => "2",
                };
                let caps = format!(
                    r#"{{"capabilities":{{"textDocumentSync":{sync_json},"hoverProvider":true,"definitionProvider":true,"completionProvider":{{}},"codeActionProvider":true,"documentSymbolProvider":true}}}}"#
                );
                rjson(&mut w, &id, &caps);
            }
            "$/cancelRequest" => {
                if let Some(cid) = msg["params"]["id"].as_i64() {
                    cancelled_ids.insert(cid);
                }
            }
            "textDocument/didChange" => {
                if hung {
                    loop {
                        std::thread::sleep(Duration::from_secs(60));
                    }
                }
                let changes = msg["params"]["contentChanges"].as_array();
                let count = changes.map_or(0, Vec::len);
                let first_text = msg["params"]["contentChanges"][0]["text"]
                    .as_str()
                    .unwrap_or("");
                let has_range = msg["params"]["contentChanges"][0].get("range").is_some();
                let version = msg["params"]["textDocument"]["version"]
                    .as_i64()
                    .unwrap_or(0);
                if first_text.contains("DIAG_TRIGGER") {
                    let d = r#"{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":5}},"severity":1,"message":"fixture-diag"}"#;
                    let s = format!(
                        r#"{{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{{"uri":"{uri}","diagnostics":[{d}]}}}}"#
                    );
                    send_frame(&mut w, s.as_bytes());
                } else if count > 1 || first_text == "FULL_FALLBACK" {
                    let m = format!("change:{version}:{count}:{has_range}");
                    let s = format!(
                        r#"{{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{{"uri":"{uri}","diagnostics":[{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":1}}}},"severity":1,"message":"{m}"}}]}}}}"#
                    );
                    send_frame(&mut w, s.as_bytes());
                }
            }
            "textDocument/didSave" => {
                let has_text = msg["params"].get("text").is_some_and(|v| !v.is_null());
                let s = format!(
                    r#"{{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{{"uri":"{uri}","diagnostics":[{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":1}}}},"severity":1,"message":"save:{has_text}"}}]}}}}"#
                );
                send_frame(&mut w, s.as_bytes());
            }
            "workspace/didChangeWatchedFiles" => {
                let change = &msg["params"]["changes"][0];
                let (uri, how) = (&change["uri"], &change["type"]);
                let s = format!(
                    r#"{{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{{"uri":{uri},"diagnostics":[{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":5}}}},"message":"told:{how}"}}]}}}}"#
                );
                send_frame(&mut w, s.as_bytes());
            }
            "textDocument/hover" => match line {
                99 => {
                    let (rid, st) = (id.as_i64().unwrap_or(-1), Instant::now());
                    while st.elapsed() < Duration::from_millis(250) && !cancelled_ids.contains(&rid)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let e = format!(
                        r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32800,"message":"Request cancelled"}}}}"#
                    );
                    send_frame(&mut w, e.as_bytes());
                }
                98 => std::process::exit(1),
                76 => {
                    send_frame(&mut w, br#"{"jsonrpc":"2.0","id":9002,"method":"workspace/configuration","params":{"items":[{"section":"rust-analyzer"}]}}"#);
                    let buf = read_sync_frame(&mut rdr).unwrap();
                    let r: Value = serde_json::from_slice(&buf).unwrap();
                    let settings = plain(&r["result"][0]);
                    let toolchain =
                        std::env::var("RUSTUP_TOOLCHAIN").unwrap_or_else(|_| "none".into());
                    let is_off =
                        std::env::var("RUSTUP_DIST_SERVER").is_ok_and(|at| at.starts_with("file:"));
                    let downloads = if is_off { "off" } else { "on" };
                    rmd(
                        &mut w,
                        &id,
                        format!(
                            "options:{options} settings:{settings} toolchain:{toolchain} downloads:{downloads}"
                        ),
                    );
                }
                77 => {
                    send_frame(&mut w, br#"{"jsonrpc":"2.0","id":9001,"method":"workspace/workspaceFolders","params":null}"#);
                    let buf = read_sync_frame(&mut rdr).unwrap();
                    let r: Value = serde_json::from_slice(&buf).unwrap();
                    let n = r["result"].as_array().map_or(0, Vec::len);
                    rmd(&mut w, &id, format!("workspace-folders:{n}"));
                }
                _ => rmd(
                    &mut w,
                    &id,
                    format!("fixture-hover snippet:{snippet_support}"),
                ),
            },
            "textDocument/definition" => {
                let r = r#"{"start":{"line":0,"character":0},"end":{"line":0,"character":4}}"#;
                let d = format!(
                    r#"[{{"targetUri":"{uri}","targetRange":{r},"targetSelectionRange":{r}}}]"#
                );
                rjson(&mut w, &id, &d);
            }
            "shutdown" => {
                if slow {
                    std::thread::sleep(Duration::from_millis(500));
                }
                shutdown_seen = true;
                rjson(&mut w, &id, "null");
            }
            "exit" => std::process::exit(if shutdown_seen { 0 } else { 1 }),
            _ if !id.is_null() => rjson(&mut w, &id, "null"),
            _ => {}
        }
    }
}

fn plain(v: &Value) -> String {
    v.to_string().replace(['{', '}', '"'], "")
}

fn read_sync_frame(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let (mut len, mut line) = (None, String::new());
    while reader.read_line(&mut line).ok()? > 0 && !line.trim().is_empty() {
        if let Some((k, v)) = line.trim().split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().ok();
        }
        line.clear();
    }
    let mut buf = vec![0u8; len?];
    reader.read_exact(&mut buf).ok()?;
    Some(buf)
}
