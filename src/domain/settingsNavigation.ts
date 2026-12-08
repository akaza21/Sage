import { EDITOR_SETTINGS } from "./editorSettingsCatalogue";
import { EDITOR_SETTING_COPY } from "./editorSettingsCopy";
import {
  APPEARANCE_PAGE_SPEC,
  KEYBOARD_ENTRIES,
  SETTINGS_KEYMAP_BINDINGS,
  SETTINGS_KEYMAP_SCOPES,
  TAIL_PAGE_SPECS,
  type RawSettingsEntry,
  type SettingsEntry,
  type SettingsPageId,
  type StaticSettingsPageSpec,
} from "./settingsPagesData";

export {
  SETTINGS_KEYMAP_BINDINGS,
  SETTINGS_KEYMAP_SCOPES,
  type SettingsPageId,
};

export interface SettingsPage {
  id: SettingsPageId;
  label: string;
  description: string;
  entries: readonly SettingsEntry[];
}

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

const page = (
  id: SettingsPageId,
  label: string,
  description: string,
  entries: readonly SettingsEntry[] | readonly RawSettingsEntry[],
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

const staticPage = (spec: StaticSettingsPageSpec) =>
  page(spec[0], spec[1], spec[2], spec[3]);

export const SETTINGS_PAGES: readonly SettingsPage[] = Object.freeze([
  staticPage(APPEARANCE_PAGE_SPEC),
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
  ...TAIL_PAGE_SPECS.map(staticPage),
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
