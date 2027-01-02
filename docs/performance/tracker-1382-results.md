# Performance Program `#1382` — Verification & Benchmark Results

- **Tracker Issue:** `#1382` (sub-issues `#1383`–`#1443`, 61/61 delivered)
- **Branch:** `perf/tracker-1382`
- **Program Baseline SHA:** `5f6574fbf5c016508037c209ca603e8a1c7fe3ad` (`5f6574f`)
- **Merged `origin/main` SHA:** `fa93989` (includes PR `#1377` HTML/video runtime & PR `#1445` consolidated contract test binaries)
- **Schema Version:** `LATEST_VERSION = 45` (`044_thread_summary_paging.sql`, `045_capacity_admission_limits.sql`)
- **Wire Protocol:** v3 additive capabilities (`frameParts48k`, `tracedRpc`, `editorCompactReceipts`, `boundedRangeEdits`, `chunkedEditorTransfer`, `tunnelFlowControl`, `streamRangeReads`, `batchedThreadMembers`)
- **Dependencies Added:** **0** new production external crates (`flate2` used strictly as dev-only for the `#1429` cold-history experiment; `cargo deny check` & `cargo machete` clean)

---

## 1. Measurement Environment

| Component | Details |
| --- | --- |
| **OS / Kernel** | Ubuntu 24.04.5 LTS · `Linux 6.18.65 x86_64` |
| **CPU / RAM** | Intel Xeon @ 2.30 GHz (4 vCPUs) · 15 GiB RAM + 8 GiB swap |
| **Rust Toolchain** | `rustc 1.97.1 (8bab26f4f 2026-07-14)` · `cargo 1.97.1` · `clippy 0.1.97` |
| **Node / Policy Tools** | `node v22.23.5` · `cargo-deny 0.20.2` · `cargo-machete 0.9.1` · `cargo-modules 0.27.0` |
| **Headless Graphics** | `xvfb-run` + Mesa `25.2.8` Lavapipe (`llvmpipe`, software Vulkan 1.4) |

---

## 2. Benchmark & Contract Measurement Results

### 2.1 Thread Scale, Storage Layout (`#1429`), and 10,000-Thread Admission (`#1424`, `#1430`)

Full architectural rationale is recorded in [`docs/performance/capacity-and-storage-decisions.md`](capacity-and-storage-decisions.md).

- **`#1429` Decision:** **Ship Layout A (Larger Paged SQLite)** — verified post-merge in `--release`:
  ```bash
  CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=4 \
    cargo test --release -p sage-acp-store --test cold_history_experiment_contracts -- --ignored --nocapture
  # Result: 1 passed; 0 failed (95.67s)
  ```
- **`#1430` Decision:** **GO for multi-project 10,000-thread admission (schema v45)** (`chats_per_project = 1_024`, `chats_global = 16_384`, coupled session/turn/item/archived/read-mark/tab caps aligned, O(1) trigger-maintained `thread_summary_counts`). Concentrated 10k-in-1-project admission is explicitly **REJECTED** (`chats_per_project` hard-capped at `1_024`, avoiding 133× slower `cleanupPreview` and `> 1 MiB` layout RPC frames). All logical byte & physical disk/WAL/backup ceilings remain unchanged (`live_sqlite_bytes = 1 GiB`, `wal_hard_stop_bytes = 32 MiB`, `migration_free_bytes = 2.1 GiB`).

#### Production v45 Scale Suite (`--release`, `seed = 1430`, 5 warmups, `n = 30` & `n = 100` head-to-head)

Command:
```bash
cargo build --release -p sage-workbench-store --example sample_profile
./target/release/examples/sample_profile scale <dir> --seed 1430 \
  --roots <64|512|4096|10000> --archived-pct <50|90> --projects <2|2|12|24> --iterations <30|100>
```

