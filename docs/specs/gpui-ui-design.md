# Sage GPUI — `sage-ui-refresh` 1:1 Design & Zero-Gap Implementation Specification

| Metadata | Value |
|---|---|
| **Status** | Locked to `sage-ui-refresh` (`canvas.json` + `4-building-blocks/{App,ChatPane,RightPane}.dc.html`) |
| **Branch** | `feat/gpui-migration` (based on `origin/main` @ `33378052b`) |
| **Target Shell** | `apps/sage-gpui` (pure-Rust GPUI + `gpui-component` + `alacritty_terminal` + `merman`/`resvg` + Lazy CEF OSR sidecar) |
| **Font Stack** | `"Segoe UI Variable Text", "Segoe UI", Inter, sans-serif` · `"JetBrains Mono", Consolas, monospace` |
| **Board Coverage** | 100% of `sage-ui-refresh` (`C01–C18` Chat & Composer, `R01–R12` Right Pane) + Editor Mode + Direct-VT Terminal + Unified Settings + Lazy CEF Browser |

---

## 1. Exact Design Tokens (`apps/sage-gpui/src/theme.rs`)

Extracted verbatim from `sage-ui-refresh/4-building-blocks/*.dc.html` (Dark) and `origin/main:src/styles/global.css` (Light):

| Semantic Token | Dark (`sage-ui-refresh`) | Light (`origin/main`) | Usage |
|---|---:|---:|---|
| `window` (outer tray) | `#161615` | `#F4F4F6` | Window chrome, TitleBar (`40px`), Surface rail (`48px`), Sidebar tray, `8px` gutters |
| `card` (inset panel) | `#1B1B1A` | `#FFFFFF` | Floating `10px`-rounded ChatPane, RightPane, Editor, Terminal, Settings cards (`border: 1px solid hairline`) |
| `subcard` | `#201F1E` | `#F7F7F9` | `Files edited in this turn`, `Shell` output, `Queued messages` drawer, `New tab` tool tiles |
| `composer` / `input` | `#232321` | `#FFFFFF` | `24px`-rounded Composer pill, inline rename input, Approval card, URL pill, inline diff comment |
| `popover` | `#262624` | `#FFFFFF` | Unified popover surface (`10–16px` radius, `0 18px 44px rgba(0,0,0,.6)` shadow): Overview, `+`, `/`, `@`, Model, Context, Access, Scope, View options, Browser menu, Find in chat, Context menus |
| `submenu` | `#2D2D2B` | `#F4F4F6` | Nested menus (`Group By`, `Decorations`) |
| `row_selected` | `#2B2B29` | `#E6E8EE` | Active chat row, active tab pill, user message bubble (`14px` radius), Undo toast |
| `hairline` | `rgba(255,255,255,0.06)` | `rgba(17,17,20,0.08)` | Inset card border, subtle section dividers |
| `hairline_strong` | `rgba(255,255,255,0.10)` | `rgba(17,17,20,0.14)` | Popover & composer borders (`0.20` when composer focused) |
| `row_hover` | `rgba(255,255,255,0.05)` | `rgba(17,17,20,0.045)` | Hover rows (`0.07` active popover option, `0.09` active icon button) |
| `text_primary` | `#EEEDE6` | `#111114` | Warm alabaster headings, active labels, active round Send fill |
| `text_body` | `#DCDBD4` | `#22242A` | Assistant prose, menu labels, code default |
| `text_secondary` | `#B5B4AC` | `#3F424A` | Inactive rows, icons, metadata |
| `text_muted` | `#8F8E87` | `#5C606A` | Section headers, timestamps, descriptions |
| `text_placeholder` | `#86857E` | `#666A75` | Composer & search placeholders |
| `text_dim` / `disabled` | `#6C6B65` / `#53524D` | `#8E939E` | Line numbers, disabled buttons |
| `accent` | `#4C9DF3` | `#2563EB` | Active switches, checkmarks, spinners, unread dots, focus rings, search highlights, `Comment` CTA |
| `accent_text` | `#A6CFF9` | `#1D4ED8` | Links, Approval badge text, Overview badge text, `@mention` token text |
| `accent_surface` | `rgba(76,157,243,0.14)` | `#DBEAFE` | Approval badge, `@mention` token fill, active approval choice, newly-done highlight |
| `success` | `#7AAE66` | `#256D34` | Diff `+`, Done check-circle, completed progress steps (`rgba(122,174,102,0.13)` diff bg) |
| `danger` | `#EF6D67` | `#B82E2B` | Diff `−`, delete icon (`rgba(239,109,103,0.13)` diff bg, `#7C211F` remove confirm) |
| `brand_claude` | `#EB8A60` | `#C25124` | Claude Code icon & quota ring |
| `brand_codex` | `#75B4F7` | `#1D5FB8` | Codex icon & quota ring |
| `brand_antigravity` | `#A78BFA` | `#6441C4` | Antigravity icon & quota ring |
| `brand_pi` | `#B5B4AC` | `#256D34` | Pi harness icon |

