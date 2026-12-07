## Summary

<!-- Explain what this change does and link any related issue (e.g. Closes #123). -->

- **Kind:** `guardrail` | `delete` | `move` | `standards` | `perf` | `ci` | `feature` | `fix`
- **Scope (exact paths touched):**

## Behaviour Change

<!-- State "none", or describe exactly what behaviour changes and why. -->

## Line Delta

```text
# Paste output of `node scripts/line-count-ratchet.mjs --diff` (production and test lines)
```

## Performance Impact

<!-- State what was measured (before/after numbers, re-check time, binary size) or why runtime performance cannot change. -->

## Gate Evidence

```text
# Paste exact commands and results (Linux/Windows checks, cargo fmt/clippy/nextest or node scripts/gate.mjs, npm run check)
```

## Real-App Test

<!-- For UI or runtime changes, describe what was exercised interactively in the built/running app (AGENTS.md). Otherwise state "N/A (no UI or runtime path touched)". -->

## Rollback

<!-- Normally "revert this PR". Any store or SQLite migration change must explain downgrade/data impact. -->

## Checklist

- [ ] Single PR kind (moves do not mix in bug fixes or deletions).
- [ ] Tests cover the changed or fixed behavior (no mocking Sage's own modules).
- [ ] `npm run check` passes for frontend, script, or policy changes.
- [ ] `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace` (or `node scripts/gate.mjs`), and `cargo deny check bans` pass for Rust changes.
- [ ] Module-cycle count and frontend boundary violations did not increase.
- [ ] CSP, Tauri capabilities, and resource bounds remain narrow (no unbounded queues, lists, scans, or transcripts).
- [ ] Any new dependency documents install/bundle size and runtime impact.
- [ ] Documentation is updated if architecture or user-facing behavior changed.