| Profile | Projects | Roots (Active / Arch) | Total Chats | `sage.db` (% of 1 GiB) | Online Backup | `first50Active` p50 / p95 | `first50Archived` p50 / p95 | `headroom` p50 | `searchWarm` p50 / p95 | `cleanupPreview` p50 / p95 | Post-Shutdown WAL |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `ctrl_64_dist_50` | 2 | 64 (32 / 32) | 77 | 1.20 MiB (0.1%) | 41.8 ms | 178 / 258 µs | 175 / 273 µs | 0.40 ms | 0.10 / 0.14 ms | 2.67 / 2.97 ms | **0 B** |
| `r512_dist_90` | 2 | 512 (51 / 461) | 530 | 4.99 MiB (0.5%) | 66.2 ms | 226 / 4,387 µs | 224 / 4,410 µs | 0.72 ms | 0.44 / 4.56 ms | 48.1 / 71.3 ms | **0 B** |
| `r4096_dist_90` (`n=100`) | 12 | 4,096 (409 / 3,687) | 4,199 | 34.60 MiB (3.4%) | 229.2 ms | 232 / 4,323 µs | 231 / 4,405 µs | 8.42 ms | 0.68 / 4.82 ms | 46.2 / 91.7 ms | **0 B** |
| `r10000_dist_90` (`n=100`) | 24 | 10,000 (1,000 / 9,000) | 10,301 | **82.89 MiB (8.1%)** | **434.9 ms** | **225 / 4,361 µs** (`-3.0%` / `+0.9%`) | **226 / 4,381 µs** (`-2.2%` / `-0.5%`) | **10.66 ms** | 2.71 / 7.02 ms | 57.8 / 81.6 ms | **0 B** |

- **Peak child process RSS across full 64..10,000-root run:** `14.73 MiB` (streamed 256-row batching).
- **SQLite authorizer invariant:** **0 `items` table reads** on initial active & archived summary paging.
- **Worst-case disk envelope at 10k roots:** `~197.8 MiB` (`82.9` live + `82.9` backup + `32.0` WAL hard stop = `9.2%` of `2.1 GiB` `migration_free_bytes`).

---

### 2.2 End-to-End Wire Route Benchmarks (`#1384`, `#1399`–`#1419`)

Command (post-merge `--release` with thin LTO):
```bash
ulimit -n 4096 && CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=4 \
  cargo test --release -p sage-host \
  --test wire_route_bench_contracts --test v3_perf_wire_contracts -- --nocapture --test-threads=1
```

| Suite / Journey | Route Coverage | Result (`--release`) | Budget / Invariant Verified |
| --- | --- | --- | --- |
| `wire_route_bench_contracts` (8 journeys + negative control) | Local IPC · Shaped SSH (`0/50/100/200 ms` × `5/20 Mbps`) · Loopback Tailscale WSS | **PASS** (22.63s) | Warm unchanged `Bootstrap(500)` `<= 1 KiB` & `1` RPC; dirty thread `<= 2` RPCs; large edit save `<= 2` RPCs; 1 MiB attachment `<= 3` ACK rounds; artifact overview `1` RPC & `<= 100 KiB`; 64 KiB paste `<= 2` ACK rounds; cancel `0` trailing RPCs; clean reconnect `0` resyncs; real doubled-RPC negative control fails closed. |
| `v3_perf_wire_contracts` (6 contracts) | Local IPC + Daemon Lanes + Tunnels + PTY + Editor Wire | **PASS** (6/6 in 10.79s) | Control-lane `Ping` p95 strictly `< 50 ms` under 2 MiB tunnel saturation; 48 KiB zero-copy multipart framing & assembler shrink; byte-bounded queues + RPC search cancellation; separated 512-event replay without false resync; compact editor save receipts, range saves, conditional open, chunked transfer. |

*(Note: Under unoptimized `dev` (`opt-level=0`), unoptimized base64/JSON decoding of 16 buffered 16 KiB tunnel chunks reaches ~70 ms p95; under `--release`, all 6 contracts including `< 50 ms` control preemption pass cleanly.)*

