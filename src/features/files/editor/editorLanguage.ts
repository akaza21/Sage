import type { Extension } from "@codemirror/state";
import {
  editorLanguageForPath,
  editorLanguageStatusLabel,
  MAX_EDITOR_LANGUAGE_PATH_LENGTH,
  type EditorLanguage,
} from "../../../domain/editorLanguage";

export {
  editorLanguageForPath,
  editorLanguageStatusLabel,
  MAX_EDITOR_LANGUAGE_PATH_LENGTH,
  type EditorLanguage,
};

const LOADERS: Record<
  Exclude<EditorLanguage, "plain">,
  (lang: EditorLanguage) => Promise<Extension>
> = {
  javascript: (l) =>
    import("./editorLanguageJavaScript").then((m) =>
      m.loadJavaScriptEditorLanguage(l as "javascript"),
    ),
  "javascript-jsx": (l) =>
    import("./editorLanguageJavaScript").then((m) =>
      m.loadJavaScriptEditorLanguage(l as "javascript-jsx"),
    ),
  typescript: (l) =>
    import("./editorLanguageJavaScript").then((m) =>
      m.loadJavaScriptEditorLanguage(l as "typescript"),
    ),
  "typescript-jsx": (l) =>
    import("./editorLanguageJavaScript").then((m) =>
      m.loadJavaScriptEditorLanguage(l as "typescript-jsx"),
    ),
  json: () =>
    import("./editorLanguageJson").then((m) => m.loadJsonEditorLanguage()),
  css: () =>
    import("./editorLanguageCss").then((m) => m.loadCssEditorLanguage()),
  html: () =>
    import("./editorLanguageHtml").then((m) => m.loadHtmlEditorLanguage()),
  markdown: () =>
    import("./editorLanguageMarkdown").then((m) =>
      m.loadMarkdownEditorLanguage(),
    ),
  python: () =>
    import("./editorLanguagePython").then((m) => m.loadPythonEditorLanguage()),
  rust: () =>
    import("./editorLanguageRust").then((m) => m.loadRustEditorLanguage()),
};

export const loadEditorLanguage = (
  language: EditorLanguage,
): Promise<Extension> =>
  language === "plain" ? Promise.resolve([]) : LOADERS[language](language);
