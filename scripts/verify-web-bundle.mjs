import { gzipSync } from "node:zlib";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import ts from "typescript";
import { webBuildSourceFingerprint } from "./web-build-fingerprint.mjs";
import {
  measureWebBundlePaths,
  validateWebBundleManifest,
  verifyWebBundlePathBudgets,
} from "./web-bundle-paths.mjs";
import {
  measureLazyFeatures,
  parseLazyFeatureBudgets,
} from "./web-bundle-lazy-features.mjs";

const DESKTOP_NATIVE_TARGET = "desktop-native";
const BROWSER_FIXTURE_SENTINEL =
  "Simulated browser fixture — not live repository state.";
const BROWSER_BRIDGE_SENTINEL = "SAGE_DEV_BROWSER_BRIDGE";

function fail(message) {
  throw new Error(`web-bundle: ${message}`);
}

function json(file, label) {
  try {
    return JSON.parse(readFileSync(file, "utf8"));
  } catch {
    fail(`${label} is missing or malformed`);
  }
}

function emittedBuildTarget(root) {
  const target = json(
    path.join(root, "dist", ".sage-web-build-target.json"),
    "desktop build target evidence",
  );
  if (target.schemaVersion !== 1 || target.target !== DESKTOP_NATIVE_TARGET) {
    fail("desktop build target evidence is invalid");
  }
  return target.target;
}

function assetPath(root, file) {
  if (
    typeof file !== "string" ||
    !file.startsWith("assets/") ||
    file.includes("..") ||
    path.isAbsolute(file)
  ) {
    fail("manifest contains an escaping asset path");
  }
  const result = path.resolve(root, "dist", file);
  if (
    !result.startsWith(`${path.resolve(root, "dist", "assets")}${path.sep}`) ||
    !existsSync(result)
  )
    fail(`asset is missing: ${file}`);
  return result;
}

function gzipBytes(file) {
  const contents = readFileSync(file);
  if (contents.byteLength === 0) fail(`asset is empty: ${file}`);
  return gzipSync(contents).byteLength;
}

// The desktop build emits every chunk as `assets/[hash].js`: an 8-character
// base64url content hash, plus a numeric suffix when names collide. Chunks
// import siblings by `./<name>.js`, so a change to any shared chunk rewrites
// these names without touching the importing chunk's code. The specifier of
// each static import, `export … from` and dynamic `import()` that names such a
// chunk becomes a fixed token before a lazy budget, the initial closure or a
// startup path gzips it. The chunk is parsed, so the same text inside a
// string, template or comment is measured as written.
// The core total still subtracts the chunks' emitted sizes.
// Entry and core-total measurements stay as emitted.
const HASHED_CHUNK_SPECIFIER = /^\.\/([A-Za-z0-9_-]{8}\d*)\.js$/u;
// The bundler's deduplication suffix comes and goes with the sibling's name
// ("DVYjmKP2" in one build, "C8dRJxrK2" in the next, for the same importing
// code), so the whole name, suffix included, becomes one 8-character token.
const HASH_TOKEN = "x".repeat(8);
// Vite's preload helper lists the CSS a lazy chunk needs as
// `assets/<name>-<hash>.css` in the `__vite__mapDeps` array, so an unrelated
// stylesheet change renames those entries too. Only the hash is masked.
const HASHED_PRELOAD_DEPENDENCY =
  /^assets\/[A-Za-z0-9_.-]+-([A-Za-z0-9_-]{8})\.(?:css|js)$/u;

function importSpecifier(node) {
  if (
    (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) &&
    node.moduleSpecifier
  ) {
    return node.moduleSpecifier;
  }
  if (
    ts.isCallExpression(node) &&
    node.expression.kind === ts.SyntaxKind.ImportKeyword &&
    node.arguments.length > 0
  ) {
    return node.arguments[0];
  }
  return null;
}