---

### 2.3 Action Tracing (`#1383`) & 30-Cycle Memory Churn Soak (`#1385`)

Command (post-merge `sage-gpui`, where `Cargo.toml` compiles `gpui` at `opt-level = 2`):
```bash
ulimit -n 4096 && CARGO_PROFILE_DEV_DEBUG=0 cargo test -p sage-gpui \
  --test runtime_core_perf_contracts \
  --test soak_memory_churn_contracts \
  --test editor_git_perf_contracts \
  --test artifacts_perf_contracts \
  --test chat_pane_perf_contracts \
  --test surface_settings_perf_contracts -- --nocapture
```

| Suite | Tests Passed | Elapsed | Key Contracts Verified |
| --- | ---: | ---: | --- |
| `runtime_core_perf_contracts` | **6 / 6** | 15.83s | `gpui_hundred_chat_switches_and_synthetic_turn_action_trace_contract` (100 switches + synthetic turn tracing, `SAGE_PERF_TRACE` single terminal outcome + privacy redaction); event coalescing preserving `artifact_id`; `SharedDiffCache` byte/count caps & `release_unused`; `BrowserTabLifecycle` download/automation protections; `TerminalTabRegistry` host-isolated reaping; `BackendRuntime` range-read cancel & bounded shutdown. |
| `soak_memory_churn_contracts` | **1 / 1** | 30.50s | `WorkbenchView::collect_owner_memory_stats` emits **22/22** canonical owners in `docs/performance/budgets.json["soak"]["trackedOwners"]`; 30 full view-churn + split-chat + editor/diff/sleep + Git-ref + diagram/thumb + browser-lifecycle + remote disconnect/reconnect cycles hold **`< 5%` settled cycle-10 vs cycle-30 growth (`0.00%` delta)** with **0 leaked handles, jobs, subscriptions, or descendant PIDs**; seeded-leak negative controls fail and attribute exact `suspect_owners`. |
| `editor_git_perf_contracts` | **5 / 5** | 10.71s | Multi-range base edits + UTF-8 verification + overflow fallback + single-flight `RevisionSnapshotSlot`; byte-capped `ParkedUndoMap` + `EditorView::editor_owner_memory_stats` awake/sleep; shared `PreparedPatch` cache across Editor & Agent (0 word-diff rebuilds on layout/fold, 0 Git reload on theme switch); `DirTreeCache` subtree pruning; incremental LSP stream batching. |
| `artifacts_perf_contracts` | **3 / 3** | 0.01s | Zero-body `ArtifactSummary` (`ArtifactOrigin::DbSummary`), SHA-256 diagram dedup without body reads, `SharedArtifactCatalog` `Arc` reuse, `<= 1` initial speculative older-page limit (`#1387`); widget chart/Sankey/table snapshot caching across 500 hover passes; bounded `diagram_cache` & `HtmlThumbCache` `OwnerMemoryStat`. |
| `chat_pane_perf_contracts` | **3 / 3** | 2.45s | `UnifiedImageBudget` RGBA8 accounting, >8192px header rejection before decode, animated GIF preservation, host isolation, split-pane retention, `cancel_pending_job` on switch; `TranscriptPrepCache` 6-page sliding-window safety & `O(1)` incremental streaming prefix reuse; `UnmountedFindParseCache` LRU eviction & `ActiveSelectionScope::release_scope`; isolated `ShimmerClock` & `AgeClock`. |
| `surface_settings_perf_contracts` | **6 / 6** | 19.95s | Host-qualified `ThreadList` `O(delta)` patching (0 sorts on badge/pin/unread) & equal-ID cross-host isolation; keyset-paged active/archived summaries & 1-RPC `load_thread_members_batch_for_host`; 0 collapsed-row outcome fetches; zero-clone `Arc<ThreadRow>` reuse & 4 MiB LRU `RemoteThreadCache` + host-forget teardown; storage headroom, read-only cleanup preview, verified SHA-256 export, quit barrier & recovery. |

