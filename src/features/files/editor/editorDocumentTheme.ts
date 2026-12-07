import { HighlightStyle, defaultHighlightStyle } from "@codemirror/language";
import { highlightTree } from "@lezer/highlight";
import { language as languageFacet } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { StyleModule } from "style-mod";
import { styleNonce } from "../../../ports/nativePasswordsPort";
import { loadEditorLanguage, type EditorLanguage } from "./editorLanguage";
import { MAX_MARKDOWN_PREVIEW_BLOCK_CHARS } from "../markdown/markdownLimits";
import { EditorView } from "@codemirror/view";
import { tags } from "@lezer/highlight";

/*
 * Same order as the default highlight table's specs; null keeps a spec without
 * color. tests/ui/editor-syntax.visual.ts catches dependency drift.
 */
const DOCUMENT_SYNTAX_TOKENS_BY_SPEC_INDEX: readonly (string | null)[] = [
  "var(--doc-syntax-meta)",
  null,
  null,
  null,
  null,
  null,
  "var(--doc-syntax-keyword)",
  "var(--doc-syntax-atom)",
  "var(--doc-syntax-literal)",
  "var(--doc-syntax-string)",
  "var(--doc-syntax-regexp)",
  "var(--doc-syntax-variable-definition)",
  "var(--doc-syntax-variable-local)",
  "var(--doc-syntax-type)",
  "var(--doc-syntax-class)",
  "var(--doc-syntax-variable-special)",
  "var(--doc-syntax-property-definition)",
  "var(--doc-syntax-comment)",
  "var(--doc-syntax-invalid)",
];

export const documentSyntaxHighlightStyle = HighlightStyle.define([
  ...defaultHighlightStyle.specs.map((spec, index) => {
    const token = DOCUMENT_SYNTAX_TOKENS_BY_SPEC_INDEX[index];
    if (token == null) {
      return spec;
    }
    const { color: _replacedDefaultColor, ...rest } = spec;
    void _replacedDefaultColor;
    return { ...rest, color: token };
  }),
  // Differentiate JSON keys/object properties, function calls, operators, and Markdown inline code.
  { tag: tags.propertyName, color: "var(--doc-syntax-variable-special)" },
  {
    tag: [tags.function(tags.variableName), tags.function(tags.propertyName)],
    color: "var(--doc-syntax-variable-definition)",
  },
  { tag: tags.monospace, color: "var(--doc-syntax-literal)" },
  { tag: tags.operator, color: "var(--doc-syntax-variable-special)" },
]);

/** Through CodeMirror's theme so the colors outrank its base theme. */
export const documentSelectionTheme = EditorView.theme({
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection":
    {
      background: "var(--resource-document-selection)",
      color: "var(--resource-document-selection-foreground)",
    },
});

export const MAX_CODE_HIGHLIGHT_TOKENS = 512;
export interface CodeSpan {
  from: number;
  to: number;
  className: string;
}

export async function highlightCodeSource(
  source: string,
  language: EditorLanguage,
  current = () => true,
  maxTokens = MAX_CODE_HIGHLIGHT_TOKENS,
): Promise<CodeSpan[] | null> {
  const maxChars =
    maxTokens > MAX_CODE_HIGHLIGHT_TOKENS
      ? 65_536
      : MAX_MARKDOWN_PREVIEW_BLOCK_CHARS;
  if (!current() || language === "plain" || source.length > maxChars)
    return null;
  const extensions = await loadEditorLanguage(language);
  if (!current()) return null;
  const parser = EditorState.create({ extensions }).facet(
    languageFacet,
  )?.parser;
  if (!parser) return null;
  const spans: CodeSpan[] = [];
  highlightTree(
    parser.parse(source),
    documentSyntaxHighlightStyle,
    (from, to, className) => {
      if (spans.length < maxTokens) spans.push({ from, to, className });
    },
  );
  if (documentSyntaxHighlightStyle.module)
    StyleModule.mount(document, documentSyntaxHighlightStyle.module, {
      nonce: styleNonce(),
    });
  return spans;
}
