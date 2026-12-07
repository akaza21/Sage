/**
 * Closed registry; mirror EDITOR_SETTINGS in
 * src-tauri/src/settings_store/editor_settings.rs (parity-tested). Add each
 * setting in both registries, its words in `editorSettingsCopy.ts` and its
 * control, never a schema change. Only what the store needs lives here, so the
 * words load with the Settings page instead of at startup.
 */

import { utf8ByteLength } from "./text";

export const MAX_PATH_GLOB_BYTES = 256;

/**
 * Relative and bounded: no leading `/` or `~`, backslash, colon, control
 * character or lone surrogate (Rust would refuse the save), and no empty,
 * `.` or `..` segment.
 */
export function validPathGlob(value: unknown): value is string {
  return (
    typeof value === "string" &&
    utf8ByteLength(value) <= MAX_PATH_GLOB_BYTES &&
    !/^[/~]|[\\:\p{Cc}\uD800-\uDFFF]|(?:^|\/)\.{0,2}(?:\/|$)/u.test(value)
  );
}

interface EntryShape {
  key: `${"editor" | "explorer" | "files" | "git" | "search" | "terminal"}.${string}`;
}

export interface BooleanSettingSpec extends EntryShape {
  kind: "boolean";
  default: boolean;
}

export interface IntegerSettingSpec extends EntryShape {
  kind: "integer";
  default: number;
  min: number;
  max: number;
  choices: readonly number[];
}

export interface ChoiceSettingSpec extends EntryShape {
  kind: "choice";
  default: string;
  choices: readonly string[];
}

export interface GlobsSettingSpec extends EntryShape {
  kind: "globs";
  default: readonly string[];
}

export const MAX_GLOBS = 50;

export type EditorSettingSpec =
  | BooleanSettingSpec
  | IntegerSettingSpec
  | ChoiceSettingSpec
  | GlobsSettingSpec;

export type EditorSettingValue = boolean | number | string | readonly string[];

const boolSpec = <K extends EntryShape["key"]>(key: K, def = true) => ({
  key,
  kind: "boolean" as const,
  default: def,
});

const intSpec = <
  K extends EntryShape["key"],
  const C extends readonly number[],
>(
  key: K,
  def: number,
  choices: C,
) => ({
  key,
  kind: "integer" as const,
  default: def,
  min: choices[0],
  max: choices[choices.length - 1],
  choices,
});

const choiceSpec = <
  K extends EntryShape["key"],
  const C extends readonly string[],
>(
  key: K,
  def: C[number],
  choices: C,
) => ({ key, kind: "choice" as const, default: def, choices });

export const EDITOR_SETTINGS = [
  intSpec("editor.fontSize", 13, [12, 13, 14, 16]),
  choiceSpec("editor.fontFamily", "system", [
    "system",
    "cascadiaCode",
    "consolas",
    "jetbrainsMono",
    "firaCode",
  ]),
  choiceSpec("editor.lineHeight", "1.65", ["1.35", "1.5", "1.65", "1.8"]),
  boolSpec("editor.lineNumbers"),
  boolSpec("editor.highlightActiveLine"),
  boolSpec("editor.indentGuides"),
  boolSpec("editor.wordWrap", false),
  boolSpec("editor.renderWhitespace", false),
  intSpec("editor.tabSize", 2, [2, 4, 8]),
  boolSpec("editor.insertSpaces"),
  boolSpec("editor.matchBrackets"),
  boolSpec("editor.autoClosingBrackets"),
  boolSpec("editor.folding"),
  boolSpec("editor.occurrencesHighlight"),
  choiceSpec("editor.multiCursorModifier", "alt", ["alt", "ctrlCmd"]),
  boolSpec("search.useIgnoreFiles"),
  choiceSpec("explorer.showIgnored", "dimmed", ["dimmed", "hidden"]),
  {
    key: "files.exclude",
    kind: "globs",
    default: [
      "**/.git",
      "**/.svn",
      "**/.hg",
      "**/CVS",
      "**/.DS_Store",
      "**/Thumbs.db",
    ],
  },
  boolSpec("files.trimTrailingWhitespace", false),
  boolSpec("files.insertFinalNewline", false),
  choiceSpec("files.autoSave", "off", ["off", "afterDelay"]),
  boolSpec("git.autoRefresh"),
  boolSpec("git.decorations"),
  boolSpec("editor.gitGutter"),
  intSpec("terminal.fontSize", 12, [11, 12, 13, 14, 16, 18]),
] as const satisfies readonly EditorSettingSpec[];

type Entry = (typeof EDITOR_SETTINGS)[number];

export type EditorSettingKey = Entry["key"];

export type EditorSettings = {
  [E in Entry as E["key"]]: E extends { kind: "boolean" }
    ? boolean
    : E extends { kind: "globs" }
      ? readonly string[]
      : E extends { choices: readonly (infer Choice)[] }
        ? Choice
        : never;
};

// Lists are frozen, so admitting a default keeps its identity.
export const DEFAULT_EDITOR_SETTINGS = Object.freeze(
  Object.fromEntries(
    EDITOR_SETTINGS.map((spec): [string, EditorSettingValue] => [
      spec.key,
      Array.isArray(spec.default) ? Object.freeze(spec.default) : spec.default,
    ]),
  ) as EditorSettings,
);

/** Match Rust: clamp integers, snap to nearest choice (lower on ties); reject unknown choices/wrong types as undefined. */
export function admitEditorSetting(
  spec: EditorSettingSpec,
  value: unknown,
): EditorSettingValue | undefined {
  if (spec.kind === "boolean") {
    return typeof value === "boolean" ? value : undefined;
  }
  if (spec.kind === "choice") {
    return typeof value === "string" && spec.choices.includes(value)
      ? value
      : undefined;
  }
  if (spec.kind === "globs") return admitGlobs(value);
  if (typeof value !== "number" || !Number.isSafeInteger(value)) {
    return undefined;
  }
  const clamped = Math.min(spec.max, Math.max(spec.min, value));
  let nearest = clamped;
  let distance = Infinity;
  for (const choice of spec.choices) {
    const gap = Math.abs(choice - clamped);
    if (gap < distance || (gap === distance && choice < nearest)) {
      nearest = choice;
      distance = gap;
    }
  }
  return nearest;
}

/** Match Rust: at most MAX_GLOBS valid path globs; a repeated pattern keeps its first place. */
function admitGlobs(value: unknown): readonly string[] | undefined {
  if (
    !Array.isArray(value) ||
    value.length > MAX_GLOBS ||
    !value.every(validPathGlob)
  ) {
    return undefined;
  }
  const patterns = [...new Set(value as string[])];
  // Already admitted lists keep their identity, so readers do not re-render.
  return Object.isFrozen(value) && patterns.length === value.length
    ? (value as readonly string[])
    : Object.freeze(patterns);
}

export function sameEditorSettingValue(
  a: EditorSettingValue,
  b: EditorSettingValue,
): boolean {
  return (
    a === b ||
    (Array.isArray(a) &&
      Array.isArray(b) &&
      a.length === b.length &&
      // Admitted globs contain no NUL, so joining with NUL preserves list
      // boundaries.
      a.join("\0") === b.join("\0"))
  );
}

export function admitEditorSettings(input: unknown): EditorSettings {
  const record =
    typeof input === "object" && input !== null
      ? (input as Record<string, unknown>)
      : {};
  return Object.fromEntries(
    EDITOR_SETTINGS.map((spec) => [
      spec.key,
      admitEditorSetting(spec, record[spec.key]) ??
        DEFAULT_EDITOR_SETTINGS[spec.key],
    ]),
  ) as EditorSettings;
}