### Shared Parts (`apps/sage-gpui/src/ui/`)

| Part | Use |
| --- | --- |
| `Status`, `status_label` | What a thread is doing, always an icon with its word: Needs input, Review, Running, Interrupted, Waiting, Done, Failed. |
| `Dialog` | A question with a suggested answer. Enter picks that answer, never one that stops or deletes something. Focus stays inside until it closes, Escape closes it, and focus returns. |
| `MenuRow`, `context_menu_surface`, `context_menu_separator`, `menu_separator`, `menu_caption` | Menus with one-line rows. `build` gives the `30px` row for menus that open from a button, `build_compact` the `24px` row for right-click menus. The attach, access and model menus keep their own rows and captions. |
| `section_heading` | `15px` SemiBold heading above a list or a group of cards. |
| `GROW_HEIGHT`, `GROW_WIDTH`, `SHRINK_WIDTH`, `SETTLE` | The springs for `with_spring`. `SETTLE` is for shrinking heights and anything that slides into place. |

"Reduce Motion" in Settings stops springs, spinners, pulses and the chat shimmer. When it is off, Sage follows the operating system's animation setting.

---

## 2. Exact Layout & Board-by-Board Spec

### A. Window Frame & TitleBar (`40px` — `App.dc.html`)
- **Left (`padding-left: 10px`, `gap: 2px`):** `Toggle Sidebar` (`Ctrl+B`, `30×30`), `Back` (`Alt+Left`), `Forward` (`Alt+Right`), plus `Search chats` (`Ctrl+K`) when sidebar is collapsed, then a folder icon with `project / thread` in Agent, or `2 chats` when split.
- **Left in Editor (`shell/editor_menus.rs`):** the Sage mark, then File, Edit, Selection, View, Go, Terminal, and Help. Below `1240px` they are one menu button. `Back` and `Forward` stand left of the notch from `1240px`, `Forward` from `860px`. `F10` opens the first menu, except in the terminal and a web page. Arrows move, `Enter` or `Space` picks, and Escape closes and gives the keyboard back. A command acts on what had the keyboard, else on the open file, and is dimmed when it cannot do anything there. View has Appearance and Editor Layout, whose rows are the split commands of the command list.
- **Right:** in Editor the buttons for the side bar (`Ctrl+B`) and the panel (`Ctrl+J`), from `860px`; `Notices` bell (`30×30`), `Toggle Files & preview` (`30×30`, with `6px` `#4C9DF3` dot when closed & resources exist — Agent mode only), **`[ Surface | Agent | Editor ]` level switch** (`Ctrl+1/2/3`, `padding: 2px`, `seg_active` filled `24px` pill), and native window controls (`44×40`).
- **Center, the notch (`shell/notch.rs`, every level):** one element for search and for requests that need an answer. It is drawn above the workspace and below dialogs.
  - **At rest:** `28px` high, `4px` from the top, `280px` wide from `1200px`, `200px` below, icon and count only below `900px`. It moves left when the buttons on the right need the room. The text opens Search threads (`Ctrl+K`) in Surface and Agent and Quick Open (`Ctrl+P`) in Editor. The count opens the inbox.
  - **New request:** `632px` wide, with the question, the command, and the first and last answer. When the text does not fit, Show all replaces the answer that allows it. It never takes focus and shrinks after 8 seconds unless the pointer is on it. On Now it stays closed, and a chat on screen is not counted.
  - **Opened (`Ctrl+I`, the count, or Show details):** the full text, every answer (`1`–`9`), a reply box, Open in Agent, and up to three more requests. Escape or an outside click shrinks it and keeps the typed text. It stays closed behind a dialog. When its request ends by itself it shrinks, and typed text goes to the chat.
  - **Search (`Ctrl+K`):** a `48px` field over recent threads or, once text is typed, threads whose title, project or messages match. Each row has status, title, project, harness mark and age, and a second line with the matching message. About six rows show, the rest scroll. `Up`/`Down` pick, `Enter` or a click opens the thread in Agent. `Tab` stays in the field. Escape or an outside click closes it, and an answer that can still be undone shows again. A request that arrives meanwhile only raises the count. Back returns to the page, file or pair of chats it was opened from, and unsent text stays in its chat.
  - **Go to file (`Ctrl+P`), commands (`Ctrl+Shift+P` or `F1`), line (`Ctrl+G`), symbol (`Ctrl+Shift+O`), every level:** a `30px` field with an accent border over `24px` rows, at most `330px` high. The first character chooses: none for up to 12 files and 5 threads, `>` for every command that works at this place, with its keys: the last 6 used first, then the rest by name, `:` for a line, `@` for the symbols of the open file with its unsaved changes, nested `14px` per level, `%` for the saved text of all files with up to 4 lines per file, `?` for the list. With no text it lists the open files, the previous one first, then 3 recent threads. `name:12` opens a file at a line. `Enter` before the files are found waits for them. The keyboard ends in the opened file. An `Enter` that is still held when the notch closes does nothing more. A command acts where the keyboard was, else on the open file, else on the window; Cut, Copy, Paste, Undo, Redo and Select All only where the keyboard was.
  - **Answered:** `430px` wide, with Undo for 4 seconds, then the answer is sent. If Sage closes first, the answer is sent and a typed instruction waits in the chat's text box. A request ignores answers for its first 350 ms.
