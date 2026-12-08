import {
  EDITOR_EDITING_BINDINGS,
  FIND_BAR_BINDINGS,
  type DescribedKeymapBinding,
} from "./editorKeymapBindings";
import { KEYMAP_DESCRIPTIONS } from "./keymapDescriptions";
import { KEYMAP_BINDINGS, type KeymapScope } from "./keymapRegistry";

export type SettingsPageId =
  | "appearance"
  | "editor"
  | "keyboard"
  | "harnesses"
  | "chats"
  | "voice"
  | "browser"
  | "passwords"
  | "resources"
  | "data";

export interface SettingsEntry {
  id: string;
  label: string;
  description: string;
  group: string;
}

export const SETTINGS_KEYMAP_BINDINGS: readonly DescribedKeymapBinding[] = [
  ...KEYMAP_BINDINGS.map((b) => ({
    ...b,
    description: KEYMAP_DESCRIPTIONS[b.id] ?? "",
  })),
  ...EDITOR_EDITING_BINDINGS,
  ...FIND_BAR_BINDINGS,
];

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

export const KEYBOARD_ENTRIES: readonly SettingsEntry[] = Object.freeze(
  SETTINGS_KEYMAP_BINDINGS.filter(
    (b) => !b.reservedFor && SETTINGS_KEYMAP_SCOPES.includes(b.scope),
  ).map((b) => entry(b.id, b.label, b.description, b.scope)),
);

export type RawSettingsEntry = readonly [string, string, string, string?];

export type StaticSettingsPageSpec = readonly [
  id: SettingsPageId,
  label: string,
  description: string,
  entries: readonly RawSettingsEntry[],
];

export const APPEARANCE_PAGE_SPEC: StaticSettingsPageSpec = [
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
];

export const TAIL_PAGE_SPECS: readonly StaticSettingsPageSpec[] = [
  [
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
  ],
  [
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
  ],
  [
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
  ],
  [
    "browser",
    "Browser",
    "The in-app browser used for live previews.",
    [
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
    ],
  ],
  [
    "passwords",
    "Passwords",
    "Saved sign-ins for the in-app browser.",
    [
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
    ],
  ],
  [
    "resources",
    "Resources",
    "Live CPU, memory, I/O, and process tree.",
    [
      [
        "footprint",
        "Resource monitor",
        "CPU, memory, disk I/O, harnesses, and WebView.",
      ],
      [
        "timeline",
        "Resource timeline",
        "5m, 15m, 30m, and 1h CPU and I/O history.",
      ],
      [
        "processes",
        "Live process tree",
        "Process hierarchy with CPU, memory, I/O, and PID.",
      ],
    ],
  ],
  [
    "data",
    "Data",
    "Local storage and bulk cleanup for archived chats.",
    [
      [
        "cleanup",
        "Local data & archived cleanup",
        "Inspect storage, delete archived chats in bulk, or remove old data.",
      ],
    ],
  ],
];
