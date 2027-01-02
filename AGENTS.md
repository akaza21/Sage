# Sage agent instructions

## Product invariants

- Chat is a workbench tab.
- Agent mode allows a bounded pair of side-by-side visible chats (max 2).
- Editor mode shows one side, or two side by side (max 2, left and right),
  each with its own tab strip. Only the user splits; Sage never splits
  automatically (owner decision 2026-12-22).
- Editor tabs are File and Diff resources (plus Markdown files supporting an
  in-place or side-by-side live `Preview | Code` switch). Welcome may also
  open as a tab, at most once across both sides and never persisted to
  `workbench_tabs`. The separate Editor Settings tab is retired: all Sage
  and code-editing options (including User/Workspace scope, search, Modified
  filter, and live code preview) live in unified Surface Settings (`Editor`
  section; owner decision 2027-01-02, superseding 2026-12-22). A chat-launched
  review session may open at most one temporary, ephemeral Review tab that
  switches repositories cleanly and is never persisted to `workbench_tabs`
  (owner decision 2026-12-14).
- The title bar owns a three-level Surface / Agent / Editor window switch
  (owner decision 2026-12-22, replaces the two-mode toggle D0). Do not reopen
  this decision. Nothing leaves Agent or Editor until its Surface replacement
  works.
- Surface view is the hands-off level: the user starts work, sees every
  thread's outcome, and answers questions without steering an agent. It owns
  project navigation, the list of all threads, and unified Settings (owner
  decision 2026-12-22, extended 2027-01-02).
- Agent view: the left side lists only the open thread's chats; project and
  all-thread navigation live in Surface (owner decision 2026-12-22). The
  center is one or two concurrent Chat panes. The right pane (`Preview &
  artifacts`) focuses strictly on the chat’s Artifacts, in-app browser
  Preview, terminal tabs scoped to the chat’s project (Editor mode keeps the
  bottom terminal dock), and closable read-only Subagent tabs for that chat's
  subagents (`Settings -> Chats -> Threads` can route subagent rows to the
  center breadcrumb view instead; owner decision 2026-12-18). Changes and
  Files moved out of Agent's right pane into Editor (owner decision
  2027-01-02, superseding 2026-12-15): clicking `Changes`, edited files, or
  `Review in Editor` opens Editor with Source Control / Review and the
  originating chat attached; clicking `Files` opens Editor with Explorer
  focused and the companion chat minimized to its bottom-right pill. Every
  right-pane tab, pinned sites included, belongs to the chat it was opened in
  and shows only there (owner decision 2026-12-25). Overview is the lower half
  of the left side, under the open thread's chats: it is open on launch, stays
  beside an open right pane, and folds to its heading from that heading, from
  a click on the line above it, or with `Ctrl+Alt+O`. That line drags to share
  the height. Overview also shows the usage left of each provider the thread
  uses (owner decision 2026-12-24). There is no Explorer / Search / Git /
  Problems / Outline chrome in Agent mode.
- Editor view is a pure editor that follows RS Code's layout with Sage's
  fonts, colors, and icons: a menu bar in the title bar; Explorer, Search,
  Git, and Pull Request on the left tool rail; Outline and Timeline under the
  file tree in Explorer; Terminal and Output in the bottom panel (Problems
  joins it once a diagnostics backend is admitted); and a status bar.
  Extensions are not supported for now (owner decision 2026-12-22). Editor's
  Source Control rail always shows all Git changes (`Staged / Unstaged /
  Untracked`) without scope filters hiding staged files, and annotates mixed
  human + agent edits as `"You + <Agent>"` (owner decision 2027-01-02).
- Editor has no project/chat navigation and no persistent chat-as-primary.
  When entering Editor mode from an Agent chat (file link, `Files`, or
  `Changes` / turn review), a conditional `"Back to Agent"` control returns to
  the originating chat (owner decision 2026-12-15, label unified 2027-01-02).
  Only that one chat may show beside the code, during a review or not:
  docked in the right side bar (default when entering review on windows
  `>= 860px`), as a floating card, or as a minimized pill (default on windows
  `< 860px` or when jumping via `Files`). It is always dismissible and never a
  center tab or chat list (owner decision 2026-12-22, docking default
  2027-01-02).
- Files, diffs, and previews opened in Agent are the same workbench
  resources as Editor mode.
- Agent edits appear inside the originating Chat as a bounded file summary.
- Selecting a changed file opens a per-file Diff or Review tab in Editor.
  Editor mode admits at most one temporary Review tab for an active
  chat-launched review session (`This turn / This chat / All Git` scope) that
  switches repositories cleanly (owner decision 2026-12-14); no `review` tab
  kind is ever persisted to `workbench_tabs`. Code review in Sage is not
  another GitHub: never approve, merge, or resolve review threads in Sage
  (PR state, CI, and review decision stay read-only via `gh pr view`).
- Explorer and Source Control follow the active File or Diff resource.
- ACP is the first-class agent protocol.
- Select harness first; derive models from that harness.
- Harnesses run out of process.
- Rust and SQLite own durable truth.
- `apps/sage-gpui` (pure-Rust GPUI) owns disposable rendering state only.
- Git CLI will be the sole production Git backend.
- Workspace and Git file walks admit at most 200k files. UI lists stay
  capped (Explorer 500, Search 500 matches, Git changes 300). Skip `.git`
  and `node_modules`. Native walks stream and fail closed; they do not ship
  200k paths to the UI.
- Worktrees are optional and never the project model.
- Heavy inactive views must unmount or sleep.

## Working rules

