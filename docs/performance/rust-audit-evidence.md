# Rust Audit Evidence (B9, CS-15, S8)

Measured on Windows (`x86_64-pc-windows-msvc`) with `rustc 1.97.1 (8bab26f4f 2026-07-14)` and `cargo-machete 0.9.1`, baseline `main` at `b369e54b71116f0159c299cf0aacf8736da35ad3`.

---

## 1. B9 Oracle Audit (`send-correlated-then-exit`)

### Conclusion

Commit `6f2ec79fe999ab67caea8c0dd5e462740be492b9` **intentionally changed** post-correlation mid-turn restart/crash recovery from `TurnState::Interrupted` to `TurnState::Failed` (together with structured terminal reasons in `acp_turn_terminal_reasons`). The frozen fixture vector `send-correlated-then-exit` in `src-tauri/testdata/acp/contracts/fixture-vectors-v1.json` was left stale at `"turn": "interrupted"` only because `complete_delivery_exit_cases_recover_without_new_send` is gated behind `#[cfg_attr(not(feature = "e2e"), ignore = ...)]` and did not run in default `cargo test`. Commit `4b7012f91fdb62899470a74781859d7bb302eae3` (PR #681) reconciled the stale oracle to `"turn": "failed"` and regenerated `crates/sage-test-fixtures/src/fixture/generated_cases.rs`. No revert is warranted.

### Exact Commit and Code Proof

1. **Production recovery transition (`6f2ec79fe`)**:
   - `git show 6f2ec79fe -- src-tauri/src/acp/store/terminalize.rs` (extracted to `crates/sage-acp-store/src/store/terminalize.rs:352-356` in `31e0bc0ba`):
     ```diff
      ("running" | "waitingModel" | "waitingTool" | "waitingApproval" | "waitingUser"
       | "cancelling",
       value,
     -) => Ok((Interrupted, value)),
     +) => Ok((Failed, value)),
     ```
2. **Recovery module test mirror (`6f2ec79fe`)**:
   - `git show 6f2ec79fe -- src-tauri/src/acp/recovery/mod.rs` (now `crates/sage-acp-store/src/recovery/mod.rs:280-288`):
     changed the matching `recovery_turn_state` branch from `Ok((TurnState::Interrupted, delivery))` to `Ok((TurnState::Failed, delivery))`.
3. **Recovery unit tests (`6f2ec79fe`)**:
   - `git show 6f2ec79fe -- src-tauri/src/acp/recovery/tests.rs` (now `crates/sage-acp-store/src/recovery/tests.rs:24-31`):
     explicitly updated `(TurnState::Running, DeliveryState::Correlated)` and `(TurnState::WaitingTool, DeliveryState::Correlated)` expected outcomes from `TurnState::Interrupted` to `TurnState::Failed`, and added end-to-end recovery reason tests (`a_harness_that_exits_mid_turn_fails_the_turn_with_its_exit_code_and_error`, `a_protocol_failure_mid_turn_fails_the_turn_as_a_protocol_error`, `restart_recovery_says_sage_closed_before_the_turn_finished`, lines `335-600`) asserting `"failed"` for mid-turn crashes and restarts.
4. **Fixture oracle reconciliation (`4b7012f91`)**:
   - `src-tauri/testdata/acp/contracts/fixture-vectors-v1.json:653-674`: `send-correlated-then-exit` oracle updated from `"turn": "interrupted"` to `"turn": "failed"` (`"deliveryUnknown": false`).
   - `crates/sage-acp-service/tests/fixture/external_delivery_tests.rs:355-372`: asserts `("failed", "correlated")` and compares literally against `FROZEN_CASES`.
   - `crates/sage-test-fixtures/src/fixture/generated_cases.rs:52`: generated entry matches `oracle_json: r#"{"turn":"failed","deliveryUnknown":false}"#`.
5. **Generator check**:
   ```text
   $ node scripts/generate-acp-fixture-cases.mjs --check
   ACP fixture contract and numeric exact/+1 mapping are current
   ```

---

## 2. CS-15 Unused Dependency Audit (`cargo machete`)

Tool: `cargo-machete 0.9.1`.

### Initial scan on `b369e54b7` (before cleanup)

```text
$ cargo machete
Analyzing dependencies of crates in this directory...
cargo-machete didn't find any unused dependencies in this directory. Good job!
Done!

$ cargo machete --with-metadata
Analyzing dependencies of crates in this directory...
cargo-machete found the following unused dependencies in this directory:
sage-acp-runtime -- .\crates\sage-acp-runtime\Cargo.toml:
	sage-domain
sage-git -- .\crates\sage-git\Cargo.toml:
	serde_json
sage-workspace -- .\crates\sage-workspace\Cargo.toml:
	windows-core
sage -- .\src-tauri\Cargo.toml:
	tauri-build
```

### Findings and Resolution

- **`crates/sage-acp-runtime/Cargo.toml` (`[dev-dependencies]` `sage-domain`)**: genuinely unused (0 `sage_domain` references in `crates/sage-acp-runtime`). **Removed.**
- **`crates/sage-git/Cargo.toml` (`[dev-dependencies]` `serde_json`)**: genuinely unused (0 `serde_json` references in `crates/sage-git`). **Removed.**
- **`crates/sage-workspace/Cargo.toml` (`windows-core`)**: known false positive explicitly allowlisted in `scripts/cargo-target-deps-policy.mjs` (Windows target COM/Win32 binding support).
- **`src-tauri/Cargo.toml` (`[build-dependencies]` `tauri-build`)**: known false positive (`tauri_build::build()` is called in `src-tauri/build.rs`).

### Post-cleanup scan

```text
$ cargo machete
Analyzing dependencies of crates in this directory...
cargo-machete didn't find any unused dependencies in this directory. Good job!
Done!

$ cargo machete --with-metadata
Analyzing dependencies of crates in this directory...
cargo-machete found the following unused dependencies in this directory:
sage-workspace -- .\crates\sage-workspace\Cargo.toml:
	windows-core
sage -- .\src-tauri\Cargo.toml:
	tauri-build
Done!

$ node scripts/cargo-target-deps-policy.mjs
exit=0
```

---

## 3. S8 Release Binary Size Evidence (`0ca507b9` vs `b369e54b7`)

### Methodology

Both commits were checked out in clean detached temporary git worktrees (removed after measurement), linked to the **exact same** pre-built `dist/` frontend bundle (`D:\Sage\dist`) so frontend assets are held strictly constant, and built sequentially into an isolated `CARGO_TARGET_DIR` using the exact same toolchain (`rustc 1.97.1`), target (`x86_64-pc-windows-msvc`), and Cargo command:

```powershell
cargo build -p sage --release --features custom-protocol
```

### Measured Results (`target/release/sage.exe`)

| Point | Commit | Exact Size (bytes) | Size (MiB) | `sage-test-fixtures` in release build graph? |
| --- | --- | ---: | ---: | --- |
| Before S8 (#657) | `0ca507b903b6f4046b879e753a3c4a896c392970` | `41,409,024` | `39.49 MiB` | **Yes** (`Compiling sage-test-fixtures v0.0.0`) |
| Current main (#681) | `b369e54b71116f0159c299cf0aacf8736da35ad3` | `41,823,744` | `39.89 MiB` | **No** (completely excluded from release graph) |
| **Delta (`b369e54b7 - 0ca507b9`)** | — | **`+414,720`** | **`+0.40 MiB` (`+405.0 KiB`, `+1.00%`)** | **Removed** |

### Analysis

- **S8 goal verified**: `0ca507b9` compiled `sage-test-fixtures v0.0.0` directly into the production `--release --features custom-protocol` build graph, whereas `b369e54b7` does not compile `sage-test-fixtures` at all under `--release --features custom-protocol`.
- **Why net binary size increased by `+414,720` bytes between `0ca507b9` and `b369e54b7`**: `0ca507b9` (#657) and `b369e54b7` (#681) are separated by multiple feature and rework PRs beyond S8, including new production crates linked into `sage.exe` that did not exist in `0ca507b9` (most notably `sage-resource-monitor` + `sysinfo v0.38.4`, browser SQL extraction into `sage-workbench-store`, and Wave 1/3 runtime additions). Thus S8 succeeded in stripping `sage-test-fixtures` out of the shipped binary graph, while net binary size across the `#657..#681` window grew by `+414,720` bytes (`+1.00%`).
