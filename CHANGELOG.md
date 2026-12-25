# Changelog

All notable changes to Sage are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and Sage uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Change, clear, or reset any shortcut in Settings > Keyboard Shortcuts. It warns when another command already uses the keys, counts at once, and stays after a restart, also when a new command of Sage would use the same keys. Keys that text fields or the system need can't be taken. Voice dictation is a command too and can get a shortcut.
- Surface level beside Agent and Editor in the title bar, with a rail for Now, Threads, Projects, Recents, and Apps. `Ctrl/Cmd+1`, `2`, `3` now open Surface, Agent, and Editor.
- Threads page in Surface: every thread across projects with its subagents, latest update, and status, plus search, filters, Done and Reopen, and a row menu. Mark all as done empties the Inbox of finished threads, with Undo.
- Peek on the Threads page: `Space` opens a thread beside the list to answer its question, read its latest result and changed files, and reply without opening the chat.
- Unread mark, Rename, and Move to project on the Threads and Recents pages. A thread that has run in a project stays there, and a move takes the side threads along.
- Archive, Undo, Restore, and Delete take the whole thread with its side threads and forks. The Archive shows one row per thread.
- Threads page: sort by date created and show only threads with a pull request. Peek shows the branch, the agent, the age, and the linked pull requests.
- Board on the Threads page: columns by status or by project. Drag a card to Done or back, or use `Shift` with an arrow key.
- Saved views on the Threads page: name the current filters and layout, bring them back later, and rename them. Saving under a name that is already used asks before it replaces the old view.
- Turn Notifications work: when they are on, Sage says when a turn finishes, fails or is stopped in a chat that is not on screen, with a button that opens it. When Sage is not the window in front, Windows shows it too. They are off unless you turn them on.
- Outline beside long chats, in Agent and in the chat beside the code: one mark for each loaded request once there are five. The tooltip shows the request, a click goes there, and Settings can turn it off.
- Idle Model Unload in Settings > Voice works: after a dictation the speech model stays loaded for the chosen time, five minutes unless you change it, so the next dictation starts faster. `Immediate` frees its memory at once, as before. The microphone is closed in between.
- Hover Overview works again: resting on a chat in Agent's sidebar shows its title, status, agent and latest result.
- Side threads in Agent: `New side thread` in the sidebar starts a separate chat inside the open thread. It starts with the main chat's access choice, is kept like any other chat, and returns to its thread when it is restored from the Archive. Links lead from the main chat to its side threads and back.
- Subagents under the reply that started them: one group with how many are done, and a row for each. A subagent opened in the chat's place shows its name, computer, and result, with `Message parent` and `Open as chat`.
- Find and replace in the Editor: `Ctrl/Cmd+F` finds and `Ctrl+H` replaces, with Match Case, Match Whole Word, and Use Regular Expression, where `$1` stands for the first group. `F3` and `Shift+F3` go to the next and previous match.
- Replace in files from the Editor's Search: each result shows the new text before anything changes, one result, one file, or all of them can be replaced, and Undo puts the files back. Files with unsaved changes and files that changed since the search are skipped and named.
- Search in the Editor lists every match, not only one per line, and a match, a file, or all results can be left out of the list or folded. The results show as a list or as a folder tree, where a whole folder can also be replaced or left out. `Ctrl/Cmd+Shift+F` opens it.
- Source Control in the Editor has a new look: sections for repositories and changes, new files listed with the other changes, a commit message of several lines (`Ctrl/Cmd+Enter` commits), and one main button that commits, or publishes, pushes or pulls when nothing changed. Discarding a folder can also move its new files to the Trash. A file with unsaved text is not discarded, and a typed message stays with its repository.
- Pull Request in the Editor's left bar and View menu: the title, state, checks and review of the open branch's pull request on GitHub, and who wrote it. Below are the files it changes; a click opens the change in a tab. Sage only reads it.
- Source Control marks each changed file with the agent that edited it, and the Editor's status bar says which agent is working in the open project; a click opens its thread.
- The branch in the Editor's status bar opens a branch picker: find and switch, type a new name to create it, create a branch from any other one, delete a merged one, or open the worktree that uses it.
- Branches and stashes under each repository in Source Control: switch the branch, stash all changes with a message, and apply, pop or drop a stash. Dropping one asks first.
- Mark as Resolved for a conflict solved by hand in Source Control. Taking one side of a conflict also works after a stash and asks before it replaces text written by hand, which goes to the Trash or Recycle Bin.
- Graph in the Editor's Source Control: the commits of all branches with their lines, branches, and tags, also in long histories. A click on a commit lists its files, and a click on a file shows what the commit changed in it. A right-click copies the commit's ID or title. Fetch, Pull, Push, and Refresh are in its heading.
- The arrow beside Commit in Source Control amends the last commit, or commits and then pushes or syncs. More Actions can sync and undo the last commit. A commit that is already pushed stays as it is, and aborting a merge or rebase asks first. During a merge the commit box holds the message Git prepared, and Commit Merge uses it also when you click before it is shown.
- Worktrees in the Editor's Source Control: the list shows the branch of each and the agent that works there. Open one like any folder, start a thread in it, or create one with its own branch. The message about a new one has the buttons Open Worktree and New Thread There. Sage deletes a worktree only when nothing in it can be lost and no open thread, terminal or file uses it, and names changes that are not committed in the question before.
- Settings in the Editor as one searchable list with a sign on changed options and a reset. New options: Auto Save, side by side diffs, a side bar on the left or right, a compact activity bar, relative line numbers, commit all changes when nothing is staged, and ask before a sync. A project can have its own values.
- Customize Layout in the Editor: a button in the title bar, a row in View > Appearance and a command open one list that shows and hides the side bar, the panel, the chat, the breadcrumbs and the status bar, and moves the side bar. It stays open while you change things.
- Choose the line ending, the indentation, the encoding and the language of the open file in the Editor's status bar or from the Command Palette.
- Open and save files in UTF-8 with BOM, UTF-16 LE and Western (Windows 1252). Text that an encoding cannot hold is never written.
- Clone a Git repository from the Welcome page, the File menu or the Command Palette, with its progress and Cancel. Git signs in by itself, Sage keeps no password, and an existing folder is never touched.
- Welcome page in Editor (Help > Welcome): new file, open folder, clone, recent folders. It opens by itself when Sage starts with no file open, unless you switch that off on the page. The first setup is now under Help > Set Up Sage.
- One search place at every level: `Ctrl/Cmd+P` opens in the notch with recent files and threads. Add `:12` to a name to go to a line, or start with `>` for every command that works at this place with its shortcut (`Ctrl/Cmd+Shift+P` or `F1`, the last used first), `:` for a line of the open file (`Ctrl/Cmd+G`), `@` for its symbols (`Ctrl/Cmd+Shift+O`), `%` for the text of all files, and `?` for the list. File search now matches parts of a name and puts recent files first.
- "Continue in Surface": start a new thread from a chat with a summary of it that you can edit.
- In a chat: pin its first request under the header, a card that leads finished changes to the review in Editor, and Reopen and Continue in Surface under a completed thread.
- Output tab in the Editor's bottom panel (`Ctrl/Cmd+Shift+U`): the Git commands Sage runs, with their folder and time. Passwords and tokens in addresses and headers and commit messages are hidden, and nothing is saved to disk.
- Menus in the Editor's title bar: File, Edit, Selection, View, Go, Terminal, and Help, opened with the mouse or `F10`, and buttons that show or hide the side bar and the panel. Narrow windows show one menu button.
- New Untitled Text File in the Editor (`Ctrl/Cmd+N`): type first and choose the place later. In Surface and Agent the keys still start a chat, and in the Editor New Chat is in the command list. The text stays without saving, also after you switch the project, quit Sage, or it crashes. Save As (`Ctrl/Cmd+Shift+S`) writes the open file to a new place in the project and asks before it replaces a file.
- More commands in the Editor's menus and the command list: Save All, Reopen Closed Tab (`Ctrl/Cmd+Shift+T`), Close Other, Saved, or All Tabs, Auto Save, Replace in Files (`Ctrl/Cmd+Shift+H`), Word Wrap (`Alt+Z`), Breadcrumbs, larger and smaller code, and Run Selected Text, which sends the selected code to the terminal.
- The first request of the chat a file came from, on a card over the code: the quote button beside the tabs shows and hides it. If the chat waits for you, the card shows the question and `Answer` leads there. It is the same pin as in the chat.
- The chat a file came from can stand beside the code: `Ctrl/Cmd+Alt+B`, a button in the title bar, or View. It is the full chat with its messages, requests, and composer, docked at the right, floating, or a small pill, and it also replaces the short summary shown during a review.
- A line comment on a diff moves with its code when the file changes while it is written. If that code is gone, the comment says so and sends the lines it was about.
- A file's changes in the Editor: unchanged lines fold into "N hidden lines", `Alt+F5` and `Shift+Alt+F5` step through the changes, and each change can be staged, unstaged, or undone on its own.
- Side by side, "No newline at end of file" stands only on the side it is about, and the changed words beside it are marked. The Timeline of a file that was just renamed shows the commits under its old name.
- The Diff tab shows code colors, a sign for each changed line side by side, and a button that discards the file's unstaged changes after a question. Its buttons moved to the right end of the tab strip, and the line below shows the file's path.
- A click on the colored bar beside a changed line of an open file, or `Alt+F5` and `Shift+Alt+F5`, opens a small view of that change with its old and new lines. It can stage or undo the change and go to the next one.
- An open file that is read again after it changed on disk keeps its cursor, its selection and its place instead of jumping to the top, also when lines above it were added or removed.
- An open file that was deleted outside Sage says so, keeps its text, and can be written again. A file with unsaved text says at once when it was deleted or changed outside, not only when it is saved.
- A click on a match in the Editor's Search shows it and keeps the keyboard in the list, so `Delete` leaves out the match and no longer deletes text in the file. A double click or `Enter` goes into the file.
- Go to Line and the jumps to a match or a commit's line show it in the middle of the code. After `Delete` in the Editor's search the keyboard stays in the list. A taken name or a missing file is explained in plain words.
- Files with mixed line endings open in the Editor, and every line keeps its own. The status bar says `Mixed`; choosing `LF` or `CRLF` there makes them all the same.
- The Editor's bottom panel keeps its height after a restart, and a double click on the side bar's edge gives it its first width back.
- `This turn` and `This chat` in Changes and in the Editor's review still show what the chat changed in a file after the agent commits it, also when someone changes the file later or another branch is open. New files that Git doesn't track yet show how many lines they have.
- The wide view of Changes opens a file at its first line, and going back shows the list where the file is.
- A review started from a chat has one Review tab that goes from file to file, instead of one Diff tab per file. Its bar stands under the tabs: this turn, this chat or all Git changes, previous and next file, where the chat stands, and Done, which closes the tab. The More menu has the same choices for narrow windows.
- Native Antigravity CLI (`agy acp`) harness integration with generic Standard ACP upgrades (`session/load`, `session/resume`, dynamic `configOptions`/`modes`, `elicitation/create`, bounded `fs/read_text_file`, mid-turn steering, streaming coalescing, and usage/quota reporting).
- Interactive all-harness Progress timeline in the chat Overview surface with live step status and compact transcript chip.
- Live real-time editorial built-in artifacts (`sage_create_artifact`, `sage_patch_artifact`, `sage_update_artifact`) across harnesses with Markdown, Mermaid diagram, and sandboxed HTML previews.
- Agent right-pane multi-file `Changes` review lens with 1-click handoff to scoped Editor Source Control, diff review stepper, inline diff comments, and dismissible Editor review chat popover.
- CI supply-chain hardening: SHA-pinned GitHub Actions, `persist-credentials: false`, Dependabot automation, `cargo-deny` license allow-list, Linux Playwright smoke lane, and `npm ci --dry-run` lockfile sync gate.
- Open-source governance and documentation: `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, `.github/CODEOWNERS`, `CHANGELOG.md`, and `docs/architecture.md`.
- A list of terminals in the Editor's bottom panel, and a menu to open a terminal with another shell. Rename and reorder them with the mouse, the keyboard, or the command list. ``Ctrl+Shift+` `` opens a new one.
- In the Editor's Explorer: Copy and Paste a file (`Ctrl/Cmd+C`, `Ctrl/Cmd+V`), also into another folder of the project, and Select for Compare to see the differences between any two files.
- The Editor's file tree scrolls while a file is held at its upper or lower edge, and the name of a dragged file or tab stands beside the pointer.
- In a folder without Git, open files follow the disk when you come back to Sage. Unsaved text of another folder is counted right after a restart, and quitting asks about it. A save that adds the last line leaves the cursor where it is, and a failed sign-in to a Git server says what to do.
- In the Editor: Open in Integrated Terminal, Add to Chat, and keys for Copy Path (`Shift+Alt+C`) and Reveal in Folder (`Shift+Alt+R`) in the right-click menu of a file, the symbol at the cursor in the path above the code, and a button in the status bar that syncs or publishes the branch and shows how far it is behind and ahead.
- Edit a waiting message: the pencil puts it back into the message box with its images and Plan mode.
- "Open in Editor" in a chat's header: opens the review of the latest answer that changed files, or the Editor when there is none.