- **Workspace Body:** `display: flex; gap: 8px; padding: 0 8px 8px 0;` on `#161615` tray. Every primary pane (`ChatPane`, `RightPane`, Editor canvas, Terminal dock) is a `10px`-rounded `#1B1B1A` inset card with `1px solid rgba(255,255,255,0.06)`.
- **Threads (Surface):** thread rows are `63px`, subagent rows `45px`. Columns are Thread, Subagents, Latest update, Status, and Updated; Subagents and Latest update drop out when the page is narrower than `820px`. `/` focuses search, arrows move, `Enter` opens, and Back returns to the same filters and scroll position. An unread thread has a medium-weight title with a `6px` accent dot after it, also in Recents; on the board the dot stands beside the age. A finished side thread counts too, and its row in the Agent sidebar has the same dot until it is opened. `Rename` and `Move to project` open inside the thread menu, with Back to the other commands; `Enter` saves a name and Escape leaves it. A thread moves with its side threads. One that has run in a project cannot move, and its row says so. On Inbox, Mark all as done (`Ctrl+Shift+D`, the button, or a row's menu) marks every finished and failed thread that is listed, never one that waits for an answer or runs. Undo brings back exactly those threads. The button beside the project filter sorts by last activity or date created and can show only threads with a pull request.
- **Projects, Recents, Archive, Apps (Surface):** one centered column, at most `780px`, under a `30px` title. Arrows move through the rows, `Enter` opens, right-click or `More` opens the menu. In a menu the arrows move, `Enter` picks, and `Escape` closes.
  - **Projects:** `77px` rows with thread, inbox, and running counts. A row opens Threads filtered to the project, or a new chat when it has none.
  - **Recents:** `67px` rows. Pinned threads, then the last `30` opened, then the way to the archive.
  - **Archive:** one row per thread, with the number of its chats after the project; search, Restore, Delete with a confirmation in the row that says how many chats go, and the link to bulk cleanup in Settings.
  - **Apps:** `122px` tiles, three in a row, two below `620px`. A tile opens the app in the browser beside the chat; its pin removes it.
- **Threads board (Surface):** columns by status or by project share the page width, at least `270px` each, and scroll sideways when they do not fit. Arrows move between cards and columns. A card can be dragged, or moved with `Shift` and an arrow, only to the column its thread belongs in once Done is switched, because the other statuses come from the agent. `Escape` cancels a drag. Saved views keep status, project, search text, the list or board layout, and the pull request filter under a name, at most 50. 
- **Peek (Surface):** `470px` wide over the right side of the Threads page, or the full page when the window is narrower than `860px`. `Space` or the eye button opens it, the arrows move to the next thread, `1` to `9` answer, `Enter` opens the full chat, and `Escape` closes it. On the board the arrows stay in the column, and the board scrolls sideways so the selected card is never behind Peek. The line under the title shows the status, project, computer, and branch, and ends with the name of the agent and the age. It lists at most six pull requests with their full title and the start of their description, which open the chat with the page in the browser beside it, and at most six changed files.


- **Before the first thread:** Agent and Editor are dimmed in the level switch and still open when clicked.

### Surface · Now
- **Content:** `1080px` wide, centered, `28px` side margins. Inbox left, `382px` column right (Running, Recent results). The columns stack when the page is narrower than `960px`. One running thread alone uses a `760px` page.
- **Inbox:** the same threads and number as Inbox on Threads: waiting requests, then new results and failures, then the ones already read, until each is marked done. One card (`14px` radius, `surface_elevated`), up to two edges behind it, up to three lines under "Up next"; a request says what it asks. A new request takes the front unless the card there is in use: under the pointer, focused, picked, or with an unsent reply. Leaving Now ends all but the unsent reply. `1`–`9` pick an answer unless a text box has focus. Answers in the first `350ms` are ignored, the tick shows for `150ms`, and Undo stays for 4 seconds. "Skip for now" moves the card to the back. A command or plan that does not fit offers "Show all" in place of the allowing answers until it is opened. A held key answers one card. When the front card changes by itself, a half-typed reply moves to that chat's text box and the numbers wait for the next click, Tab or Escape.
- **Since you left:** shown after 5 minutes away when something is new, until dismissed or reviewed.
- **Composer:** `744px` with the label "New thread". `Enter` sends and stays, `Ctrl+Enter` sends and opens the thread in Agent. When the chosen project or agent is no longer in Sage, a line above it says so until another one is chosen. With no threads yet, the page is only "What should we work on?", the composer and three starters.
- **Continue in Surface:** a chat's `···` menu in Agent opens Now with a `30px` row in the composer: branch icon, "Title · Summary + file", close. A click opens the summary to read and edit; an edited one says "Your summary". A long title is cut before "Summary". The old chat's agent and model are chosen; with another agent the row adds "Goes to Codex". After the send the composer has its own agent, model and access choice again. The summary holds the first request, the latest one with the messages sent during its answer, the last answer and up to 20 changed files. While it loads nothing is sent. If it fails, the row says why and offers "Try again" and "Write it yourself".

### B. Agent Sidebar (`256px`, up to `456px` — `agent/thread_sidebar.rs`)
- **Open thread:** thread title, status, computer, and agent mark over a hairline; then a `36px` `Main chat` row and a foldable `Side threads` list with `+`, or a `New side thread` row when there are none. Under the last reply a side thread links `Back to main chat`, and the main chat links to its side threads while the sidebar is hidden. Only chats of the open thread appear, and subagents stay in the transcript and Overview.
- **Thread menu:** a right click on the heading, or the `…` that shows on hover and keyboard focus, opens the same menu as the rows in Threads. In Agent its first entry is `Continue in Surface`. Side thread rows have the same menu for that chat, without `Pin` and `Mark as done`, which belong to the whole thread.
- **Hidden:** `Ctrl+B` or a click on the edge hides the sidebar completely, and the chat card takes its place. The keyboard moves to the composer. The edge drags to change the width.
- **Row details:** Settings → Appearance (`Project`, `Device`, `Pull Request`, `Harness`, `Diff Stats`, `Branch`) and Settings → Chats (`Timestamps`, `Status Badges`) choose what Threads, Recents, and Peek show about a thread. Without `Status Badges`, Failed, Interrupted, and Done still show.

### C. Chat & Composer (`C01–C18`, `ChatPane.dc.html` + `App.dc.html`)
- **44px Card Header:** When sidebar collapsed, shows `New chat` compose button; the chat's name inside its thread (`Main chat` or the side thread's title); in a split, thread status + title + computer; right side shows **`Overview` button with blue count badge** (`Ctrl+Alt+O`, `C13`), OR `Swap` + `Close` icons in 2-chat split (`C14`).
- **Pinned request:** the pin button beside Find shows the chat's first message in a `34px` strip under the header: pin icon, one line of `12px` text, close. The tooltip shows up to 1 KB of it. After a rewind of that message the pin waits for the next one. The pin lasts until Sage closes.
- **Finished work:** the edited files card lists its files at once when there are three or fewer. Below the newest turn, completed changes add a card with the Review status, "The change is ready for code review." and "Review in Editor". When the thread is done, "Reopen" and "Continue in Surface" stand there instead.
- **`Overview` Dialog (`360px`, `C13`):** `Progress` checklist, `Workspace tools` (`Changes`, `Files`, `Terminal`, `Plugins / MCP`), `Session` metadata + tool count pills (`Read`, `Edit`, `Shell`), `Changed files`, `Subagents`, and `Background tasks` with live `Stop`.
- **Find in Chat (`C12`, `Ctrl+F`):** Floating top-right `#262624` pill (`query | 2 of 5 | ↑ ↓ ×`) with `#4C9DF3` active match highlight.
- **New Chat Draft (`C01`):** Centered time-aware greeting (`Good evening.`), centered composer pill, `Work in [This computer] [Project] [branch]` chips below, and 3 rounded starter prompt pills.
- **Transcript (`max-width: 640px`):**
  - User message bubble (`#2B2B29`, `14px` radius; hover shows `Copy` + `Undo to this point`, `C10`).
  - `Worked 2m 14s ›` collapsible step rollup + unboxed `14px/23px` editorial prose (hover shows `Copy` + `···` → `Branch in new chat`, `C11`).
  - `Files edited in this turn` (`#201F1E`, `10px` radius) clickable rows opening per-file diffs; `Shell` command output card; native **Mermaid** GPU diagram cards; keyboard-numbered **Approval Card** (`1 Allow once` / `2 Allow similar commands` / `3 Deny` + alternative instruction input, `C09`).
  - **Subagents (`subagent_group.rs`):** one foldable `N subagents · x of y done` line under the reply, then a `30px` row for each: status, name, agent mark, computer, and result. A row opens in the right pane or in the chat's place, by the saved setting. In the chat's place it has a back arrow in the header, a `22px` name, `Message parent` (returns and focuses the composer), `Open as chat` for a subagent Sage runs, and a `48px` read-only footer.
