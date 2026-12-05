import { EDITOR_SETTINGS } from "./editorSettingsCatalogue";
import { EDITOR_SETTING_COPY } from "./editorSettingsCopy";
import { KEYMAP_DESCRIPTIONS } from "./keymapDescriptions";
import {
  KEYMAP_BINDINGS,
  keymapChord,
  type KeymapBinding,
  type KeymapScope,
} from "./keymapRegistry";

export type DescribedKeymapBinding = KeymapBinding & { description: string };

const ed = (
  id: string,
  label: string,
  key: string,
  mods: Parameters<typeof keymapChord>[4],
  description: string,
  apple?: NonNullable<Parameters<typeof keymapChord>[5]>["apple"],
) =>
  keymapChord(`editor.${id}`, label, "Editor", key, mods, {
    description,
    apple,
  });

export const EDITOR_EDITING_BINDINGS: readonly DescribedKeymapBinding[] =
  Object.freeze([
    ed(
      "indent",
      "Indent lines",
      "tab",
      "faf",
      "Tab indents the selected lines and Shift+Tab outdents them. Press Esc, then Tab, to move focus out of the editor.",
    ),
    ed(
      "selectNextOccurrence",
      "Add next occurrence",
      "d",
      "rff",
      "Selects the next copy of the selected text as well.",
    ),
    ed(
      "selectAllOccurrences",
      "Select all occurrences",
      "l",
      "rrf",
      "Selects every occurrence of the current selection.",
    ),
    ed(
      "addCursorAbove",
      "Add cursor above",
      "arrowup",
      "rfr",
      "Adds a cursor on the line above.",
    ),
    ed(
      "addCursorBelow",
      "Add cursor below",
      "arrowdown",
      "rfr",
      "Adds a cursor on the line below.",
    ),
    ed(
      "moveLineUp",
      "Move line up",
      "arrowup",
      "ffr",
      "Moves the current line or selection up one line.",
    ),
    ed(
      "moveLineDown",
      "Move line down",
      "arrowdown",
      "ffr",
      "Moves the current line or selection down one line.",
    ),
    ed(
      "copyLineUp",
      "Copy line up",
      "arrowup",
      "frr",
      "Duplicates the current line or selection above.",
    ),
    ed(
      "copyLineDown",
      "Copy line down",
      "arrowdown",
      "frr",
      "Duplicates the current line or selection below.",
    ),
    ed(
      "deleteLine",
      "Delete line",
      "k",
      "rrf",
      "Deletes the current line or selected lines.",
    ),
    ed(
      "toggleLineComment",
      "Toggle line comment",
      "/",
      "rff",
      "Comments or uncomments the selected lines.",
    ),
    ed(
      "toggleBlockComment",
      "Toggle block comment",
      "a",
      "frr",
      "Wraps the selection in a block comment, or removes it.",
    ),
    ed("fold", "Fold", "[", "rrf", "Collapses the block at the cursor.", {
      shift: "forbidden",
      alt: "required",
    }),
    ed(
      "unfold",
      "Unfold",
      "]",
      "rrf",
      "Expands the folded block at the cursor.",
      { shift: "forbidden", alt: "required" },
    ),
  ]);

const findToggle = (id: string, label: string, key: string) =>
  keymapChord(`find.${id}`, label, "Editor", key, "ffr", {
    description: `Switches ${label} while the find bar has focus.`,
    apple: { ctrlOrMeta: "required", shift: "forbidden", alt: "required" },
  });

export const FIND_BAR_BINDINGS: readonly DescribedKeymapBinding[] =
  Object.freeze([
    findToggle("toggleCase", "Match case", "c"),
    findToggle("toggleWholeWord", "Match whole word", "w"),
    findToggle("toggleRegex", "Use regular expression", "r"),
    keymapChord("find.replaceAll", "Replace all", "Editor", "enter", "rfr", {
      description:
        "Replaces every match in one step, which one undo reverses. Enter in the replace box replaces the current match.",
      apple: { shift: "forbidden", alt: "forbidden" },
    }),
  ]);

export const SETTINGS_KEYMAP_BINDINGS: readonly DescribedKeymapBinding[] = [
  ...KEYMAP_BINDINGS.map((b) => ({
    ...b,
    description: KEYMAP_DESCRIPTIONS[b.id] ?? "",
  })),
  ...EDITOR_EDITING_BINDINGS,
  ...FIND_BAR_BINDINGS,
];

export type SettingsPageId =
  | "appearance"
  | "editor"
  | "keyboard"
  | "harnesses"
  | "chats"
  | "voice"
  | "browser"
  | "passwords"
  | "data";

export interface SettingsEntry {
  id: string;
  label: string;
  description: string;
  group: string;
}

export interface SettingsPage {
  id: SettingsPageId;
  label: string;
  description: string;
  entries: readonly SettingsEntry[];
}

export const SETTINGS_KEYMAP_SCOPES: readonly KeymapScope[] = [
  "Global",
  "Agent",
  "Agent chat",
  "Editor",
];

const entry = (
  id: string,
  label: string,
  description: string,
  group: string,
): SettingsEntry => ({ id, label, description, group });

const EDITOR_ENTRIES: readonly SettingsEntry[] = Object.freeze([
  ...EDITOR_SETTINGS.map((s) => {
    const c = EDITOR_SETTING_COPY[s.key];
    return entry(s.key, c.label, c.description, c.group);
  }),
  entry(
    "reset",
    "Reset Editor Appearance",
    "Restores every setting on this page, including the Exclude list, to its default.",
    "Defaults",
  ),
]);

