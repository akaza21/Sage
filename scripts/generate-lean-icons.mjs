import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import * as Lucide from "lucide-react";
import { JSDOM } from "jsdom";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";
import prettier from "prettier";

const names =
  `AlertTriangle Archive ArrowDown ArrowLeft ArrowRight ArrowRightLeft ArrowUp Bot Box Braces Brain CaseSensitive Check ChevronDown ChevronLeft ChevronRight ChevronUp Circle CircleAlert CircleDot CircleX Columns2 Command Copy Download Ellipsis Eye FileCode2 FileDiff FileImage FileJson FileLock FilePenLine FilePlus2 FileSearch FileSpreadsheet FileText Files Folder FolderInput FolderOpen FolderPlus Folders GitBranch GitCompareArrows Globe Globe2 Hand History Home Image Info Laptop LayoutGrid Lightbulb Link2 List ListChecks ListFilter ListTree LoaderCircle Lock Maximize2 MessageCircleQuestion MessageSquare MessageSquarePlus Mic Minus NotebookText PanelLeftClose PanelLeftOpen PanelRightClose Paperclip Pencil PictureInPicture2 Pin PinOff Plus RefreshCw Regex Replace ReplaceAll RotateCcw RotateCw Search Settings ShieldCheck SlidersHorizontal Sparkles Square SquareArrowOutUpRight SquareFunction SquarePen Target TerminalSquare Trash2 Unlink2 WholeWord Workflow X`.split(
    " ",
  );
// Drawn only by lazily loaded parts: they go to leanIconNodesLazy.ts, which
// the leanIcons barrel does not re-export, so startup chunks skip them.
const lazy = new Set(
  `Bot Box Brain ChevronLeft ChevronUp CircleDot Columns2 Download FolderInput Folders Globe Image LayoutGrid Lightbulb List ListChecks ListFilter Lock Maximize2 MessageCircleQuestion Minus Paperclip PictureInPicture2 Pin PinOff ReplaceAll RotateCw SquareArrowOutUpRight SquareFunction Target Unlink2 WholeWord Workflow`.split(
    " ",
  ),
);
const aliases = {
  MoreHorizontal: "Ellipsis",
  TriangleAlert: "AlertTriangle",
  XCircle: "CircleX",
};
const BARREL_FILES = 4;

const PRIMITIVE_SPECS = [
  ["c", "circle", ["cx", "cy", "r"]],
  ["l", "line", ["x1", "x2", "y1", "y2"]],
  ["r", "rect", ["width", "height", "x", "y", "rx", "ry"]],
  ["x", "rect", ["x", "y", "width", "height", "rx", "ry"]],
];

function encodeNode(tag, attributes) {
  const keys = Object.keys(attributes);
  if (tag === "path" && keys.length === 1 && keys[0] === "d")
    return attributes.d;
  for (const [code, name, order] of PRIMITIVE_SPECS) {
    if (
      tag === name &&
      keys.length <= order.length &&
      keys.every((k, i) => k === order[i])
    ) {
      return `${code}:${keys.map((k) => attributes[k]).join(",")}`;
    }
  }
  return [tag, attributes];
}

function source(name) {
  const markup = renderToStaticMarkup(createElement(Lucide[name]));
  const svg = new JSDOM(markup, { contentType: "image/svg+xml" }).window
    .document.documentElement;
  const cssClass = svg.getAttribute("class").replace(/^lucide lucide-/, "");
  const nodes = [...svg.children].map((element) => {
    const attributes = Object.fromEntries(
      [...element.attributes].map((attribute) => [
        attribute.name.replace(/-([a-z])/g, (_, letter) =>
          letter.toUpperCase(),
        ),
        attribute.value,
      ]),
    );
    return encodeNode(element.localName, attributes);
  });
  const packed = nodes.every((n) => typeof n === "string" && !n.includes("|"))
    ? `${cssClass}|${nodes.join("|")}`
    : null;
  if (packed === null) throw new Error(`Unsupported icon nodes for ${name}`);
  return `export const ${name} = /* @__PURE__ */ leanIcon(${JSON.stringify(packed)});`;
}

const barrel = names.filter((name) => !lazy.has(name));
const perFile = Math.ceil(barrel.length / BARREL_FILES);
const header = `import { lucideIcon as leanIcon } from "./leanIconCore";\n`;
const files = Array.from({ length: BARREL_FILES }, (_, index) => {
  const group = barrel.slice(index * perFile, (index + 1) * perFile);
  const own = Object.entries(aliases).filter(([, target]) =>
    group.includes(target),
  );
  const aliasLine = own.length
    ? `export { ${own.map(([alias, target]) => `${target} as ${alias}`).join(", ")} };\n`
    : "";
  return [
    `leanIconNodes${index + 1}.ts`,
    `${header}${group.map(source).join("\n")}\n${aliasLine}`,
  ];
});
const lazyAliases = Object.entries(aliases).filter(([, target]) =>
  lazy.has(target),
);
const lazyAliasLine = lazyAliases.length
  ? `export { ${lazyAliases.map(([alias, target]) => `${target} as ${alias}`).join(", ")} };\n`
  : "";
files.push([
  "leanIconNodesLazy.ts",
  `${header}\n// Icons only lazily loaded parts draw. They are imported from here, never\n// through leanIcons, so the startup chunks that hold that barrel skip them.\n${names
    .filter((name) => lazy.has(name))
    .map(source)
    .join("\n")}\n${lazyAliasLine}`,
]);

const root = path.dirname(fileURLToPath(import.meta.url));
for (const [name, text] of files) {
  const file = path.resolve(root, "../src/ui", name);
  const formatted = await prettier.format(text, { filepath: file });
  if (process.argv.includes("--check")) {
    if (readFileSync(file, "utf8") !== formatted)
      throw new Error(`${file} differs from pinned Lucide geometry`);
  } else {
    writeFileSync(file, formatted);
  }
}