- **Queued Messages Drawer (`C08`):** Docked seamlessly on top of composer (`14px 14px 0 0`, `#201F1E`) with `Send now`, `Edit`, `Delete`. A message still queued when Sage quits returns as `Queued · not sent` with its access mode (and `Plan`) and waits for `Send now`.
- **Composer Pill (`#232321`, `24px` radius, `max-width: 704px`, `C02–C07`, `C15–C18`):**
  - Attachment strip (`C16`: `64×64` image/file/uploading tiles with circular remove `×`, `150×64` `Pasted text · N lines` card) + inline context chip (`Comment · file:line ×`, `C02`).
  - Auto-grow text input capped at `132px` (`C17`) with `#4C9DF3` `@mention` highlight tokens.
  - Action row (`50px`): circular **`+`** (`C03` sectioned `Add / Modes / Tools / Plugins` popover + harness capability footer) · **Model pill** (`[Harness icon] Model Effort ▾`, `C06` popover with harness icon strip + top 2 learned models + `More models › Older models` + `Effort ›` + `Manage harnesses…`) · **Context donut** (`16×16` progress arc; hover/click opens `300px` color-bar breakdown `C18`) · spacer · circular **Mic** (`34×34`, `sage-voice`) · circular **Send (`↑`)** (`#EEEDE6` active) or **Stop (`■`)** when running (`C08`, `C15`).
  - **`/` Slash Commands (`C04`) & `@` File Mentions (`C05`)** popovers above composer.
  - **Under-Composer Row (`30px`):** Left = `Work in` chips (draft) or queue hint (busy); Right = **Access Mode pill (`🛡 Workspace edits ▾`, `C07`)** with 4-option approval menu.

