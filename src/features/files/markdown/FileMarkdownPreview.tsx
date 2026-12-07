import { useEffect, useState } from "react";

import { WorkbenchMermaidFigure } from "../../../shared/state/workbenchSlots";
import type { CodeSpan } from "../editor/CodeMirrorEditorRuntime";
import {
  editorLanguageForPath,
  type EditorLanguage,
} from "../editor/editorLanguage";
import { renderMarkdownPreview } from "./markdownPreview";
import { MarkdownBlocks } from "./MarkdownBlocks";

const FENCE_LANGUAGES: Readonly<Record<string, EditorLanguage>> = {
  js: "javascript",
  javascript: "javascript",
  jsx: "javascript-jsx",
  ts: "typescript",
  typescript: "typescript",
  tsx: "typescript-jsx",
  json: "json",
  css: "css",
  html: "html",
  md: "markdown",
  markdown: "markdown",
  py: "python",
  python: "python",
  rs: "rust",
  rust: "rust",
};

function HighlightedCodeFence({
  language,
  text,
}: {
  language: string;
  text: string;
}) {
  const resolved =
    FENCE_LANGUAGES[language.trim().toLowerCase()] ??
    editorLanguageForPath(`file.${language.trim().toLowerCase()}`);
  const cacheKey = `${resolved}\0${text}`;
  const [highlighted, setHighlighted] = useState<{
    key: string;
    spans: CodeSpan[] | null;
  }>({ key: "", spans: null });

  useEffect(() => {
    if (resolved === "plain") return;
    let alive = true;
    void import("../editor/CodeMirrorEditorRuntime")
      .then(({ highlightCodeSource }) =>
        highlightCodeSource(text, resolved, () => alive),
      )
      .then((next) => {
        if (alive) setHighlighted({ key: cacheKey, spans: next });
      });
    return () => {
      alive = false;
    };
  }, [cacheKey, resolved, text]);

  const spans = highlighted.key === cacheKey ? highlighted.spans : null;

  if (!spans || spans.length === 0) return <pre>{text}</pre>;
  const parts = [];
  let cursor = 0;
  for (const span of spans) {
    if (span.from > cursor) parts.push(text.slice(cursor, span.from));
    parts.push(
      <span key={`${span.from}:${span.to}`} className={span.className}>
        {text.slice(span.from, span.to)}
      </span>,
    );
    cursor = span.to;
  }
  if (cursor < text.length) parts.push(text.slice(cursor));
  return <pre>{parts}</pre>;
}

export function FileMarkdownPreview({
  source,
  asDiagram = false,
}: {
  source: string;
  asDiagram?: boolean;
}) {
  const document = asDiagram ? null : renderMarkdownPreview(source);
  return (
    <article
      className="file-markdown-preview"
      aria-label={asDiagram ? "Diagram preview" : "Markdown preview"}
    >
      {document ? (
        <MarkdownBlocks
          document={document}
          renderCode={(block) =>
            block.language.toLowerCase() === "mermaid" ? (
              <WorkbenchMermaidFigure source={block.text} />
            ) : (
              <HighlightedCodeFence
                language={block.language}
                text={block.text}
              />
            )
          }
        />
      ) : (
        <WorkbenchMermaidFigure source={source} />
      )}
      {document?.sourceLimitExceeded || document?.truncated ? (
        <p>Preview truncated</p>
      ) : null}
    </article>
  );
}

export default FileMarkdownPreview;