- Use one active production-code writer per checkout.
- Do not overwrite changes from another task.
- Keep production modules focused and ordinarily below 400 non-comment lines.
- Check every user-visible change live in the compiled GPUI desktop app
  (`cargo run -p sage-gpui --bin sage-gpui` or the built `sage-gpui` binary)
  against real workspace/backend data.
- Use-test every rendered UI element, popover, menu, modal, or interaction you
  add or modify interactively in the rendered app before handing off — unit
  tests alone are never sufficient. Click, hover, and open every popover, menu,
  and visual state at both desktop and narrow widths; verify there is no
  ancestor clipping or viewport overflow, check icon/text alignment, typography
  parity, and Dark/Light theme contrast, and visually inspect screenshots of the
  rendered result.
- Add tests for changed behavior. In new or rewritten tests, do not mock
  Sage's own modules; drive real crates and boundaries.
- Include multi-state and lifecycle regression checks beyond single-turn,
  first-call happy paths: verify multi-turn follow-up and active streaming
  states for transcript UI, repeat/second-call and cross-chat isolation for
  stateful backend leases or handles, cold-to-warm wake transitions, and
  lazy browser/diagram surfaces whenever a change touches those paths.
- Run `npm run check:policy` and `node scripts/rust-module-cycles.mjs` before
  handing off UI, runtime, or policy changes.
- Run Rust formatting, Clippy, `cargo deny check`, `cargo machete`, and tests
  when a Rust toolchain is available.
- Remove unused, dead, or bloated code in every seam you touch; never leave parallel/orphaned implementations behind.
- Do not add dependencies without documenting size and runtime impact.
- Do not reintroduce Tauri, WebView2, wry, or tao dependencies.
- Never allow untrusted SVGs or browser scripts to read arbitrary local files,
  UNC paths, or expose saved passwords to agent prompts/logs.
- Do not branch protocol behavior on harness names outside curated installation
  metadata.
- Never introduce unbounded queues, scans, terminal buffers, transcripts, or
  frontend lists.

## Testing policy (contracts only)

- **Default to black-box contract tests, not white-box unit tests.**
  Put Rust tests in `crates/<crate>/tests/` driving the crate's public API.
  Do NOT add inline `#[cfg(test)] mod tests` to production files unless testing
  a pure, stateless parser/algorithm with no public seam.
- **Keep tests lean (<30% of touched production lines):** Every seam we write
  or rewrite must keep test code strictly minimal and contract-focused. When
  rewriting or moving a file/function, prune redundant or low-signal tests and
  keep only the crucial contract tests.
- **Test only observable contracts:**
  1. Public API / IPC command inputs → outputs & emitted events
  2. SQLite schema, migration, transaction, and persistence invariants
  3. Wire/protocol translation (add a case to existing fixture tables rather than new test files)
  4. Security, bounds/caps, and regression bugs (1 focused reproducer per bug)
- **Do NOT test:** private helpers, struct construction, serde derive round-trips,
  trivial getters/delegators, or every `if` branch separately.
- **Table-driven & harness-first:** Reuse the crate's existing test harness/sim.
  Pack edge-case variants into a single table-driven loop instead of copy-pasting
  separate `#[test]` functions.
- **Refactor test:** Before finishing, delete any new test that would fail solely
  because private internals were reorganized while preserving external behavior.
- **State the contracts first:** In your plan/handoff, list the 1–3 contracts
  each new test locks in (1 line each). If you can't name a contract, delete the test.

## Default engineering flow

- Apply the implicit `engineering-workflow` skill to software work; the user
  does not need to invoke individual skills.
- These skills are optional local tooling. When they are not installed (for
  example in a cloud agent environment), follow the same stages using this
  file and the issue as the spec, and do not stop to ask for the skills. An
  agent-ready issue (status:ready, with Goal, Files to touch, Acceptance checks
  and Gates) starts at `implement`.
- Use the main flow as an index, entering at the earliest unresolved stage:
  `grill-with-docs` -> `to-spec` -> `to-tickets` -> `implement`, with `tdd`
  driving implementation and `code-review` closing it out.
- Scale the flow to the task. A small settled change may start at `tdd`; an
  agent-ready ticket starts at `implement`; a review request starts at
  `code-review`.
- Use `wayfinder` before the main flow only when the route is too uncertain or
  too large for one working session.
- Do not publish tracker artifacts, commit, push, or mutate external systems
  unless the user authorizes that action.

## Change handoff

Report:

- outcome;
- files and boundaries changed;
- tests and exact commands run;
- performance or bundle impact;
- known limitations;
- suggested review hotspots.

## Working from issues

Agent work is tracked as GitHub issues and shown on the project board.
Status labels are the source of truth for where a ticket stands:

- `status:ready`: specified and free to pick up.
- `status:in-progress`: an agent is working on it. Set this when you start.
- `status:in-review`: a PR is open. Link it with `Closes #<issue>` in the
  PR body.
- `status:blocked`: waiting on another PR or ticket; say which in a comment.

Owner labels say who does the work (`codex`, `claude`). `needs-owner` means
the maintainer must decide or act. `needs-real-app-test` means the change
must be checked in the running desktop app before merge.

When you take a ticket:

- Stay within the files the ticket lists. If the fix needs files outside
  that list, comment on the issue before widening the change.
- Open the PR as a draft, run the gates the ticket lists, and paste the
  exact commands and results into the PR.
- Mark the PR ready only when every acceptance check has evidence.
- Comment on the issue with what you delivered, what you could not verify,
  and any follow-up. Do not close the issue yourself; merging the PR does.
- Tests must lock in real behaviour: an input and its expected output, or a
  bug that stays fixed. Do not add tests that only check mocks, restate the
  implementation or snapshot trivial markup. Never skip, delete or loosen a
  test, or add retries, to make a gate pass.