### D. Right Pane — `Files & preview` (`440px` or Expanded — `R01–R12`, `RightPane.dc.html`)
- **44px Tab Strip:** Resource tabs (`Changes`, `<file>`, `<browser>`, `+ New tab`) + `Following latest` (`#4C9DF3`) + `Expand / Restore` (`R05`).
- **`Changes` (`R01–R05`):** `40px` bar (`This chat 3 ▾` scope menu [`This turn`, `This chat`, `Unstaged`, `Staged`], prev/next file, `+48 −12`, `Open in Editor`, `View options` sliders [`Single file / Stacked`, `Unified / Split`, `Show file list`, `Refresh`]); changed-file list + unified/split diff with **inline line comment box (`R04`)** sending context chip straight into composer (`Goes to the agent with line 118`). When Expanded (`R05`), switches to side-by-side Split Diff + `260px` file rail + centered floating `520px` `"Ask anything"` pill at bottom!
- **`File` Read-Only (`R06`):** `40px` header (path, `Read-only` lock badge, `Copy path`, `2 of 3` pager, `Open in Editor`) + syntax-highlighted preview.
- **`New tab` Launcher (`R07`):** `Search or enter a URL` input, 3-col `Tools` grid (`Changes`, `Files`, `Terminal`, `Artifacts`, `Browser tab`), `Suggested` localhost servers, `Background tasks`, `Active background chats` (`Jump`).
- **`Browser` (`R08–R11`, Lazy OS Chromium/Edge Headless CDP):** `42px` bar (`Back`, `Forward`, `Reload`, `Annotate`, pill URL bar, `⋮` Browser menu with Zoom `− 100% +`, `Find in page`, `Device toolbar`, `Copy URL`, `Open externally`, `Stop live engine`), optional `Find in page` bar (`R10`), optional `Device toolbar` (`390 × 844` + Rotate, `R11`), Pinned Apps, live GPU-rendered PNG viewport (`0 MB` idle when closed, zero bundled Chromium), and graceful bounded HTTP preview fallback.

