# Storage Layout (`#1429`) & 10,000-Thread Capacity Admission (`#1430`) Decisions

- **Branch / Program:** `perf/tracker-1382` (`#1382` Performance Program)
- **Measured on:** `Linux 6.18.65 x86_64`, `--release`, `seed = 1430`, `5` warmups

---

## 1. `#1429` Storage Architecture Go / No-Go Decision: **Ship Layout A (Larger Paged SQLite)**

An isolated dev-only experiment (`crates/sage-acp-store/tests/cold_history_experiment_contracts.rs`, using dev-only `flate2` with zero production schema changes) compared:
- **Layout A (Larger Paged SQLite):** keep archived transcript payloads inside `sage.db`, relying on `#1426` bounded keyset summary paging (`thread_summaries`) and `#1428` WAL reuse + pooled readers + group commit.
- **Layout B (Cold History Archive):** gzip-compress archived history into separate cold sidecar segments outside the live SQLite B-tree.

### Measured Outcome & Decision
- At **10,000 roots (90% archived)**, Layout A occupies **`82.89 MiB` (`8.1%` of the `1 GiB` `live_sqlite_bytes` cap)** post-VACUUM / online backup, with flat `~225 µs` median `first50Active` / `first50Archived` queries and **0 `items` table reads** on summary paging.
- **Go / No-Go:** **Ship Layout A.** Layout B adds migration complexity, multi-file crash/backup coordination, and cold-decompression latency for negligible disk savings while Layout A already leaves **>91% headroom** under `1 GiB`.

---

## 2. `#1430` 10,000-Thread Staged Admission Decision: **GO (Multi-Project Admission, Schema v45)**

### Summary
- **Multi-project 10,000-thread admission is APPROVED (`GO`)** via migration `045_capacity_admission_limits.sql` (`LATEST_VERSION = 45`):
  - `chats_per_project`: `512 -> 1_024`
  - `chats_global`: `4_096 -> 16_384`
  - Symmetrically widened coupled row caps: `sessions_per_project` `2_048 -> 4_096`, `sessions_global` `16_384 -> 65_536`, `turns_per_project` `32_768 -> 65_536`, `turns_global` `131_072 -> 262_144`, `requests_global` `16_384 -> 32_768`, `items_global` `250_000 -> 524_288`, `chat_metadata_bytes_per_project` `512 KiB -> 1 MiB`.
  - O(1) trigger-maintained `thread_summary_counts` table eliminates the linear `COUNT(*)` scan on `thread_summaries`.
  - Coupled secondary caps aligned: `archived_threads` (`2_048 -> 16_384`), `chat_read_marks` (`1_584 -> 16_384`), `MAX_RESTORED_TABS = 1_088`, `MAX_RAIL_CHATS = 2_096`.
- **Concentrated 10,000-in-1-project admission is explicitly REJECTED** (`chats_per_project` hard-capped at `1_024`): single-project 10k stress tests hit `7.68 s` p50 / `14.42 s` p95 `cleanupPreview` (133× slower), `16.8 s` `searchCatchup`, `103 MiB` `chat-search.db`, and breach the `1 MiB` RPC frame / `2 MiB` restored-tab limits.
- **All logical byte and physical disk/WAL/backup ceilings remain UNCHANGED** (`item_bytes_global = 256 MiB`, `fact_bytes_global = 256 MiB`, `shared_payload_bytes_global = 1 GiB`, `live_sqlite_bytes = 1 GiB`, `wal_hard_stop_bytes = 32 MiB`, `migration_free_bytes = 2.1 GiB`).

### Head-to-Head `--release` Evidence (`n = 100`, `4,096` vs `10,000` Distributed Roots, 90% Archived)

| Metric | `4,096` Roots (12 projects) | `10,000` Roots (24 projects) | Delta | Gate (`<= +25%`) |
|---|---:|---:|---:|---|
| `first50Active` p50 / p95 | `232 µs` / `4,323 µs` | `225 µs` / `4,361 µs` | `-3.0%` / `+0.9%` | **PASS** |
| `first50Archived` p50 / p95 | `231 µs` / `4,405 µs` | `226 µs` / `4,381 µs` | `-2.2%` / `-0.5%` | **PASS** |
| `headroom` p50 | `8.42 ms` | `10.66 ms` | `+26.6%` (`10.7 ms`) | Fast Phase 1 |
| `sage.db` / Online Backup | `34.60 MiB` (`229 ms`) | `82.89 MiB` (`435 ms`) | `8.1%` of `1 GiB` | **PASS** |
| Worst-Case Live + Backup + WAL Peak | — | `197.8 MiB` | `9.2%` of `2.1 GiB` | **PASS** |
| Post-Shutdown WAL (`sage.db-wal`) | `0 B` | `0 B` | `0 B` | **PASS** |
| Peak Process RSS | `14.73 MiB` | `14.73 MiB` | Bounded | **PASS** |
