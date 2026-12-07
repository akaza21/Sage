export const MAX_EDITOR_LANGUAGE_PATH_LENGTH = 4096;

export type EditorLanguage =
  | "plain"
  | "javascript"
  | "javascript-jsx"
  | "typescript"
  | "typescript-jsx"
  | "json"
  | "css"
  | "html"
  | "markdown"
  | "python"
  | "rust";

const EXTENSION_LANGUAGES: Readonly<Record<string, EditorLanguage>> = {
  js: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  jsx: "javascript-jsx",
  ts: "typescript",
  mts: "typescript",
  cts: "typescript",
  tsx: "typescript-jsx",
  json: "json",
  css: "css",
  html: "html",
  htm: "html",
  md: "markdown",
  markdown: "markdown",
  py: "python",
  rs: "rust",
};

const LANGUAGE_LABELS: Partial<Record<EditorLanguage, string>> = {
  typescript: "TypeScript",
  "typescript-jsx": "TypeScript",
  javascript: "JavaScript",
  "javascript-jsx": "JavaScript",
  json: "JSON",
  css: "CSS",
  html: "HTML",
  markdown: "Markdown",
  python: "Python",
  rust: "Rust",
};

export const editorLanguageStatusLabel = (
  path: string | null | undefined,
): string | null =>
  path ? (LANGUAGE_LABELS[editorLanguageForPath(path)] ?? null) : null;

export function editorLanguageForPath(path: string): EditorLanguage {
  if (!path || path.length > MAX_EDITOR_LANGUAGE_PATH_LENGTH) return "plain";
  const name = path.split(/[\\/]/).at(-1) ?? "";
  const dot = name.lastIndexOf(".");
  if (dot <= 0 || dot === name.length - 1) return "plain";
  return EXTENSION_LANGUAGES[name.slice(dot + 1).toLowerCase()] ?? "plain";
}