### E. Editor Mode, Direct-VT Terminal & Unified Settings (Same `#161615` Tray + `10px` `#1B1B1A` Cards)
- **Pure Editor Mode:** `8px`-rounded cards with `4px` gaps: a `44px` left bar (`Explorer`, `Search`, `Source Control` with a change badge, `Settings`) joined to the side bar (`300px`, `200`–`420px`; files strictly skip `.git`, `node_modules`, `target`; `Outline` below the files); center Editor card with one or two sides, each with its own `File | Diff | Settings | Review` tab strip, `sage-editor` atomic save/conflict rebase, Git gutter bars + hunk peek, Find & Replace at the top right with Match Case, Match Whole Word and patterns, native Image tab, and Docked/Floating/Pill companion `ReviewPopover`.
- **Changes of one file (`diff_tab.rs`, `diff_blocks.rs`):** three unchanged lines around each change; longer runs fold into a `24px` row `N hidden lines` that opens on click. The current change has a `3px` accent bar at the left. Its buttons (`Revert Block`, `Stage Block`, or `Unstage Block`) stand at the right end of its first line, for the other changes while the pointer is over the diff. Undo asks first and is refused while the file has unsaved edits in a tab. A new, deleted, or conflicted file has no buttons per change, and neither has a change that the 2,000-line limit cuts off. The tab's `22px` buttons stand at the right end of the tab strip while it is active: `Previous Change`, `Next Change`, `Stage Changes` and `Unstage Changes` (the one that fits under `Staged` or `Unstaged`, both under `All`), `Discard Changes`, side by side, `Open File`. A `24px` line below shows the path, where each part opens a menu, `+N −N`, `All / Staged / Unstaged`, and `Refresh`. Buttons that do not fit beside the tabs are left out of the strip; the More menu has all of them. Code is `13px` on `20px` lines with code colors. Side by side, a line that exists on one side only leaves stripes on the other.
- **A change beside the line numbers (`change_marks.rs`, `change_peek.rs`, `change_peek_view.rs`):** the bars compare the saved file with the last commit. A click, `Alt+F5`, or `Shift+Alt+F5` opens a view under the change, or above it when there is no room below: accent border, `28px` title (`Git Local Changes (Working Tree) · 1 of 3 changes`), up to `160px` of old and new lines, `Stage Change`, `Revert Change`, previous, next, close. It takes the focus. Escape or a click outside closes it and gives the focus back to the code. A change that is staged, in full or in part, and a new or conflicted file can only be read there. Stage and undo are refused while the file has unsaved edits, and undo asks first.
- **Review tab (`review_bar.rs`):** a review from a chat opens one tab, never saved, that shows one reviewed file at a time and keeps side by side from file to file. Under the tab strip a `36px` bar on `accent_surface`: `This turn`, `This chat`, `All Git`, `Previous File`, `2 of 5`, `Next File`, `Float`, `Dock`, `Pill`, `Hide`, `Done`. Words that do not fit go out of sight, those for the chat first, and stand in the More menu with a check at the chosen ones. Below it the path line is `32px` high and ends with `Open File`. On a narrow side the counts, the folders, and then the buttons go out of sight before the file's name. A line comment that is not sent stays with its file until the review ends. Stepping with the keyboard leaves it on the bar. The tab stays open when its file is moved to the Trash or renamed. Closing the tab leaves the chat open; `Done` ends the review, and so does closing both the tab and the chat.
- **Direct-VT GPU Terminal Dock:** `8px`-rounded panel card (`Ctrl+\``, `264px`, resizable, can fill the center until a file opens) taking direct keystrokes straight into `ConPTY`/`alacritty_terminal` (no fake input bar).
- **Status bar:** `24px` below the cards: branch (`*` when changed, opens Source Control), cursor position, indentation, encoding, line ending, language.
- **Unified Settings:** Searchable 6-section body (`Appearance`, `Harnesses`, `Resources`, `Browser & CEF`, `Voice`, `Shortcuts`) hosted in a Surface page, with the editing options also in an Editor tab, using `#201F1E`/`#262624` warm cards and `#4C9DF3` active switches.