export function normalizeHashedImports(source) {
  const file = ts.createSourceFile(
    "chunk.js",
    source,
    ts.ScriptTarget.Latest,
    false,
    ts.ScriptKind.JS,
  );
  // A chunk that does not parse cleanly is measured exactly as written.
  if (file.parseDiagnostics.length > 0) return source;
  const ranges = [];
  const maskPreloadDependencies = (node) => {
    if (ts.isStringLiteral(node)) {
      const match = HASHED_PRELOAD_DEPENDENCY.exec(node.text);
      const start = node.getStart(file) + 1;
      if (match && source.slice(start, start + node.text.length) === node.text)
        ranges.push([start + node.text.lastIndexOf(match[1]), match[1].length]);
      return;
    }
    ts.forEachChild(node, maskPreloadDependencies);
  };
  const visit = (node) => {
    if (
      ts.isVariableDeclaration(node) &&
      ts.isIdentifier(node.name) &&
      node.name.text === "__vite__mapDeps" &&
      node.initializer
    ) {
      maskPreloadDependencies(node.initializer);
      return;
    }
    const specifier = importSpecifier(node);
    if (
      specifier &&
      (ts.isStringLiteral(specifier) ||
        ts.isNoSubstitutionTemplateLiteral(specifier))
    ) {
      const match = HASHED_CHUNK_SPECIFIER.exec(specifier.text);
      const start = specifier.getStart(file) + 1;
      if (
        match &&
        source.slice(start, start + specifier.text.length) === specifier.text
      ) {
        ranges.push([start + 2, match[1].length]);
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(file);
  const parts = [];
  let end = 0;
  for (const [start, length] of ranges.sort((a, b) => a[0] - b[0])) {
    parts.push(source.slice(end, start), HASH_TOKEN);
    end = start + length;
  }
  parts.push(source.slice(end));
  return parts.join("");
}

/** Gzip of a chunk with hashed sibling chunk names masked. */
function maskedGzipBytes(contents) {
  return gzipSync(normalizeHashedImports(contents.toString("utf8"))).byteLength;
}

function lazyChunkGzipBytes(file) {
  if (!file.endsWith(".js")) return gzipBytes(file);
  const contents = readFileSync(file, "utf8");
  if (contents.length === 0) fail(`asset is empty: ${file}`);
  return gzipSync(normalizeHashedImports(contents)).byteLength;
}

export function verifyWebBundle(root) {
  const budgets = json(
    path.join(root, "docs/performance/budgets.json"),
    "budgets",
  );
  const entryLimit = budgets.bundle?.webEntryJsGzipBytes;
  const initialStaticClosureLimit =
    budgets.bundle?.webInitialStaticClosureGzipBytes;
  const totalLimit = budgets.bundle?.webTotalJsGzipBytes;
  const terminalLimit = budgets.bundle?.webTerminalLazyJsGzipBytes;
  const subagentLimit = budgets.bundle?.webSubagentLazyJsGzipBytes;
  const markdownLimit = budgets.bundle?.webMarkdownLazyJsGzipBytes;
  const mermaidLimit = budgets.bundle?.webMermaidLazyJsGzipBytes;
  if (
    !Number.isInteger(entryLimit) ||
    !Number.isInteger(initialStaticClosureLimit) ||
    !Number.isInteger(totalLimit) ||
    entryLimit < 1 ||
    initialStaticClosureLimit < 1 ||
    totalLimit < 1 ||
    (terminalLimit !== undefined &&
      (!Number.isInteger(terminalLimit) || terminalLimit < 1)) ||
    (subagentLimit !== undefined &&
      (!Number.isInteger(subagentLimit) || subagentLimit < 1)) ||
    (markdownLimit !== undefined &&
      (!Number.isInteger(markdownLimit) || markdownLimit < 1)) ||
    (mermaidLimit !== undefined &&
      (!Number.isInteger(mermaidLimit) || mermaidLimit < 1))
  )
    fail("web bundle limits are missing or invalid");
  const chunkManifestPath = path.join(root, "scripts/chunk-manifest.json");
  const manifestLazyFeatures = existsSync(chunkManifestPath)
    ? (json(chunkManifestPath, "chunk manifest").lazyFeatures ?? null)
    : null;
  const lazyFeatures = parseLazyFeatureBudgets(
    budgets.bundle?.lazyFeatureChunks,
    [
      "src/shell/terminal/TerminalDock.tsx",
      "src/shell/terminal/TerminalDockShell.tsx",
      "src/shell/agent/SubagentSurface.tsx",
      "src/features/artifacts/mermaidEngine.ts",
    ],
    manifestLazyFeatures,
  );
  const receipt = json(
    path.join(root, "dist/.sage-web-build-receipt.json"),
    "build receipt",
  );
  const emittedTarget = emittedBuildTarget(root);
  const source = webBuildSourceFingerprint(root);
  if (
    receipt.schemaVersion !== 2 ||
    receipt.target !== DESKTOP_NATIVE_TARGET ||
    receipt.target !== emittedTarget ||
    receipt.gzip !== "node:zlib.gzipSync defaults" ||
    receipt.source?.sha256 !== source.sha256 ||
    receipt.source?.files !== source.files
  )
    fail("build receipt is stale or invalid");
  const manifest = json(
    path.join(root, "dist/.vite/manifest.json"),
    "Vite manifest",
  );
  validateWebBundleManifest(manifest);
  const entries = Object.entries(manifest).filter(
    ([, record]) => record?.isEntry && record?.src === "index.html",
  );
  if (entries.length !== 1)
    fail("manifest must contain exactly one index.html entry");
  const entry = entries[0][1];
  if (!entry.file?.endsWith(".js"))
    fail("entry output is missing or not JavaScript");
  const initial = new Set();
  const initialCss = new Set();
  const visit = (record) => {
    if (!record || typeof record !== "object")
      fail("manifest import record is malformed");
    assetPath(root, record.file);
    for (const css of record.css ?? []) initialCss.add(assetPath(root, css));
    if (!record.file.endsWith(".js") || initial.has(record.file)) return;
    initial.add(record.file);
    for (const imported of record.imports ?? []) {
      if (typeof imported !== "string" || !manifest[imported])
        fail("manifest import is missing");
      visit(manifest[imported]);
    }
  };
  visit(entry);
  const entryGzipBytes = gzipBytes(assetPath(root, entry.file));
  // Startup closures mask hashed chunk names too: a lazy chunk's new name
  // changes the startup chunk that imports it without changing its code.
  const initialStaticClosureGzipBytes = [...initial].reduce(
    (sum, file) => sum + lazyChunkGzipBytes(assetPath(root, file)),
    0,
  );
  const assets = path.join(root, "dist/assets");
  if (!existsSync(assets)) fail("assets directory is missing");
  const jsFiles = readdirSync(assets).filter((file) => file.endsWith(".js"));
  if (jsFiles.length === 0) fail("no JavaScript assets were emitted");
  const totalGzipBytes = jsFiles.reduce(
    (sum, file) => sum + gzipBytes(path.join(assets, file)),
    0,
  );
  let terminalLazyGzipBytes = 0;
  let terminalLazyEmittedGzipBytes = 0;
  let subagentLazyGzipBytes = 0;
  let coreTotalGzipBytes = totalGzipBytes;
  let markdownLazyGzipBytes = 0;
  let mermaidLazyGzipBytes = 0;
  let mermaidLazyEmittedGzipBytes = 0;
  const reachable = new Set();
  const visitReachable = (key) => {
    if (reachable.has(key)) return;
    const record = manifest[key];
    if (!record) fail("manifest reachable import is missing");
    reachable.add(key);
    for (const imported of [
      ...(record.imports ?? []),
      ...(record.dynamicImports ?? []),
    ])
      visitReachable(imported);
  };
  visitReachable(entries[0][0]);
  if (markdownLimit !== undefined) {
    const markdown = Object.entries(manifest).filter(
      ([key, record]) =>
        record.name === "markdown-rendering" && reachable.has(key),
    );
    if (markdown.length !== 1)
      fail("markdown must own one reachable rendering chunk");
    const file = markdown[0][1].file;
    const paths = measureWebBundlePaths(root, manifest, maskedGzipBytes);
    if (initial.has(file) || paths.agentOneChat.files.includes(file))
      fail("markdown entered a startup static closure");
    markdownLazyGzipBytes = gzipBytes(assetPath(root, file));
    coreTotalGzipBytes -= markdownLazyGzipBytes;
    if (markdownLazyGzipBytes > markdownLimit)
      fail(
        `markdown lazy gzip ${markdownLazyGzipBytes} exceeds ${markdownLimit}`,
      );
  }
  if (mermaidLimit !== undefined) {
    const mermaidKey = "src/features/artifacts/mermaidEngine.ts";
    const mermaid = manifest[mermaidKey];
    if (
      !mermaid?.isDynamicEntry ||
      !mermaid.file?.endsWith(".js") ||
      !reachable.has(mermaidKey)
    ) {
      fail("mermaidEngine must be a reachable lazy JavaScript chunk");
    }
    if (
      Object.entries(manifest).some(
        ([key, other]) =>
          key !== mermaidKey && (other?.imports ?? []).includes(mermaidKey),
      )
    ) {
      fail("mermaidEngine is statically imported, so it is not lazy");
    }
    if (
      Object.entries(manifest).some(
        ([key, other]) => key !== mermaidKey && other?.file === mermaid.file,
      )
    ) {
      fail("mermaidEngine lazy chunk is shared with another manifest entry");
    }
    const withoutMermaid = new Set();
    const visitWithout = (key) => {
      if (withoutMermaid.has(key) || key === mermaidKey) return;
      const record = manifest[key];
      if (!record) fail("manifest reachable import is missing");
      withoutMermaid.add(key);
      for (const imported of [
        ...(record.imports ?? []),
        ...(record.dynamicImports ?? []),
      ])
        visitWithout(imported);
    };
    visitWithout(entries[0][0]);
    const filesWithoutMermaid = new Set(
      [...withoutMermaid].map((key) => manifest[key].file),
    );
    const mermaidReachable = new Set();
    const visitMermaid = (key) => {
      if (mermaidReachable.has(key)) return;
      const record = manifest[key];
      if (!record) fail("manifest reachable import is missing");
      if (
        key !== mermaidKey &&
        filesWithoutMermaid.has(record.file) &&
        !key.startsWith("node_modules/")
      )
        return;
      mermaidReachable.add(key);
      for (const imported of [
        ...(record.imports ?? []),
        ...(record.dynamicImports ?? []),
      ])
        visitMermaid(imported);
    };
    visitMermaid(mermaidKey);
    const mermaidFiles = [
      ...new Set(
        [...mermaidReachable]
          .filter(
            (key) =>
              manifest[key].file.endsWith(".js") &&
              !filesWithoutMermaid.has(manifest[key].file),
          )
          .map((key) => manifest[key].file),
      ),
    ].sort();
    const paths = measureWebBundlePaths(root, manifest, maskedGzipBytes);
    const pathFiles = new Set(
      Object.values(paths).flatMap((entryPath) => entryPath.files),
    );
    const mermaidDynamicFiles = [...mermaidReachable]
      .filter((key) => manifest[key].isDynamicEntry)
      .map((key) => manifest[key].file);
    if (
      mermaidFiles.length === 0 ||
      mermaidFiles.some((file) => initial.has(file) || pathFiles.has(file)) ||
      mermaidDynamicFiles.some(
        (file) => initial.has(file) || pathFiles.has(file),
      )
    ) {
      fail("mermaid entered a startup static closure");
    }
    mermaidLazyGzipBytes = mermaidFiles.reduce(
      (sum, file) => sum + lazyChunkGzipBytes(assetPath(root, file)),
      0,
    );
    mermaidLazyEmittedGzipBytes = mermaidFiles.reduce(
      (sum, file) => sum + gzipBytes(assetPath(root, file)),
      0,
    );
    coreTotalGzipBytes -= mermaidLazyEmittedGzipBytes;
  }
  if (terminalLimit !== undefined) {
    const terminalKey = "src/shell/terminal/TerminalDock.tsx";
    const terminal = manifest[terminalKey];
    if (
      !terminal?.isDynamicEntry ||
      !terminal.file?.endsWith(".js") ||
      !reachable.has(terminalKey)
    ) {
      fail("TerminalDock must be a reachable lazy JavaScript chunk");
    }
    if (
      Object.entries(manifest).some(
        ([key, record]) =>
          key !== terminalKey && record?.file === terminal.file,
      )
    ) {
      fail(
        "TerminalDock lazy emitted file is shared by another manifest entry",
      );
    }
    const terminalFile = assetPath(root, terminal.file);
    if (initial.has(terminal.file))
      fail("xterm TerminalDock entered initial static closure");
    if (
      !Array.isArray(terminal.css) ||
      terminal.css.length === 0 ||
      terminal.css.some((css) => {
        const resolved = assetPath(root, css);
        return (
          initialCss.has(resolved) ||
          Object.entries(manifest).some(
            ([key, record]) =>
              key !== terminalKey && record?.css?.includes(css),
          )
        );
      })
    ) {
      fail("xterm CSS must belong only to the lazy TerminalDock branch");
    }
    const packageJson = json(
      path.join(root, "package.json"),
      "package manifest",
    );
    const xtermPackages = Object.keys(packageJson.dependencies ?? {}).filter(
      (name) => name.startsWith("@xterm/"),
    );
    if (JSON.stringify(xtermPackages) !== JSON.stringify(["@xterm/xterm"])) {
      fail("only @xterm/xterm core is admitted; no xterm addons");
    }
    const sourceRoot = path.join(root, "src");
    const sourceImports = [];
    const scan = (directory) => {
      for (const entry of readdirSync(directory, { withFileTypes: true })) {
        const full = path.join(directory, entry.name);
        if (entry.isDirectory()) scan(full);
        else if (
          entry.isFile() &&
          /\.[cm]?[jt]sx?$/u.test(entry.name) &&
          !/\.test\.[cm]?[jt]sx?$/u.test(entry.name) &&
          readFileSync(full, "utf8").includes("@xterm/")
        ) {
          sourceImports.push(
            path.relative(root, full).replaceAll(path.sep, "/"),
          );
        }
      }
    };
    scan(sourceRoot);
    if (
      JSON.stringify(sourceImports) !== JSON.stringify([terminalKey]) ||
      !readFileSync(path.join(root, terminalKey), "utf8").includes(
        '"@xterm/xterm"',
      )
    ) {
      fail("@xterm must be imported only by TerminalDock");
    }
    if (readdirSync(assets).some((file) => file.endsWith(".map"))) {
      fail("TerminalDock production build must not emit source maps");
    }
    if (
      !readFileSync(terminalFile, "utf8").includes("xterm") ||
      jsFiles.some(
        (file) =>
          file !== path.basename(terminal.file) &&
          readFileSync(path.join(assets, file), "utf8").includes("xterm"),
      )
    ) {
      fail("xterm appears outside the TerminalDock lazy chunk");
    }
    const shellKey = "src/shell/terminal/TerminalDockShell.tsx";
    const shell = manifest[shellKey];
    if (
      !shell?.isDynamicEntry ||
      !shell.file?.endsWith(".js") ||
      !reachable.has(shellKey) ||
      !(shell.dynamicImports ?? []).includes(terminalKey) ||
      shell.file === terminal.file ||
      Object.entries(manifest).some(
        ([key, record]) => key !== shellKey && record?.file === shell.file,
      )
    ) {
      fail(
        "TerminalDockShell must be a separate reachable lazy terminal chrome chunk",
      );
    }
    const sharedKeys = (shell.imports ?? []).filter(
      (key) =>
        (terminal.imports ?? []).includes(key) &&
        manifest[key]?.name === "userTerminalDesktop",
    );
    if (sharedKeys.length !== 1)
      fail("Terminal lazy port chunk is missing or ambiguous");
    const portKey = sharedKeys[0];
    const port = manifest[portKey];
    if (!port?.file?.endsWith(".js") || !reachable.has(portKey))
      fail("Terminal lazy port chunk is missing or ambiguous");
    const terminalFiles = [terminal.file, shell.file, port.file];
    if (terminalFiles.some((file) => initial.has(file)))
      fail("Terminal lazy chunk entered initial static closure");
    if (
      Object.entries(manifest).some(
        ([key, record]) =>
          key !== shellKey &&
          key !== terminalKey &&
          key !== portKey &&
          [
            ...(record.imports ?? []),
            ...(record.dynamicImports ?? []),
          ].includes(portKey),
      )
    ) {
      fail("Terminal lazy port must be imported only by terminal chunks");
    }
    terminalLazyGzipBytes = terminalFiles.reduce(
      (sum, file) => sum + lazyChunkGzipBytes(assetPath(root, file)),
      0,
    );
    terminalLazyEmittedGzipBytes = terminalFiles.reduce(
      (sum, file) => sum + gzipBytes(assetPath(root, file)),
      0,
    );
    coreTotalGzipBytes -= terminalLazyEmittedGzipBytes;
  }
  if (subagentLimit !== undefined) {
    const subagentKey = "src/shell/agent/SubagentSurface.tsx";
    const subagent = manifest[subagentKey];
    if (
      !subagent?.isDynamicEntry ||
      !subagent.file?.endsWith(".js") ||
      !reachable.has(subagentKey) ||
      initial.has(subagent.file) ||
      Object.entries(manifest).some(
        ([key, record]) =>
          key !== subagentKey && record?.file === subagent.file,
      )
    ) {
      fail("SubagentSurface must own a reachable, noninitial lazy chunk");
    }
    subagentLazyGzipBytes = lazyChunkGzipBytes(assetPath(root, subagent.file));
    coreTotalGzipBytes -= gzipBytes(assetPath(root, subagent.file));
  }
  for (const file of jsFiles) {
    const source = readFileSync(path.join(assets, file), "utf8");
    if (source.includes(BROWSER_FIXTURE_SENTINEL)) {
      fail("desktop artifact contains a browser fixture sentinel");
    }
    if (source.includes(BROWSER_BRIDGE_SENTINEL)) {
      fail("desktop artifact contains the browser bridge");
    }
  }
  const lazyFeatureChunks = measureLazyFeatures({
    manifest,
    entryKey: entries[0][0],
    reachable,
    initial,
    isInitialCss: (css) => initialCss.has(assetPath(root, css)),
    features: lazyFeatures,
    gzipFile: (file) => lazyChunkGzipBytes(assetPath(root, file)),
  });
  for (const feature of Object.values(lazyFeatureChunks))
    for (const file of feature.files)
      coreTotalGzipBytes -= gzipBytes(assetPath(root, file));
  const exceeded = [];
  if (entryGzipBytes > entryLimit)
    exceeded.push(`entry gzip ${entryGzipBytes} exceeds ${entryLimit}`);
  if (initialStaticClosureGzipBytes > initialStaticClosureLimit) {
    exceeded.push(
      `initial static closure gzip ${initialStaticClosureGzipBytes} exceeds ${initialStaticClosureLimit}`,
    );
  }
  if (coreTotalGzipBytes > totalLimit)
    exceeded.push(
      `core total gzip excluding budgeted lazy chunks ${coreTotalGzipBytes} exceeds ${totalLimit}`,
    );
  if (terminalLimit !== undefined && terminalLazyGzipBytes > terminalLimit)
    exceeded.push(
      `terminal lazy gzip ${terminalLazyGzipBytes} exceeds ${terminalLimit}`,
    );
  if (subagentLimit !== undefined && subagentLazyGzipBytes > subagentLimit)
    exceeded.push(
      `subagent lazy gzip ${subagentLazyGzipBytes} exceeds ${subagentLimit}`,
    );
  if (mermaidLimit !== undefined && mermaidLazyGzipBytes > mermaidLimit)
    exceeded.push(
      `mermaid lazy gzip ${mermaidLazyGzipBytes} exceeds ${mermaidLimit}`,
    );
  if (exceeded.length) fail(exceeded.join("; "));
  const paths = measureWebBundlePaths(root, manifest, maskedGzipBytes);
  verifyWebBundlePathBudgets(paths, budgets.bundle?.webPathJsGzipBytes);
  return {
    paths,
    entryGzipBytes,
    initialStaticClosureGzipBytes,
    totalGzipBytes,
    terminalLazyGzipBytes,
    terminalLazyEmittedGzipBytes,
    subagentLazyGzipBytes,
    markdownLazyGzipBytes,
    mermaidLazyGzipBytes,
    mermaidLazyEmittedGzipBytes,
    lazyFeatureChunks,
    coreTotalGzipBytes,
    initialFiles: [...initial].sort(),
    jsFiles: jsFiles.sort(),
  };
}

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  try {
    console.log(JSON.stringify(verifyWebBundle(root), null, 2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