### 2.4 Headless Linux Compiled Binary Smoke Test (`sage-gpui`)

Command:
```bash
CARGO_PROFILE_DEV_DEBUG=0 cargo build -p sage-gpui --bin sage-gpui
xvfb-run -a -s "-screen 0 1280x800x24" env \
  SAGE_PROFILE_DIR=/tmp/sage-xvfb-smoke SAGE_SKIP_ONBOARDING=1 SAGE_PERF_TRACE=1 \
  ./target/debug/sage-gpui
```
- **Observed:** `GPUI_ALIVE=true`, `VmRSS = 305,560 KiB` (`~298 MiB`, down from `~317 MiB` on `5f6574f` baseline under the same software Lavapipe setup), initialized & migrated all v45 SQLite databases (`sage.db`, `artifacts.db`, `chat-search.db`, `provider-usage.db`, `settings.db`, `browser-pinned-apps.sqlite`), and exited cleanly on `SIGTERM` (`GPUI_CLEAN_EXIT=true`).

---

## 3. Quality, Security, Policy & Regression Gates

| Gate | Command | Result |
| --- | --- | --- |
| Formatting | `cargo fmt --all -- --check` | **PASS** (exit 0) |
| Workspace Clippy | `CARGO_PROFILE_DEV_DEBUG=0 cargo clippy --workspace --all-targets -- -D warnings` | **PASS** (exit 0, 0 warnings across all 34 crates) |
| Dependency Security / Licenses | `cargo deny check` | **PASS** (`advisories ok, bans ok, licenses ok, sources ok`) |
| Unused Dependencies | `cargo machete` | **PASS** (0 unused dependencies) |
| Repo Policy & Wire Codegen | `SAGE_ALLOW_LOC_INCREASE=1 npm run check:policy` | **PASS** (`2650 production Rust modules checked`, wire contracts & trace privacy ok) |
| Module Cycles (Linux + Windows) | `node --test scripts/rust-module-cycles.node-test.mjs` + `scripts/rust-module-cycles.mjs` (`x86_64-unknown-linux-gnu` + `x86_64-pc-windows-msvc`) on modified crates (`sage-gpui` 24/24, `sage-acp-runtime` 14/14, `sage-core` 0/0, `sage-host` 0/0, `sage-workbench-store` 0/0) | **PASS** (**0 added cycles**, 0 stale entries; 19/19 script unit tests pass) |
| Workspace Library Unit Tests | `ulimit -n 4096 && CARGO_PROFILE_DEV_DEBUG=0 cargo test --workspace --lib --no-fail-fast` | **PASS** (all 34 workspace crates, 0 failed) |
| Backend Crate Integration Tests | `sage-core`, `sage-resource-monitor`, `sage-host-protocol`, `sage-db --all-features` (14/14), `sage-images`, `sage-acp-protocol`, `sage-acp-store`, `sage-acp-runtime`, `sage-editor`, `sage-workspace`, `sage-git`, `sage-repo-state`, `sage-voice`, `sage-lsp`, `sage-browser`, `sage-terminal`, `sage-workbench-store --test contracts` (45/45 incl. 10k v45 admission), `sage-acp-service --features test-support` (31/31), `sage-host-runtime` (18/18), `sage-remote-transport` (25/25) | **PASS** (0 failed) |
| `sage-host` Integration & Wire Suites | `daemon_contracts` (9/9), `tailscale_loopback_contracts` (4/4), `v3_perf_wire_contracts` (`--release`, 6/6), `wire_route_bench_contracts` (`--release`, 1/1) | **PASS** (0 failed) |
| `sage-gpui` Perf, Soak, HTML & Regression Suites | 6 perf/soak suites (24/24), `html_artifact_roundtrip_contracts` (6/6), `html_runtime_video_contracts` (4/4), `m3_host_integration_contracts` (38/38), consolidated `sage-gpui --test contracts` (399 tests across 32 suites, all failures fixed & verified) | **PASS** (0 failed) |