---

## 3. Zero-Gap 3-Wave Implementation Plan

| Wave | Scope | Key Modules |
|---|---|---|
| **Wave 1 — `sage-ui-refresh` Core & Daily Driver** | Exact `#161615`/`#1B1B1A`/`#232321`/`#262624`/`#EEEDE6`/`#4C9DF3` theme + `10px`-rounded `8px`-gutter inset cards; 3 Harness Quota Rings + `Done`/`Reopen` + Inline Rename + Undo Toast + `Ctrl+K` Search; `ChatPane` `24px` pill composer + `+`/`/`/`@`/`Model`/`Context donut`/`Access under-box` + `Overview` dialog + `Ctrl+F` Find + Queued drawer + Approval card + live `ProjectionDeltaV1` streaming + live multi-turn harness verification; `RightPane` `Changes`/`File`/`New tab` + Scope/View options + Inline Diff Comments + Expanded Split Diff & floating Ask pill; Editor Mode (`sage-editor` atomic save, Git Gutter, floating Find & Replace, Tree-sitter Outline, fs-watcher) + Direct-VT GPU Terminal | `apps/sage-gpui/src/{theme,state,runtime,shell,agent,editor,terminal}/*` |
| **Wave 2 — Rich Surfaces & Lazy CEF Browser** | Native `merman` (`default-features = false`) + `resvg` Mermaid diagrams; native GPU Image tab; Lazy Opt-In CEF OSR Sidecar (`crates/sage-browser` `CdpTransport`) powering `R08–R11` Browser preview, Annotate/DOM Inspect, Device toolbar, Find in page, Pinned Apps & sandboxed HTML Artifacts (`0 MB` idle) | `apps/sage-gpui/src/browser/*`, `crates/sage-browser` |
| **Wave 3 — Pure-Rust CI, Polish & Merge** | Update `.github/workflows/*.yml` & `scripts/gate.mjs` for pure-Rust GPUI, full `cargo fmt --all --check` & `cargo clippy --workspace`, contract test ratio check (`<= 35%`), live verification screenshots across all modes/themes/widths, final Opus 5.5 High review | `.github/workflows/*`, `scripts/*` |
