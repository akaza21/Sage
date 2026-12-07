import {
  DEFAULT_EDITOR_SETTINGS,
  type EditorSettings,
  sameEditorSettingValue,
} from "../../domain/editorSettingsCatalogue";
export const WORKSPACE_SEARCH_LIMITS = Object.freeze({
  queryBytes: 512,
  results: 500,
  projectRoots: 8,
  files: 200_000,
  fileBytes: 2 * 1024 * 1024,
  totalBytes: 64 * 1024 * 1024,
  entries: 200_000,
  depth: 32,
  previewCodePoints: 240,
  previewBytes: 2 * 1024,
  resourcePathBytes: 16 * 1024,
  responseElapsedMs: 2_500,
  continuationTokenBytes: 1_024,
  filterPatterns: 16,
  filterBytes: 2 * 1024,
  continuationPages: 4,
  /** UTF-8 bytes in a Replace's replacement text. */
  replacementBytes: 2048,
});

const SEARCH_SETTINGS = ["search.useIgnoreFiles", "files.exclude"] as const;

export function sameSearchSettings(
  next: EditorSettings,
  previous: EditorSettings,
): boolean {
  return SEARCH_SETTINGS.every((key) =>
    sameEditorSettingValue(next[key], previous[key]),
  );
}

/** Sends a field only when it differs from its default, so a default search carries none. */
export function searchSettingFields(
  useIgnoreFiles: boolean,
  filesExclude: EditorSettings["files.exclude"],
) {
  return {
    ...(useIgnoreFiles ? {} : { useIgnoreFiles: false }),
    ...(sameEditorSettingValue(
      filesExclude,
      DEFAULT_EDITOR_SETTINGS["files.exclude"],
    )
      ? {}
      : { filesExclude: [...filesExclude] }),
  };
}