### Changed

- In Editor, `Ctrl/Cmd+Shift+E` shows the Explorer; `Ctrl/Cmd+2` goes to Agent. `Ctrl/Cmd+O` opens a folder. The Command Palette also has Open Keyboard Shortcuts and Toggle Inline View, and the Settings tab has a button for the shortcuts.
- Code lines in the Editor are `20px` high at the standard size, as in changes. A line height you chose stays. Comments are gray in the light theme too.
- The count of threads that need an answer stands left of the shortcut in the title bar's search field.
- Waiting messages stand in rows above the message box, not at the end of the chat.
- Messages, requests and the message box of a chat have the same width and line up.
- A card on the Threads board shows the mark of its project, and a long project name no longer hides the computer's name.
- Source Control starts fewer Git programs for a commit, a fetch, pull or push, a new branch, and Continue or Abort. Committing a merge starts about half as many.
- Each project has its own letter and color in Projects and in the project menu, worked out from its name.
- Changes in Agent is one list: a file opens its changes under its own row, and a second click folds it. In the wide view the list stays beside the changes, which now fill the full height. The shown file stays open when other files join the list, except while Following latest opens the newest one.
- On Now, in the notch, and in Peek, a typed number only selects a lasting answer to a request, such as "Allow similar actions". `Enter` confirms it. Answers that count once still go out on the number alone.
- The Editor is closer to its design: denser Explorer rows with guide lines, larger icons in the side bar, tabs, and panel, code on the same background as its card, and tab titles in the color of the file's Git status. The page without an open file lists the most used commands with their keys, `Ln, Col` in the status bar opens Go to Line, and Keyboard Shortcuts and Output are in the menus.
- Settings > Keyboard Shortcuts lists every command with its keys and can be searched. Menus, tooltips and that page read the keys from the same list, so they always agree.
- Settings is a page in Surface instead of a pop-up, with a new Surface page for the sidebar, what Now shows, where a new thread opens, and request notices. In Editor, `Ctrl/Cmd+,` opens a tab with the editing options and a link to all settings.
- The Agent sidebar starts with the open thread: its name, status, computer, main chat, side threads, and a menu for each. The old list with its icon rail is gone: every thread is in Threads, Recents, and Projects in Surface. The title bar shows the project and the thread, and each chat header names the chat inside the thread.
- Raised minimum Node.js engine requirement to `>=22.13.0` and exact-pinned `mermaid` to `12.4.0`.
- Reconciled Windows bundle configuration (`src-tauri/tauri.windows.conf.json`) to target NSIS with SHA-256 package checksums.
- Finished plans are listed in Artifacts. A subagent in Overview shows its status, name, computer, and Stop on one line, and in the chat's place it has its facts under its name. The project menu on the first page opens below its button.
- The switches for project, device, agent, pull request, diff stats, timestamps, and status badges now change Threads, Recents, and Peek. There is a new one for the branch.
- Timeline of the open file under the files in Explorer: unsaved changes, the threads that edited it, and its commits. The Outline follows the text while you type and marks the symbol at the cursor.
- The Editor is made of cards: a 44px left bar joined to the side bar, the tabs and file, the panel, and a status bar below. Outline moved under the files in Explorer, the panel can fill the center, and the branch in the status bar opens Source Control.