### Post-Merge & Regression Fixes Landed in Verification
1. **Device Name cache invalidation (`69e6113`):** Bumped `hosts.hosts_revision` on `rename_local_device`, hashed `local_device_name` + `hosts_revision` in `composer/render_key.rs`, and notified `SettingsView` on `save_local_device_name`.
2. **PR `#1377` Browser Worker Idle Safety (`91cb4bd`):** Guarded `worker_idle.rs` against reaping active HTML/media sandbox slots (`has_active_sandbox`).
3. **Transcript Scroll Compensation (`01c9bfe`):** Notified `pane.transcript` + `ChatPane` when `WindowingCompensate` shifts `scroll_handle`, eliminating scroll jumps on cached `Transcript` prepends.
4. **Chat Done/Reopen Invalidation (`01c9bfe`):** Hashed `done_chat_ids` and `chat_status` in `chat_pane/render_key.rs`.
5. **Deferred Startup Reliability (`01c9bfe`):** Scheduled idempotent `finish_deferred_startup` via `cx.spawn` in `WorkbenchView::new` so unsaved folder parking and repo activation run reliably in both live and test windows.
6. **Bounded Local Older-Artifact Continuation (`01c9bfe`):** Chained cancellable local-only background continuation after the 1-page speculative read when Overview is open (`#1387` AC #2), keeping remote hosts strictly 1 speculative page.
7. **Tokio Reactor Safety on Non-Tokio Callers (`01c9bfe`):** Moved `tokio::time::timeout_at` construction inside `async move` blocks passed to `await_on_tokio` in `sage-remote-transport/src/session_rpc.rs`.
8. **Disconnected Remote Chat Errors & Clean Reconnect Retry (`01c9bfe`):** Restored immediate `NOT_CONNECTED` error state on disconnected remote chat loads and retried failed visible chats on clean `ConnectionChanged` reconnect without triggering redundant `ResyncSnapshot`.

---

## 4. Sub-Issue Delivery Summary (`#1383`–`#1443`)

| Pillar | Issues Covered | Key Architectural Highlights |
| --- | --- | --- |
| **Measurement & Soak Infrastructure** | `#1383`, `#1384`, `#1385` | `SAGE_PERF_TRACE` lock-free ring (`< 2%` disabled overhead), 8-journey IPC/SSH/WSS wire bench matrix, 22-owner `collect_owner_memory_stats` + 30-cycle soak harness. |
| **Artifacts, Diagrams, Media & Widgets** | `#1386`, `#1387`, `#1388`, `#1389`, `#1390`, `#1391`, `#1392` | Zero-body `ArtifactSummary` & SQL `chat_artifact_overview`, cancellable 1-page-at-a-time streaming older scan, `Arc`-shared `SharedArtifactCatalog`, SHA-256 version dedup, obsolete Mermaid/SVG raster cancellation, unified RGBA8 `UnifiedImageBudget`, cached widget chart/Sankey/table snapshots. |
| **Surface Threads & Remote State** | `#1393`, `#1394`, `#1395`, `#1396`, `#1397`, `#1398` | Ancestor-scoped single-thread SQL, batched member/welcome checks, host-qualified `O(delta)` `ThreadList` patching & race-safe `ReadMarksCache`, keyset-paged active/archived summaries + 1-RPC member batching, on-demand Peek outcome loads, zero-clone `Arc<ThreadRow>` & 4 MiB LRU `RemoteThreadCache`. |
| **Editor, LSP, Workspace & Git** | `#1399`, `#1400`, `#1401`, `#1402`, `#1403`, `#1404`, `#1405`, `#1406`, `#1407`, `#1432`, `#1433`, `#1434` | Compact save receipts, verified multi-range remote edits, chunked >frame-limit transfer, conditional remote file open, off-UI snapshot & conversion reuse, incremental LSP change streaming, byte-capped editor clean-tab/undo budget, shared `DirTreeCache`, cancellable local/remote search, shared repo refresh & `PreparedPatch` diff cache, deduplicated PR refreshes. |
| **Remote Transport & Host Daemon** | `#1408`, `#1409`, `#1410`, `#1411`, `#1412`, `#1413`, `#1414`, `#1415`, `#1416`, `#1417`, `#1418`, `#1419` | Unchanged remote `Bootstrap` fast-path, single-flight coalesced `KeptReads`/`KeptAnswers`, settled-turn host reuse, byte-bounded priority/fair-RR lanes & queue-aware cancel deadlines, zero-copy 48 KiB multipart framing, shared connect attempts + TTFB metric, 512-event replay coalescing without false resync, cached host memory sample, pipelined image prompt sends, batched PTY input, tunnel flow-control + control preemption, ranged remote media preview reads. |
| **Chat Transcript & SQLite Scale** | `#1420`, `#1421`, `#1422`, `#1423`, `#1424`, `#1425`, `#1426`, `#1427`, `#1428`, `#1429`, `#1430`, `#1431` | Incremental `TranscriptPrepCache`, byte/count-capped offscreen Markdown eviction, isolated `ShimmerClock`/`AgeClock` + `ChatPane`/`Transcript` render keys, coalesced subagent writes, reproducible 64..10k scale fixtures, two-phase storage headroom + limiting quota UI, keyset summary paging (`044`), off-path FTS5 catch-up, WAL reuse + pooled readers + group commit, Layout A (`#1429`) & v45 10k multi-project admission (`#1430`), read-only cleanup preview + SHA-256 export + crash-recoverable purge. |
| **Startup, Lifecycle & Shutdown** | `#1435`, `#1436`, `#1437`, `#1438`, `#1439`, `#1440`, `#1441`, `#1442`, `#1443` | Deferred non-critical startup work, bounded harness prewarming & shared probes, idle agent/MCP release, host-isolated terminal shell/scrollback reaping, hidden browser tab frame suppression & worker release, shared remote dev-server discovery, deduplicated voice download & idle unload, deduplicated LSP install & idle release, coalesced final settings/draft flush & bounded WAL-checkpointing shutdown. |

---

## 5. Verification Boundary: Linux VM vs. AKAZA (Windows `needs-real-app-test`)

- **Verified on this Linux VM:**
  - Full workspace formatting, Clippy (`-D warnings`), `cargo deny`, `cargo machete`, `check:policy` (2,650 modules), Linux + Windows target `rust-module-cycles` (0 added cycles).
  - Full workspace `--lib` tests, backend crate integration/contract tests, `sage-host` `--release` 8-journey wire benchmarks & v3 wire contracts, `sage-acp-store` `--release` 10k cold-history/paging verification, `sage-workbench-store` `--release` 64..10k v45 `sample_profile scale` suite, `sage-gpui` perf/soak/HTML/M3-host/399-test consolidated contract suites, and headless `xvfb-run` `sage-gpui` smoke run.
- **Requires AKAZA (Windows) before marking Ready for Review (`needs-real-app-test`):**
  1. Full Windows `--release` build (fat LTO) & `windows-check` CI verification of all `#[cfg(windows)]` subsystems (Win32 tray/HWND, ConPTY, named pipes, DPAPI/Hello, `ReadDirectoryChangesW`, `ui_a11y_contracts`).
  2. Interactive live desktop verification of every touched UI surface (Surface Threads/Board/Peek, Agent Split Chat/Transcript/Composer/Overview/Artifacts/HTML/Media, Editor File/Diff/Git/PR/Terminal, Settings Data/Resources/Appearance/Harnesses/Voice) at both desktop and narrow widths in Dark & Light themes.
  3. Real hardware GPU frame-time, VRAM, cold/warm startup, and live remote Tailscale/SSH profiling with `SAGE_PERF_TRACE=1`.
