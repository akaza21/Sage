import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import MagicString from "magic-string";
import type { Plugin } from "vite";

const HTML_VERSION = "6.4.12";
const HTML_SOURCE_SHA256 =
  "6f608aaeb92179d873e487060d006a5859fa382de6ceb827935bb9a1f724191f";
const SCHEMA_START = "const Targets =";
const SCHEMA_END = "Schema.default = /*@__PURE__*/new Schema;";
const EVENTS_START = "const eventAttributes =";
const EVENTS_END = "for (let a of eventAttributes)";

function htmlCompletionSchemaEdit(
  source: string,
  version: string,
): MagicString {
  if (version !== HTML_VERSION) {
    throw new Error(
      `HTML completion schema version drift: expected ${HTML_VERSION}, got ${version}`,
    );
  }
  if (
    createHash("sha256").update(source).digest("hex") !== HTML_SOURCE_SHA256
  ) {
    throw new Error(
      "HTML completion schema content drift: review the pinned upstream source before updating the guard",
    );
  }
  const start = source.indexOf(SCHEMA_START);
  const end = source.indexOf(SCHEMA_END) + SCHEMA_END.length;
  const eventsStart = source.indexOf(EVENTS_START);
  const eventsEnd = source.indexOf(EVENTS_END);
  return new MagicString(source)
    .move(eventsStart, eventsEnd, start)
    .appendRight(start, "const Schema = /*@__PURE__*/(() => {\n")
    .appendLeft(end, "\nreturn Schema;\n})();");
}

export function isolateHtmlCompletionSchema(
  source: string,
  version: string,
): string {
  return htmlCompletionSchemaEdit(source, version).toString();
}

export function htmlCompletionSchemaPlugin(): Plugin {
  let transformCount = 0;
  return {
    name: "sage-html-completion-schema",
    apply: "build",
    enforce: "pre",
    buildStart() {
      transformCount = 0;
    },
    transform(source, id) {
      if (
        !/\/node_modules\/@codemirror\/lang-html\/dist\/index\.js$/.test(
          id.replaceAll("\\", "/"),
        )
      )
        return;
      const { version } = JSON.parse(
        readFileSync(path.resolve(path.dirname(id), "../package.json"), "utf8"),
      ) as { version: string };
      const edit = htmlCompletionSchemaEdit(source, version);
      transformCount += 1;
      return {
        code: edit.toString(),
        map: edit.generateMap({
          source: id.replaceAll("\\", "/"),
          includeContent: true,
          hires: true,
        }),
      };
    },
    generateBundle() {
      if (transformCount !== 1) {
        this.error(
          `HTML completion schema transform must apply exactly once per build; got ${transformCount}`,
        );
      }
    },
  };
}

const HIGHLIGHT_VERSION = "1.2.3";
const HIGHLIGHT_SOURCE_SHA256 =
  "01969c7657e12fa125543d7bfd1d6591f411fa92e5cae468ef00222a1018322f";
const CLASS_HIGHLIGHTER_DECL = "const classHighlighter = tagHighlighter([";

export function lezerClassHighlighterPlugin(): Plugin {
  let transformCount = 0;
  return {
    name: "sage-lezer-class-highlighter-pure",
    apply: "build",
    enforce: "pre",
    buildStart() {
      transformCount = 0;
    },
    transform(source, id) {
      if (
        !/\/node_modules\/@lezer\/highlight\/dist\/index\.js$/.test(
          id.replaceAll("\\", "/"),
        )
      )
        return;
      const { version } = JSON.parse(
        readFileSync(path.resolve(path.dirname(id), "../package.json"), "utf8"),
      ) as { version: string };
      if (version !== HIGHLIGHT_VERSION) {
        throw new Error(
          `Lezer highlight version drift: expected ${HIGHLIGHT_VERSION}, got ${version}`,
        );
      }
      if (
        createHash("sha256").update(source).digest("hex") !==
        HIGHLIGHT_SOURCE_SHA256
      ) {
        throw new Error(
          "Lezer highlight content drift: review the pinned upstream source before updating the guard",
        );
      }
      const pos = source.indexOf(CLASS_HIGHLIGHTER_DECL);
      if (pos < 0) return;
      const edit = new MagicString(source).overwrite(
        pos,
        pos + CLASS_HIGHLIGHTER_DECL.length,
        "const classHighlighter = /*@__PURE__*/tagHighlighter([",
      );
      transformCount += 1;
      return {
        code: edit.toString(),
        map: edit.generateMap({
          source: id.replaceAll("\\", "/"),
          includeContent: true,
          hires: true,
        }),
      };
    },
    generateBundle() {
      if (transformCount !== 1) {
        this.error(
          `Lezer classHighlighter pure transform must apply exactly once per build; got ${transformCount}`,
        );
      }
    },
  };
}