const KEYBOARD_ENTRIES: readonly SettingsEntry[] = Object.freeze(
  SETTINGS_KEYMAP_BINDINGS.filter(
    (b) => !b.reservedFor && SETTINGS_KEYMAP_SCOPES.includes(b.scope),
  ).map((b) => entry(b.id, b.label, b.description, b.scope)),
);

type RawEntry = readonly [string, string, string, string?];

const page = (
  id: SettingsPageId,
  label: string,
  description: string,
  entries: readonly SettingsEntry[] | readonly RawEntry[],
): SettingsPage => ({
  id,
  label,
  description,
  entries: Object.freeze(
    entries.map((e) =>
      Array.isArray(e)
        ? entry(`${id}.${e[0]}`, e[1], e[2], e[3] ?? label)
        : (e as SettingsEntry),
    ),
  ),
});

export const SETTINGS_PAGES: readonly SettingsPage[] = Object.freeze([
  page(
    "appearance",
    "Appearance",
    "Theme, colors, typography, conversation layout, and accessibility.",
    [
      [
        "conversationSteps",
        "Conversation steps",
        "Choose Default or Verbose detail in conversations.",
      ],
      [
        "theme",
        "Theme, contrast, font, size, density",
        "System, Light, or Dark theme; Default or Strong contrast; Font family, Interface font size, and Interface density.",
      ],
      [
        "themeColors",
        "Dark and Light Theme preset & colors",
        "Preset, Background, Foreground, Accent, and Code Preview.",
      ],
      [
        "advanced",
        "Advanced layout & accessibility",
        "Conversation width (Narrow, Default, Wide, Fill), Context and quota indicator, and Reduce motion.",
      ],
    ],
  ),
  page(
    "editor",
    "Editor",
    "Adjust how code files, diffs, search, and Git behave in the Editor.",
    EDITOR_ENTRIES,
  ),
  page(
    "keyboard",
    "Keyboard Shortcuts",
    "Shortcuts for Agent mode, Editor mode, and the in-app browser.",
    KEYBOARD_ENTRIES,
  ),
  page(
    "harnesses",
    "Harnesses",
    "Installed harnesses, sign-in, versions, and custom ACP agents.",
    [
      [
        "installed",
        "Installed harnesses",
        "Manage Claude Code, Codex, Pi, sign-in, overrides, and versions.",
      ],
      [
        "custom",
        "Custom ACP agents",
        "Configure additional ACP-compatible agent binaries and environments.",
      ],
    ],
  ),
  page(
    "chats",
    "Chats",
    "Default harness, permissions, titles, and notifications.",
    [
      [
        "defaults",
        "New chat defaults",
        "Choose the default harness, model, and access mode for new chats.",
      ],
      [
        "titles",
        "Chat titles & notifications",
        "Automatic chat naming and turn-completion notifications.",
      ],
    ],
  ),
  page(
    "voice",
    "Voice",
    "Offline speech-to-text model, microphone, and idle unload.",
    [
      [
        "dictation",
        "Offline speech-to-text",
        "Offline dictation model, microphone input, and idle unload.",
      ],
    ],
  ),
  page("browser", "Browser", "The in-app browser used for live previews.", [
    [
      "showFullUrl",
      "Show full URL",
      "Include the path, query, and fragment in the address bar.",
      "General",
    ],
    [
      "clearData",
      "Browsing data",
      "Clear browsing history, cookies, site data, and cache from the built-in browser.",
      "General",
    ],
    [
      "developerMode",
      "Enable CDP access",
      "Let agents use the Chrome DevTools Protocol on a browser tab after you approve it.",
      "Developer mode",
    ],
    [
      "downloadFolder",
      "Download location",
      "The folder downloads save to without asking. Programs and scripts always ask.",
      "Downloads",
    ],
    [
      "sitePermissions",
      "Site permissions",
      "Camera, microphone, location, notifications, clipboard",
      "Site permissions",
    ],
  ]),
  page("passwords", "Passwords", "Saved sign-ins for the in-app browser.", [
    [
      "saved",
      "Saved passwords",
      "Search, show, copy, edit, and delete the passwords saved for websites.",
    ],
    [
      "import",
      "Import passwords",
      "Import passwords from a CSV file exported by a browser or password manager.",
    ],
    [
      "deleteAll",
      "Delete all saved passwords",
      "Remove every saved password from Sage.",
    ],
  ]),
  page("data", "Data", "Local storage and bulk cleanup for archived chats.", [
    [
      "cleanup",
      "Local data & archived cleanup",
      "Inspect storage, delete archived chats in bulk, or remove old data.",
    ],
  ]),
]);

export function admitSettingsPageId(value: unknown): SettingsPageId {
  if (typeof value === "string") {
    if (value === "Archived chats") return "data";
    if (value === "Keyboard") return "keyboard";
    const match = SETTINGS_PAGES.find(
      (p) => p.id === value || p.label === value,
    );
    if (match) return match.id;
  }
  return SETTINGS_PAGES[0].id;
}

const entryMatches = (item: SettingsEntry, q: string) =>
  !q ||
  `${item.id} ${item.label} ${item.description} ${item.group}`
    .toLowerCase()
    .includes(q);

export function matchingSettingsEntryIds(
  query: string,
  pageId: SettingsPageId,
): Set<string> {
  const q = query.trim().toLowerCase();
  const page = SETTINGS_PAGES.find((p) => p.id === pageId);
  return new Set(
    (page?.entries ?? [])
      .filter((it) => entryMatches(it, q))
      .map((it) => it.id),
  );
}

export function pagesWithMatches(query: string): Set<SettingsPageId> {
  const q = query.trim().toLowerCase();
  return new Set(
    SETTINGS_PAGES.filter((p) =>
      p.entries.some((it) => entryMatches(it, q)),
    ).map((p) => p.id),
  );
}