### Fixed

- Files that an agent changes through a terminal command now show in the chat, in Overview and in Changes, with their lines, like files it changes with its edit tool. This needs a Git repository. They are marked “by command”, Restore files leaves them as they are, and edits you make between two commands stay yours.
- Sage does not switch the branch under an agent that is working in the same folder, and says why. Other worktrees are free.
- Rewinding a chat asks first when its files changed and the agent cannot put them back, and says that they stay as they are. Before, Codex chats were rewound at the first click.
- When a rewind cannot restore the files, the message names the file that changed.
- Antigravity: after Sage stops a turn because a tool ran without approval, the next message is sent again instead of failing. The message names the tool.
- When you change the agent in a chat and come back, the first agent goes on in its old conversation and gets the messages it missed. Of files attached in those messages it gets only the names. An agent that is new to the chat says before you send that it will not know the earlier messages.
- An attached text file shows as a chip in the sent message; `Show full message` shows its content. Plan titles in Overview no longer show backticks.
- The agent menu can also pick an agent that lists no models.
- Attaching a file that may hold passwords or keys, such as `.env`, says so at the message box before you send.
- Antigravity: Plan mode no longer stops when the agent writes its own plan, and the plan shows with "Implement plan".
- Back and Forward find a chat again after it was moved to a project, such as one started with `Ctrl+N`.
- Undo to this point also puts the pictures of the message back into the message box.
- The ages on Now, Threads, and Recents go on while nothing else changes.
- The Explorer without a folder also offers Open Recent and Clone Repository, and the first page, before there is a thread, shows Sage's name instead of a search field.
- Agents and their tools are found when Sage starts from the desktop, also after an installer changed the search path on Windows. An outdated copy no longer hides a newer one, and Pi installed with pnpm on Linux works.
- Every agent, and the MCP servers it starts, gets all your environment variables, as in your terminal, so servers that need a key, a proxy, or a `${VARIABLE}` start. API keys set there may now be used and billed. Sage's own variables stay out, and custom agents no longer need a list of names in Settings. A native Codex on Windows starts without Node, and a changed Codex config folder counts at the next check.
- Sage no longer closes when a question from the agent is answered in your own words on its card, with `Enter` or with `Submit answer`.
- After an accepted plan, new messages and steps stand below the plan card and not above it.
- `Implement plan` says so when the chat is Read-only and the agent could not write files.
- The message `Please answer …` goes away once the question is answered.
- Small things: an empty chat shows `Ctrl+3` for the Editor instead of an empty key, and beside the code its last line fits. A switch that is off can be seen in the plus menu in light. A split shows the same part of the changes on both sides. A save that works takes the message of the failed one away. The whole search field in Settings takes a click.
- Stage All, Unstage All, and a commit with nothing staged work with more than 300 changed files, also those that the list does not show. Discard All stays off there and says what to do instead.
- With more than 300 changed files, Source Control still lists the files in conflict, and says that the filter searches only the files it lists. A commit or a branch switch that conflicts stop now says so in plain words.
- Source Control: `Ctrl/Cmd+Enter` during a conflict says that the conflicts come first. A commit in an unfinished rebase says that the rebase is open. A discard question on the last visible row scrolls into view. With several folders and more than 300 changes, a folder that is not listed no longer says "No changes.", and the question before an amend names staged files that are not listed.
- In Source Control, a click beside the files or into a question no longer moves the keyboard to the open file, where the next keys changed its text.
- A commit of everything says "Committed all changes", and Line Numbers in the Editor's View menu goes back to Relative after it was switched off.
- The Editor's side bar can be used without a mouse: `View: Show Explorer` and `View: Show Source Control` move the keyboard into the files or the changes. There arrows, `Home`, `End`, and `Enter` work, and `Escape` goes back to the text. After a file is staged, the keyboard goes to the next one.
- Screen readers get the Editor's side bar, open file, and changes at any time, not only right after they are drawn, and the names of the menus from File to Help.
- Changes side by side give both versions the same width and wrap long lines, so the new version is no longer cut off. While two files stand side by side, changes show inline.
- A comment typed in one of two copies of a changes tab stays when the copies become one again, by Join Both Sides or by dragging the tab.
- Save As is no longer offered for a picture, where it did nothing.
- Source Control, the Git colors, and the branch in the status bar no longer disappear while another program holds a changed file. Only that file's line counts are missing until the file is free.
- Conversation Width and Context & Quota Indicator in Settings change the chat again.
- "Up next" on Now and in the title bar says what each question asks.
- Stage, Unstage, and Discard in Source Control, also for all files at once, no longer fail when a file in the list was put back or staged a moment before.
- The commit box no longer offers the message of an older merge when that merge was finished outside Sage and another one started. Text you typed stays.
- Undo after Replace in files can be pressed again for files that could not be put back the first time.
- Source Control can commit again after a rebase that stopped at a conflict and was then finished.
- The model menu ticks only the chosen model, and its tabs stay in place when another agent is picked. The message box keeps a gray frame while an agent works. In Agent's Changes, the file names and line counts are right after the wide view closes.
- Several very large diagrams or SVG pictures in view at once no longer make a chat redraw without end.
- On Windows, saving a file, Replace in files, and its Undo no longer fail because something reads the file at that moment. Sage waits up to a second for it, and then says once and in plain words that another program uses the file.
- Discard of several new files in Source Control goes on when one of them is already deleted.
- Source Control: More Actions looks and works like the other menus, also with the arrow keys. A refused push says that the remote has newer commits, and Pull looks for them itself. `Escape` closes the question after a worktree could not be deleted, and the commit box stays in view in a low window.
- With several folders open, the branch picker and the list of modified files in an empty Editor name the folder.
- In the Editor, the keyboard stays in the file tree after a rename, and goes to the open file when a panel that filled the window closes. `Escape` answers the question before a discard with Cancel, and the `Up` and `Down` keys bring a cursor that was scrolled away back into view.
- Open Recent lists a folder once, tells folders with the same name apart, and says when a folder is gone. A file that could not be opened is read again once it changes or is opened again.
- A new chat or side thread starts with a model that has no thinking levels, also when the chat before it reported thinking as "off". Before, the message could not be sent.
- The floating chat in Editor grows while its agent waits for an answer, and the request scrolls in a small window, so its buttons no longer sit behind the message box. A request in the chat you see beside the code no longer drops down from the title bar as well.
- A comment on a line of a diff reads as your words and the place they belong to, in the message and in the thread's title.
- Open Folder on a folder that is already a project opens that project with its tabs, and no longer adds a second one.
- A choice in the Editor's Settings opens its list under the field, also with a click at its edge.
- Killing a terminal while you edit its name gives the keyboard to the next terminal, and a terminal command brings the Terminal tab forward when Output is shown.
- Fetch, pull, push and clone work when the GitHub command line tool (`gh auth setup-git`) signs Git in, and a helper for one host no longer turns off the others.
- Text you typed in the Editor and did not save is still there when Sage crashes or is stopped from outside. The file opens with it, marked as not saved.
- The cursor stays in the open file when you come back to Editor from Surface or Agent, and `Ctrl/Cmd+S` saves the open file from anywhere in Editor.
- Removing a project works right after an agent answered in it. Before, Sage asked to try again until the agent's program had ended.
- Git commands of an agent or another program fail far less often because Sage uses the same repository at that moment ("unable to write symref for HEAD", "index.lock: File exists"). Sage lets them finish first, and Source Control still follows when they never pause.
- A new branch is created and opened in one step, so nothing is left behind when your changes don't fit on it. Sage reads the repository only before and after its own Git work, and an error shows Git's reason.
- A stash, branch switch, pull, abort or discard that takes long is no longer stopped half way. Source Control says beside its title that Git is still working, and Sage asks before it quits meanwhile.
- Switching projects no longer moves a project's chats to the Archive when its data cannot be read.
- Opening an older chat that is not in the Inbox no longer jumps to another chat when its project reloads.
- Replace in the Editor no longer changes the wrong text when the file changed after the matches were found. Pressing Replace again moves on to the next match.
- Choosing another default agent, model, or effort counts for new chats only. An open chat keeps its agent, model, and access, also after a restart.
- Stop pressed while an agent is still starting now ends its answer too, and the next message starts its own answer. Notices such as "The agent did not stop, so Sage ended it" go away with the next message.
- A question that Codex asks while it goes on working shows as a question card with its choices, and the chat says that it needs input. Before, it was hidden in the folded steps.
- A message typed in Plan mode reaches an agent that is already planning, instead of waiting until its turn ends.
- After you change the model in a chat, a message typed while the agent works reaches it again, and Codex usage is counted under the model that ran.
- Changing the agent to Codex on Windows no longer picks Workspace edits when Codex can't edit files in that mode. It picks Auto-accept edits, where Codex asks before each edit.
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
- A question from Pi waits until it is answered. Before, it vanished after 60 seconds and Pi went on without the command.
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
- Branches, commits, and fetches made in a terminal show up in Sage right away, also in a worktree. Before, Linux and macOS, and worktrees on Windows, waited for a file change or for Sage to get the focus.

## [0.1.0] - Initial Architecture Milestone

### Added

- Two-mode Agent / Editor desktop workbench built on Rust, SQLite (WAL), Tauri 2, React 19, Zustand, and CodeMirror 6.
- Out-of-process harness execution and discovery for Claude Code, Codex, OpenCode (ACP), Pi, and user-configured Custom ACP harnesses with OS process containment.
- Pure Editor mode with Explorer, Search & Replace, Git Source Control (via system `git` CLI), Syntax Outline, Quick Open, per-file Diff tabs, Settings tab, and integrated PTY terminal dock.
- Offline voice dictation worker (`crates/sage-voice`) and in-app WebView2 browser preview on Windows.
