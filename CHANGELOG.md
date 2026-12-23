# Changelog

All notable changes to Sage are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and Sage uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Surface level beside Agent and Editor in the title bar, with a rail for Now, Threads, Projects, Recents, and Apps. `Ctrl/Cmd+1`, `2`, `3` now open Surface, Agent, and Editor.
- Threads page in Surface: every thread across projects with its subagents, latest update, and status, plus search, filters, Done and Reopen, and a row menu. Mark all as done empties the Inbox of finished threads, with Undo.
- Peek on the Threads page: `Space` opens a thread beside the list to answer its question, read its latest result and changed files, and reply without opening the chat.
- Unread mark, Rename, and Move to project on the Threads and Recents pages. A thread that has run in a project stays there, and a move takes the side threads along.
- Archive, Undo, Restore, and Delete take the whole thread with its side threads and forks. The Archive shows one row per thread.
- Threads page: sort by date created and show only threads with a pull request. Peek shows the branch, the agent, the age, and the linked pull requests.
- Board on the Threads page: columns by status or by project. Drag a card to Done or back, or use `Shift` with an arrow key.
- Saved views on the Threads page: name the current filters and layout, and bring them back later.
- Side threads in Agent: `New side thread` in the sidebar starts a separate chat inside the open thread. It starts with the main chat's access choice, is kept like any other chat, and returns to its thread when it is restored from the Archive. Links lead from the main chat to its side threads and back.
- Subagents under the reply that started them: one group with how many are done, and a row for each. A subagent opened in the chat's place shows its name, computer, and result, with `Message parent` and `Open as chat`.
- "Continue in Surface": start a new thread from a chat with a summary of it that you can edit.
- In a chat: pin its first request under the header, a card that leads finished changes to the review in Editor, and Reopen and Continue in Surface under a completed thread.
- Native Antigravity CLI (`agy acp`) harness integration with generic Standard ACP upgrades (`session/load`, `session/resume`, dynamic `configOptions`/`modes`, `elicitation/create`, bounded `fs/read_text_file`, mid-turn steering, streaming coalescing, and usage/quota reporting).
- Interactive all-harness Progress timeline in the chat Overview surface with live step status and compact transcript chip.
- Live real-time editorial built-in artifacts (`sage_create_artifact`, `sage_patch_artifact`, `sage_update_artifact`) across harnesses with Markdown, Mermaid diagram, and sandboxed HTML previews.
- Agent right-pane multi-file `Changes` review lens with 1-click handoff to scoped Editor Source Control, diff review stepper, inline diff comments, and dismissible Editor review chat popover.
- CI supply-chain hardening: SHA-pinned GitHub Actions, `persist-credentials: false`, Dependabot automation, `cargo-deny` license allow-list, Linux Playwright smoke lane, and `npm ci --dry-run` lockfile sync gate.
- Open-source governance and documentation: `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, `.github/CODEOWNERS`, `CHANGELOG.md`, and `docs/architecture.md`.

### Changed

- On Now, in the notch, and in Peek, a typed number only selects a lasting answer to a request, such as "Allow similar actions". `Enter` confirms it. Answers that count once still go out on the number alone.
- Settings is a page in Surface instead of a pop-up, with a new Surface page for the sidebar, what Now shows, where a new thread opens, and request notices. In Editor, `Ctrl/Cmd+,` opens a tab with the editing options and a link to all settings.
- The Agent sidebar starts with the open thread: its name, status, computer, main chat, side threads, and a menu for each. The old list with its icon rail is gone: every thread is in Threads, Recents, and Projects in Surface. The title bar shows the project and the thread, and each chat header names the chat inside the thread.
- Raised minimum Node.js engine requirement to `>=22.13.0` and exact-pinned `mermaid` to `12.4.0`.
- Reconciled Windows bundle configuration (`src-tauri/tauri.windows.conf.json`) to target NSIS with SHA-256 package checksums.
- Finished plans are listed in Artifacts. A subagent in Overview shows its status, name, computer, and Stop on one line, and in the chat's place it has its facts under its name. The project menu on the first page opens below its button.
- The switches for project, device, agent, pull request, diff stats, timestamps, and status badges now change Threads, Recents, and Peek. There is a new one for the branch.

### Fixed

- Switching projects no longer moves a project's chats to the Archive when its data cannot be read.
- Opening an older chat that is not in the Inbox no longer jumps to another chat when its project reloads.
- Replace in the Editor no longer changes the wrong text when the file changed after the matches were found. Pressing Replace again moves on to the next match.
- Choosing another default agent, model, or effort counts for new chats only. An open chat keeps its agent, model, and access, also after a restart.
- Stop pressed while an agent is still starting now ends its answer too, and the next message starts its own answer. Notices such as "The agent did not stop, so Sage ended it" go away with the next message.
- A Codex turn no longer ends with "Connection interrupted" when Codex deletes a file. The chat now names the deleted file.
- Threads shows a finished subagent as done instead of running, also after a restart.
- A chat counts as running while its Codex subagent still works, and Sage no longer closes an idle Codex under it.
- A subagent's saved text stays readable when its agent cannot answer, and one unanswered read no longer blocks the later ones.
- An open subagent no longer shows a working time of millions of minutes.
- A thread that finishes while it is open is no longer marked unread, and the notice about a changed access mode closes when the agent changes again.
- Now and Threads count a subagent that starts or ends while its thread or project is not open.
- When an agent stops, the tab of its subagent stops working too, and the chat, the tab, and Threads all say "Interrupted".
- A Sage subagent that is starting or could not start says so instead of "Unknown".
- Changing back to an agent that supports the access you chose restores that access and closes the notice about the change, also in the message box on Now. Plan mode hides the notice while it is on.
- A Claude subagent's report shows once when it repeats its last message.
- A chat started without a chosen model shows the model its agent runs after the first message, not only after a restart.
- Git status keeps working when a folder in the project was replaced by a link to another place. Stage all and Discard all leave out the files behind it and say how many.
- "This turn" in Changes also lists files the agent deleted.
- Retry sends a message that is only a picture with its picture, and a queued message that could not be sent comes back with its pictures.
- Going elsewhere while a new chat is being created no longer brings you back to it, and stopping it shows one notice.
- After "Continue in Surface", the project chosen before is back for the next new thread.
- `New side thread` opens the empty side thread again instead of making another one.
- The question before quitting follows the agents and says when they have finished.
- Stopping a turn no longer adds a notice that the agent sent something unreadable.
- "Reference in chat" is no longer offered for a picture, sound, or video, where it put encoded data in the message.
- A new chat with unsent text is listed in Threads, so it can be found again after a restart. It keeps its agent and model too. A first message that could not be sent is listed there at once, and on Now with a way to open it.
- Now shows a thread and its side thread as one entry.
- Changing the default agent no longer carries over the thinking level chosen for the agent before.
- A thread name that is too long is shortened instead of refused.
- A subagent the agent's own limits refused appears once as "Not started" with the reason, instead of not at all.
- A side thread whose first message could not be sent says "Not sent" in Threads and Agent, also after a restart, and counts in the number beside Now.
- A Pi chat can be forked from an earlier answer after a message was refused. When that is not possible, Sage says why.
- When the chosen model no longer exists, the chat says so instead of a general start error.
- A file or folder behind a link that leads outside the project says so when it is opened, moved to the trash, or changed in Git.
- A picture sent while Codex, Claude, or Pi is working reaches the agent and shows under its message. Before, only the text was sent.
- Retry sends the pictures of a message again, also with "Undo to this point". When Sage only has a smaller copy of a picture left, it says so and sends nothing.
- A subagent that is open while its agent restarts keeps its messages. When there is no copy of them, the tab says so in plain words.
- Settings, Chats highlights the agent whose models the title model list shows.

## [0.1.0] - Initial Architecture Milestone

### Added

- Two-mode Agent / Editor desktop workbench built on Rust, SQLite (WAL), Tauri 2, React 19, Zustand, and CodeMirror 6.
- Out-of-process harness execution and discovery for Claude Code, Codex, OpenCode (ACP), Pi, and user-configured Custom ACP harnesses with OS process containment.
- Pure Editor mode with Explorer, Search & Replace, Git Source Control (via system `git` CLI), Syntax Outline, Quick Open, per-file Diff tabs, Settings tab, and integrated PTY terminal dock.
- Offline voice dictation worker (`crates/sage-voice`) and in-app WebView2 browser preview on Windows.