const MERMAID_PRUNED_LAYOUTS =
  /\/mermaid\/dist\/chunks\/mermaid\.core\/(?:elk|cose-bilkent|swimlanes|grid)-[A-Z0-9]+\.mjs$/;
const MERMAID_DAGRE_LAYOUT = /^dagre-[A-Z0-9]+\.mjs$/;
const MERMAID_PRUNED_DIAGRAMS =
  /\/mermaid\/dist\/chunks\/mermaid\.core\/(?:c4Diagram|swimlanesDiagram|gitGraphDiagram|ganttDiagram|infoDiagram|pieDiagram|quadrantDiagram|requirementDiagram|journeyDiagram|timeline-definition|mindmap-definition|kanban-definition|sankeyDiagram|blockDiagram|architectureDiagram|ishikawaDiagram|vennDiagram|usecaseDiagram|wardleyDiagram|cynefinDiagram|railroadDiagram|ebnfDiagram|abnfDiagram|pegDiagram|diagram-[A-Z0-9]+)-[A-Z0-9]+\.mjs$|\/mermaid\/dist\/chunks\/mermaid\.core\/diagram-[A-Z0-9]+\.mjs$/;
const MERMAID_STUB_PREFIX = "\0sage-mermaid-prune:";

function findMermaidDagreChunk(dir: string): string | null {
  const match = readdirSync(dir).find((name) =>
    MERMAID_DAGRE_LAYOUT.test(name),
  );
  return match ? path.join(dir, match) : null;
}

export function mermaidPrunePlugin(): Plugin {
  let dagreChunkPath: string | null | undefined;
  return {
    name: "sage-mermaid-prune",
    apply: "build",
    enforce: "pre",
    buildStart() {
      dagreChunkPath = undefined;
    },
    resolveId(source, importer) {
      if (!importer) return;
      const from = importer.replaceAll("\\", "/");
      if (!from.includes("/node_modules/mermaid/")) return;
      if (source === "katex") return `${MERMAID_STUB_PREFIX}katex`;
      if (!source.startsWith(".")) return;
      const resolved = path
        .resolve(path.dirname(importer), source)
        .replaceAll("\\", "/");
      if (MERMAID_PRUNED_LAYOUTS.test(resolved)) {
        if (dagreChunkPath === undefined) {
          dagreChunkPath = findMermaidDagreChunk(path.dirname(importer));
        }
        return `${MERMAID_STUB_PREFIX}layout`;
      }
      if (MERMAID_PRUNED_DIAGRAMS.test(resolved)) {
        return `${MERMAID_STUB_PREFIX}diagram`;
      }
    },
    load(id) {
      if (!id.startsWith(MERMAID_STUB_PREFIX)) return;
      const kind = id.slice(MERMAID_STUB_PREFIX.length);
      if (kind === "katex") {
        return 'const E={"&":"&amp;","<":"&lt;",">":"&gt;","\\"":"&quot;","\'":"&#39;"};export default{renderToString:(s)=>String(s).replace(/[&<>"\']/g,(c)=>E[c])};';
      }
      if (kind === "layout") {
        if (dagreChunkPath) {
          const target = JSON.stringify(dagreChunkPath.replaceAll("\\", "/"));
          return `export const render = async (...args) => (await import(${target})).render(...args);`;
        }
        return 'export const render = () => { throw new Error("Layout engine omitted"); };';
      }
      return 'export const diagram = { parser: { parse() { throw new Error("Unsupported Mermaid diagram type"); } } };';
    },
  };
}
