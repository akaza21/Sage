import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import ts from "typescript";

import { acpTransportParityErrors } from "./acp-transport-parity.mjs";
import { browserTestPolicyErrors } from "./browser-test-policy.mjs";
import { cargoFeaturePolicyErrors } from "./cargo-feature-policy.mjs";
import {
  crateManifestHygieneErrors,
  workspaceLayeringErrors,
} from "./cargo-layering-policy.mjs";
import {
  readMemberRustSources,
  targetDependencyErrors,
} from "./cargo-target-deps-policy.mjs";
import { testSupportGraphErrors } from "./cargo-test-support-policy.mjs";
import { cssHygienePolicyErrors } from "./css-hygiene-policy.mjs";
import { cssInlineControlPolicyErrors } from "./css-inline-control-policy.mjs";
import { cssScalePolicyErrors } from "./css-scale-policy.mjs";
import { cssTokenPolicyErrors } from "./css-token-policy.mjs";
import {
  cssHighlightPolicyErrors,
  discoverSourceFilesWithCssBound,
} from "./css-highlight-policy.mjs";
import { workbenchTransportParityErrors } from "./workbench-transport-parity.mjs";
import { packageResourcePolicyErrors } from "./package-resource-policy.mjs";
import { eslintDisableRatchetErrors } from "./eslint-disable-ratchet.mjs";
import { lineCountRatchetErrors } from "./line-count-ratchet.mjs";
import {
  SMALL_TS_FILE_LINE_THRESHOLD,
  isSmallTsRatchetFile,
  productionLineCount,
  smallTsFileRatchetErrors,
} from "./small-ts-files-ratchet.mjs";
export {
  SMALL_TS_FILE_LINE_THRESHOLD,
  isSmallTsRatchetFile,
  smallTsFileRatchetErrors,
};
import {
  PENDING_DIRECT_SQLITE_FILES,
  PENDING_STRING_ERROR_NEWTYPE_FILES,
  directSqliteErrors,
  pendingRuleErrors,
  rustSrcIncludeTargetErrors,
  stringErrorNewtypeErrors,
  unboundedStdChannelErrors,
} from "./rust-source-policy.mjs";
import {
  isRustTestPath,
  rustProductionCode,
  rustTestOnlyFiles,
  splitRustCfgTestItems,
} from "./lib/rust-source.mjs";

export function rustProductionCapLineCount(source) {
  return productionLineCount(splitRustCfgTestItems(source).production);
}

const reviewedSpawnModules = new Map([
  ["crates/sage-git/src/process.rs", "Git CLI execution boundary"],
  [
    "crates/sage-acp-core/src/process/unix/spawn.rs",
    "Contained ACP harness launch on Unix",
  ],
  ["src-tauri/src/user_terminal/unix.rs", "User terminal shell launch on Unix"],
  [
    "src-tauri/src/commands/project/app_preview/runtime/lifecycle.rs",
    "User-requested app preview server",
  ],
  [
    "crates/sage-acp-core/src/harness_discovery/version_probe.rs",
    "Bounded harness version discovery",
  ],
  [
    "crates/sage-workspace/src/search/helper_process.rs",
    "Bounded workspace search helper",
  ],
  [
    "src-tauri/src/voice_input/supervisor.rs",
    "Out-of-process offline Parakeet voice worker",
  ],
  ["src-tauri/src/commands/acp/claude_auth.rs", "Claude Code sign-in"],
  [
    "src-tauri/src/commands/acp/standard_auth.rs",
    "Generic Standard ACP terminal sign-in launcher",
  ],
  [
    "crates/sage-acp-core/src/system_browser.rs",
    "Validated HTTPS system browser opener on macOS and Linux",
  ],
  [
    "crates/sage-acp-service/src/pull_requests.rs",
    "Bounded fixed-argv gh pr view metadata cache",
  ],
  [
    "crates/sage-binding-claude/src/sdk/probe.rs",
    "Bounded Claude Code model probe",
  ],
  [
    "crates/sage-binding-codex/src/discovery/probe.rs",
    "Bounded Codex model probe",
  ],
  ["crates/sage-binding-pi/src/probe.rs", "Bounded Pi model probe"],
  [
    "crates/sage-acp-core/src/native_probe.rs",
    "Bounded passive model probe stdio exchange for Pi and Claude Code",
  ],
  [
    "crates/sage-binding-acp/src/antigravity_probe.rs",
    "Bounded Antigravity model probe and generic Standard ACP auth handshake",
  ],
  [
    "crates/sage-binding-pi/src/title_launch.rs",
    "Admitted Pi title launch with the main session's configuration",
  ],
  [
    "crates/sage-binding-pi/src/test_support/titles.rs",
    "Test-support Pi title runtime over a caller-built fixture command",
  ],
  [
    "crates/sage-acp-core/src/title_process.rs",
    "Bounded no-session Pi and Claude Code title process with tree cleanup",
  ],
  [
    "crates/sage-binding-claude/src/sdk/title_request.rs",
    "Bounded no-session Claude Code title process with tree cleanup",
  ],
  [
    "crates/sage-test-fixtures/src/fixture/process_ops.rs",
    "Feature-gated adversarial process fixture",
  ],
  [
    "src-tauri/src/browser/devtools/cdp_lane/chromium.rs",
    "Feature-gated Chromium measurement lane",
  ],
  [
    "crates/sage-test-support/src/test_executable.rs",
    "Test-only executable fixture writer",
  ],
  [
    "crates/sage-test-support/src/console_window_fixture.rs",
    "Test-only console window fixture",
  ],
  [
    "crates/sage-test-support/src/factories.rs",
    "Test-only git fixture repository helper",
  ],
]);

const frontendSecurityPatterns = [
  [/\bdangerouslySetInnerHTML\b/u, "dangerouslySetInnerHTML"],
  [/\.\s*innerHTML\s*=(?!=)/u, "innerHTML assignment"],
  [/\beval\s*\(/u, "eval"],
  [/\bnew\s+Function\s*\(/u, "Function constructor"],
];
const rustProcessPattern =
  /\bCommand\s*::\s*new\s*\(|\bstd\s*::\s*process\s*::\s*Command\b/u;
// Rust sources of the app crate and of every workspace crate.
const rustSourcePath = /^(?:src-tauri|crates\/[^/]+)\/src\/.+\.rs$/u;
const testSourcePath =
  /(?:^|\/)tests(?:\/|\.rs$)|_tests\.rs$|\.test\.[cm]?[jt]sx?$/u;

const rustFlatToken =
  /r(#+)?"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\.|[^'\\])'|\/\/[^\n]*/uy;
const rustBlockCommentOpen = "/*";
const rustBlockCommentClose = "*/";

function blankRustToken(token) {
  return token.replace(/[^\n]/gu, " ");
}

// Returns the end offset of the block comment opening at `start`. Rust block
// comments nest, so each `/*` needs its own `*/`. An unterminated comment
// runs to the end of the source.
function rustBlockCommentEnd(source, start) {
  let depth = 0;
  let index = start;
  while (index < source.length) {
    if (source.startsWith(rustBlockCommentOpen, index)) {
      depth += 1;
      index += rustBlockCommentOpen.length;
    } else if (source.startsWith(rustBlockCommentClose, index)) {
      depth -= 1;
      index += rustBlockCommentClose.length;
      if (depth === 0) return index;
    } else {
      index += 1;
    }
  }
  return source.length;
}

function maskRustLiteralsAndComments(source) {
  let masked = "";
  let index = 0;
  while (index < source.length) {
    if (source.startsWith(rustBlockCommentOpen, index)) {
      const end = rustBlockCommentEnd(source, index);
      masked += blankRustToken(source.slice(index, end));
      index = end;
      continue;
    }
    rustFlatToken.lastIndex = index;
    const token = rustFlatToken.exec(source)?.[0];
    if (token) {
      masked += blankRustToken(token);
      index += token.length;
    } else {
      masked += source[index];
      index += 1;
    }
  }
  return masked;
}

function rustProductionSource(source) {
  // Mask literals and comments before balancing test-module braces. Preserve
  // offsets so a test module cannot hide production code that follows it.
  const masked = maskRustLiteralsAndComments(source);
  const testModule =
    /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/gu;
  let result = "";
  let previousEnd = 0;
  for (const match of masked.matchAll(testModule)) {
    if (match.index < previousEnd) continue;
    let end = match.index + match[0].length;
    let depth = 1;
    while (end < masked.length && depth > 0) {
      if (masked[end] === "{") depth += 1;
      if (masked[end] === "}") depth -= 1;
      end += 1;
    }
    result += masked.slice(previousEnd, match.index);
    previousEnd = end;
  }
  return result + masked.slice(previousEnd);
}

export function sourceSecurityErrors(file, source) {
  const relative = canonicalRelative(file);
  if (testSourcePath.test(relative)) return [];
  if (relative.startsWith("src/")) {
    return frontendSecurityPatterns
      .filter(([pattern]) => pattern.test(source))
      .map(
        ([, description]) => `${relative} contains forbidden ${description}.`,
      );
  }
  if (
    rustSourcePath.test(relative) &&
    !reviewedSpawnModules.has(relative) &&
    rustProcessPattern.test(rustProductionSource(source))
  ) {
    return [`${relative} creates processes outside a reviewed spawn module.`];
  }
  return [];
}

// Test doubles (`struct FakeX`, `MockX`, `StubX`) belong in tests: cfg(test)
// items, test files, cfg(test)-declared modules, and the fixture and
// test-support trees. `testOnlyFiles` holds the cfg(test)-declared modules.
const testDoubleStruct = /\bstruct\s+((?:Fake|Mock|Stub)\w*)/gu;

export function testDoubleStructErrors(
  file,
  source,
  testOnlyFiles = new Set(),
) {
  const relative = canonicalRelative(file);
  if (
    !rustSourcePath.test(relative) ||
    testSourcePath.test(relative) ||
    isRustTestPath(relative) ||
    testOnlyFiles.has(relative)
  ) {
    return [];
  }
  return [...rustProductionCode(source).matchAll(testDoubleStruct)].map(
    (match) =>
      `${relative} declares test double struct ${match[1]} in production code; gate it behind cfg(test) or move it to test_support or a fixture module.`,
  );
}

const crateRustSourcePath = /^crates\/[^/]+\/src\/.+\.rs$/u;
const rustFnDecl =
  /\b(?:pub(?:\s*\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern(?:\s+[^\s{;]+)?\s+)?fn\s+(?:r#)?(\w+)/gu;
const untypedErrs = new Set([
  "String",
  "std::string::String",
  "alloc::string::String",
  "()",
]);

function findUntypedResultError(ret) {
  for (const m of ret.matchAll(/\bResult\s*</gu)) {
    let i = m.index + m[0].length;
    let depth = 1;
    let comma = -1;
    for (; i < ret.length && depth > 0; i += 1) {
      const ch = ret[i];
      if ("<([".includes(ch)) depth += 1;
      else if (ch === ")" || ch === "]" || (ch === ">" && ret[i - 1] !== "-"))
        depth -= 1;
      else if (ch === "," && depth === 1 && comma < 0) comma = i;
    }
    const err =
      depth === 0 && comma >= 0
        ? ret
            .slice(comma + 1, i - 1)
            .replace(/\s+/gu, "")
            .replace(/,$/u, "")
            .replace(/^::/u, "")
        : "";
    if (untypedErrs.has(err)) return err;
  }
  return null;
}

function isInsidePubTrait(prod, pos) {
  let depth = 0;
  for (let i = pos - 1; i >= 0; i -= 1) {
    if (prod[i] === "}") depth += 1;
    else if (prod[i] === "{" && depth-- === 0) {
      let s = i;
      while (s > 0 && !";{}".includes(prod[s - 1])) s -= 1;
      return /\bpub\s+(?:unsafe\s+)?trait\b/u.test(prod.slice(s, i));
    }
  }
  return false;
}

export function crateUntypedResultErrors(file, source, testOnly = new Set()) {
  const rel = canonicalRelative(file);
  if (!crateRustSourcePath.test(rel) || testSourcePath.test(rel)) return [];
  if (isRustTestPath(rel) || testOnly.has(rel)) return [];
  const prod = rustProductionCode(source);
  const errors = [];
  for (const m of prod.matchAll(rustFnDecl)) {
    let i = m.index + m[0].length;
    let angle = 0;
    let paren = 0;
    let bracket = 0;
    let arrow = -1;
    let done = false;
    for (; i < prod.length; i += 1) {
      const ch = prod[i];
      if (ch === "(") paren += 1;
      else if (ch === ")") {
        paren -= 1;
        if (!paren && !angle && !bracket) done = true;
      } else if (ch === "[") bracket += 1;
      else if (ch === "]") bracket -= 1;
      else if (ch === "<") angle += 1;
      else if (ch === ">" && prod[i - 1] !== "-")
        angle = Math.max(0, angle - 1);
      else if (!paren && !bracket && !angle) {
        if (done && arrow < 0 && ch === "-" && prod[i + 1] === ">") arrow = i;
        else if (ch === "{" || ch === ";") break;
      }
    }
    if (arrow < 0) continue;
    const isPub = /^pub(?!\s*\()\b/u.test(prod.slice(m.index, i));
    if (!isPub && !isInsidePubTrait(prod, m.index)) continue;
    const err = findUntypedResultError(
      prod.slice(arrow + 2, i).replace(/\bwhere\b[\s\S]*$/u, ""),
    );
    if (err) {
      const kind = isPub ? "pub fn" : "pub trait fn";
      errors.push(
        `${rel} exposes untyped Result<_, ${err}> on ${kind} ${m[1]}; return a typed crate error instead.`,
      );
    }
  }
  return errors;
}

// A pure data/table TypeScript module holds only imports, re-exports, type
// aliases, interfaces, and `const` data: no function, arrow function, method,
// accessor, class, or JSX anywhere. Such tables are exempt from the
// production line cap because their length is data, not logic.
const pureDataStatementKinds = new Set([
  ts.SyntaxKind.ImportDeclaration,
  ts.SyntaxKind.ExportDeclaration,
  ts.SyntaxKind.TypeAliasDeclaration,
  ts.SyntaxKind.InterfaceDeclaration,
  ts.SyntaxKind.VariableStatement,
]);
const logicNodeKinds = new Set([
  ts.SyntaxKind.FunctionDeclaration,
  ts.SyntaxKind.FunctionExpression,
  ts.SyntaxKind.ArrowFunction,
  ts.SyntaxKind.MethodDeclaration,
  ts.SyntaxKind.GetAccessor,
  ts.SyntaxKind.SetAccessor,
  ts.SyntaxKind.Constructor,
  ts.SyntaxKind.ClassDeclaration,
  ts.SyntaxKind.ClassExpression,
  ts.SyntaxKind.JsxElement,
  ts.SyntaxKind.JsxSelfClosingElement,
  ts.SyntaxKind.JsxFragment,
  ts.SyntaxKind.ConditionalExpression,
  ts.SyntaxKind.TaggedTemplateExpression,
  ts.SyntaxKind.AwaitExpression,
  ts.SyntaxKind.YieldExpression,
  ts.SyntaxKind.DeleteExpression,
  ts.SyntaxKind.VoidExpression,
  ts.SyntaxKind.MetaProperty,
]);
const assignmentOperators = new Set([
  ts.SyntaxKind.EqualsToken,
  ts.SyntaxKind.PlusEqualsToken,
  ts.SyntaxKind.MinusEqualsToken,
  ts.SyntaxKind.AsteriskEqualsToken,
  ts.SyntaxKind.AsteriskAsteriskEqualsToken,
  ts.SyntaxKind.SlashEqualsToken,
  ts.SyntaxKind.PercentEqualsToken,
  ts.SyntaxKind.LessThanLessThanEqualsToken,
  ts.SyntaxKind.GreaterThanGreaterThanEqualsToken,
  ts.SyntaxKind.GreaterThanGreaterThanGreaterThanEqualsToken,
  ts.SyntaxKind.AmpersandEqualsToken,
  ts.SyntaxKind.BarEqualsToken,
  ts.SyntaxKind.CaretEqualsToken,
  ts.SyntaxKind.BarBarEqualsToken,
  ts.SyntaxKind.AmpersandAmpersandEqualsToken,
  ts.SyntaxKind.QuestionQuestionEqualsToken,
]);

export function isPureDataModule(file, source) {
  const relative = canonicalRelative(file);
  if (!relative.endsWith(".ts") || relative.endsWith(".d.ts")) return false;
  const sourceFile = ts.createSourceFile(
    relative,
    source,
    ts.ScriptTarget.Latest,
    false,
    ts.ScriptKind.TS,
  );
  if (sourceFile.parseDiagnostics?.length > 0) return false;
  for (const statement of sourceFile.statements) {
    if (!pureDataStatementKinds.has(statement.kind)) return false;
    if (
      statement.kind === ts.SyntaxKind.VariableStatement &&
      (statement.declarationList.flags & ts.NodeFlags.Const) === 0
    ) {
      return false;
    }
  }
  let pure = true;
  const visit = (node) => {
    if (!pure) return;
    if (
      logicNodeKinds.has(node.kind) ||
      (node.kind === ts.SyntaxKind.BinaryExpression &&
        assignmentOperators.has(node.operatorToken.kind)) ||
      ((node.kind === ts.SyntaxKind.PrefixUnaryExpression ||
        node.kind === ts.SyntaxKind.PostfixUnaryExpression) &&
        (node.operator === ts.SyntaxKind.PlusPlusToken ||
          node.operator === ts.SyntaxKind.MinusMinusToken))
    ) {
      pure = false;
      return;
    }
    ts.forEachChild(node, visit);
  };
  ts.forEachChild(sourceFile, visit);
  return pure;
}

const root = process.cwd();
const failures = [];

async function readJson(relativePath) {
  return JSON.parse(await readFile(path.join(root, relativePath), "utf8"));
}

function fail(message) {
  failures.push(message);
}

async function filesBelow(relativeDirectory) {
  const directory = path.join(root, relativeDirectory);
  const entries = await readdir(directory, { withFileTypes: true });
  const files = [];

  for (const entry of entries) {
    const relativePath = path.join(relativeDirectory, entry.name);
    if (entry.isDirectory()) {
      files.push(...(await filesBelow(relativePath)));
    } else {
      files.push(relativePath);
    }
  }

  return files;
}

function canonicalRelative(value) {
  return value.split(path.sep).join("/");
}

async function runPolicyChecks() {
  const tauriConfig = await readJson("src-tauri/tauri.conf.json");
  const tauriWindowsConfig = await readJson(
    "src-tauri/tauri.windows.conf.json",
  );
  const contractDirectory = "src-tauri/testdata/acp/contracts";
  const fixtureVectors = await readJson(
    `${contractDirectory}/fixture-vectors-v1.json`,
  );
  const packageCargoToml = await readFile(
    path.join(root, "src-tauri/Cargo.toml"),
    "utf8",
  );
  const csp = tauriConfig.app?.security?.csp;
  const devCsp = tauriConfig.app?.security?.devCsp;

  if (csp === null || csp === undefined) {
    fail("Tauri CSP must be enabled.");
  }

  if (typeof csp === "string" && csp.trim().length === 0) {
    fail("Tauri CSP must not be empty.");
  }

  const productionCspText = JSON.stringify(csp);
  for (const forbidden of [
    "ws://127.0.0.1:1420",
    "http://127.0.0.1:1420",
    "ws://localhost",
    "http://localhost",
    "'unsafe-eval'",
  ]) {
    if (productionCspText.includes(forbidden)) {
      fail(
        `Production CSP contains forbidden development source: ${forbidden}`,
      );
    }
  }

  if (
    csp?.["script-src"] !== "'self'" ||
    csp?.["connect-src"] !==
      "'self' ipc: http://ipc.localhost http://tauri.localhost"
  ) {
    fail(
      "Production script/connect CSP must match the reviewed exact allowlist.",
    );
  }

  for (const [label, policy] of [
    ["Production", csp],
    ["Development", devCsp],
  ]) {
    for (const directive of ["object-src", "base-uri", "form-action"]) {
      if (policy?.[directive] !== "'none'") {
        fail(`${label} CSP must set ${directive} to 'none'.`);
      }
    }
  }

  if (
    devCsp?.["connect-src"] !==
    "'self' ipc: http://ipc.localhost http://tauri.localhost ws://127.0.0.1:1420 http://127.0.0.1:1420"
  ) {
    fail("Development CSP must add only the exact loopback Vite origins.");
  }

  const expectedWindowsTargets = ["nsis"];
  const windowsBundle = tauriWindowsConfig.bundle;
  const windowsWebview = windowsBundle?.windows?.webviewInstallMode;
  if (
    JSON.stringify(windowsBundle?.targets) !==
      JSON.stringify(expectedWindowsTargets) ||
    windowsWebview?.type !== "downloadBootstrapper" ||
    windowsWebview?.silent !== true
  ) {
    fail(
      "Windows production-default packaging must explicitly use NSIS and the silent WebView2 download bootstrapper.",
    );
  }

  for (const error of await packageResourcePolicyErrors({
    tauriRoot: path.join(root, "src-tauri"),
    bundle: tauriConfig.bundle,
    windowsBundle,
  })) {
    fail(error);
  }

  for (const error of cargoFeaturePolicyErrors(packageCargoToml)) fail(error);

  const capabilities = await readJson("src-tauri/capabilities/main.json");
  try {
    const { validateMainCapabilityPermissions } =
      await import("./check-policy-permissions.mjs");
    validateMainCapabilityPermissions(capabilities);
  } catch (error) {
    fail(error.message);
  }

  const packageJson = await readJson("package.json");
  const allPackages = {
    ...(packageJson.dependencies ?? {}),
    ...(packageJson.devDependencies ?? {}),
  };
  const forbiddenPackages = [
    "electron",
    "monaco-editor",
    "node-pty",
    "simple-git",
    "isomorphic-git",
  ];

  for (const dependency of forbiddenPackages) {
    if (dependency in allPackages) {
      fail(`Forbidden core dependency: ${dependency}`);
    }
  }

  const cargoToml = await readFile(
    path.join(root, "src-tauri/Cargo.toml"),
    "utf8",
  );
  // External crates are pinned once, in the workspace manifest; members only
  // opt in with `.workspace = true` and choose whether a dependency is optional.
  const workspaceCargoToml = await readFile(
    path.join(root, "Cargo.toml"),
    "utf8",
  );
  const crateManifestPaths = (await readdir(path.join(root, "crates")))
    .sort()
    .map((crate) => `crates/${crate}/Cargo.toml`);
  const crateManifests = await Promise.all(
    crateManifestPaths.map((file) => readFile(path.join(root, file), "utf8")),
  );
  const cargoManifests = [cargoToml, workspaceCargoToml, ...crateManifests];
  for (const [file, manifest] of [
    ["src-tauri/Cargo.toml", cargoToml],
    ...crateManifestPaths.map((file, index) => [file, crateManifests[index]]),
  ]) {
    for (const error of memberDependencyErrors(file, manifest)) fail(error);
    for (const error of crateManifestHygieneErrors(file, manifest)) fail(error);
  }
  const cargoMetadata = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--format-version", "1", "--all-features", "--locked"],
      {
        cwd: root,
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
      },
    ),
  );
  for (const error of testSupportGraphErrors(cargoMetadata)) fail(error);
  for (const error of workspaceLayeringErrors(cargoMetadata)) fail(error);
  for (const error of targetDependencyErrors(
    cargoMetadata,
    readMemberRustSources,
  )) {
    fail(error);
  }
  const nativeLibrary = await readFile(
    path.join(root, "src-tauri/src/lib.rs"),
    "utf8",
  );
  const viteConfig = await readFile(path.join(root, "vite.config.ts"), "utf8");
  const acpProtocolContract = await readJson(
    `${contractDirectory}/protocol-contract-v1.json`,
  );
  const projectionEvent = acpProtocolContract.projectionEvent?.name;
  const nativeState = await readFile(
    path.join(root, "src-tauri/src/state.rs"),
    "utf8",
  );
  const frontendAcpDesktop = await readFile(
    path.join(root, "src/services/acpDesktop.ts"),
    "utf8",
  );

  const cspFixture = fixtureVectors.cases?.find(
    (fixtureCase) => fixtureCase.id === "csp-production-and-development",
  );
  const cspBuilds = cspFixture?.steps?.[0]?.builds;
  const productionConnectSrc = csp?.["connect-src"]?.split(/\s+/u) ?? [];
  const developmentConnectSrc = devCsp?.["connect-src"]?.split(/\s+/u) ?? [];
  const productionConnectSet = new Set(productionConnectSrc);
  const cspObservation = {
    cspDisabled: csp === null || csp === undefined,
    unsafeEvalAdded:
      String(csp?.["script-src"]).includes("unsafe-eval") ||
      String(devCsp?.["script-src"]).includes("unsafe-eval"),
    productionConnectSrcExact: productionConnectSrc,
    developmentConnectSrcAdditionalExact: developmentConnectSrc.filter(
      (source) => !productionConnectSet.has(source),
    ),
    productionForbidden: [
      "ws://127.0.0.1:1420",
      "http://127.0.0.1:1420",
      "http://localhost:*",
      "ws://localhost:*",
      "remote-script",
      "new-scheme",
      "unsafe-eval",
    ].filter((source) => !productionCspText.includes(source)),
    scriptSrcExact: csp?.["script-src"]?.split(/\s+/u) ?? [],
    rawAdapterEndpointExposed:
      /commands::(?:raw|fixture|adapter)[A-Za-z0-9_]*/u.test(nativeLibrary),
  };
  if (
    JSON.stringify(cspBuilds) !==
      JSON.stringify([
        "production-default",
        "development",
        "feature-gated-characterization",
      ]) ||
    JSON.stringify(cspObservation) !== JSON.stringify(cspFixture?.oracle)
  ) {
    fail("Frozen production/development CSP fixture oracle did not match.");
  }

  if (
    projectionEvent !== "acp-projection-changed-v1" ||
    !nativeState.includes(`emit(ACP_PROJECTION_CHANGED_EVENT, event)`) ||
    !frontendAcpDesktop.includes(
      `ACP_PROJECTION_CHANGED_EVENT = "${projectionEvent}"`,
    )
  ) {
    fail(
      "Native and frontend ACP projection events must match the frozen contract.",
    );
  }

  if (/\bsourcemap\s*:\s*true\b/u.test(viteConfig)) {
    fail(
      "Production source maps must be explicitly opt-in, not unconditionally packaged.",
    );
  }

  if (
    cargoManifests.some((manifest) =>
      /^\s*git2(?:\.workspace)?\s*=/m.test(manifest),
    )
  ) {
    fail("git2 is forbidden; Sage uses the installed Git CLI.");
  }

  if (
    cargoManifests.some((manifest) =>
      /^agent-client-protocol(?:\.workspace)?\s*=/mu.test(manifest),
    )
  ) {
    fail(
      "The ACP runtime crate is forbidden; Sage owns bounded transport and process control.",
    );
  }

  if (/^acp-runtime\s*=/mu.test(cargoToml)) {
    fail("The rejected acp-runtime feature must not be reachable.");
  }

  const tracingDeclaration = workspaceCargoToml.match(
    /^tracing-subscriber\s*=\s*\{([^}]*)\}/mu,
  )?.[1];
  if (
    tracingDeclaration === undefined ||
    !/version\s*=\s*"=0\.3\.23"/u.test(tracingDeclaration) ||
    !/default-features\s*=\s*false/u.test(tracingDeclaration) ||
    !/features\s*=\s*\["fmt"\]/u.test(tracingDeclaration) ||
    /env-filter/u.test(tracingDeclaration)
  ) {
    fail(
      "Tracing must use exact fmt-only 0.3.23 without default or ambient filters.",
    );
  }

  const windowsDeclaration = workspaceCargoToml.match(
    /^windows-sys\s*=\s*\{([\s\S]*?)^\] \}\s*$/mu,
  )?.[1];
  const windowsFeatures = [
    "Win32_Foundation",
    "Win32_Security",
    "Win32_Storage_FileSystem",
    "Win32_System_Console",
    "Win32_System_JobObjects",
    "Win32_System_Pipes",
    "Win32_System_Performance",
    "Win32_System_SystemInformation",
    "Win32_System_Threading",
  ];
  const declaredWindowsFeatures = windowsDeclaration
    ?.split(/features\s*=\s*\[/u)[1]
    ?.match(/"[^"]+"/gu)
    ?.map((feature) => feature.slice(1, -1));
  if (
    windowsDeclaration === undefined ||
    !/version\s*=\s*"=0\.61\.2"/u.test(windowsDeclaration) ||
    !/default-features\s*=\s*false/u.test(windowsDeclaration) ||
    declaredWindowsFeatures === undefined ||
    declaredWindowsFeatures.length !== windowsFeatures.length ||
    declaredWindowsFeatures.some(
      (feature, index) => feature !== windowsFeatures[index],
    )
  ) {
    fail(
      "windows-sys must expose exactly the reviewed Windows containment API set.",
    );
  }

  const sourceInventory = await discoverSourceFilesWithCssBound(root);
  const securityFiles = [
    ...sourceInventory.files,
    ...(await filesBelow("src-tauri/src")),
    ...(await filesBelow("crates")),
  ];
  const scannedSources = new Map();
  for (const file of securityFiles.filter((file) =>
    /\.(?:[cm]?[jt]sx?|rs)$/.test(file),
  )) {
    const source = await readFile(path.join(root, file), "utf8");
    scannedSources.set(canonicalRelative(file), source);
    for (const error of sourceSecurityErrors(file, source)) fail(error);
  }
  const scannedRustSources = [...scannedSources].filter(([file]) =>
    file.endsWith(".rs"),
  );
  const tauriTestRustFiles = existsSync(path.join(root, "src-tauri/tests"))
    ? (await filesBelow("src-tauri/tests")).filter((file) =>
        file.endsWith(".rs"),
      )
    : [];
  const rustIncludeSources = [
    ...scannedRustSources,
    ...(await Promise.all(
      tauriTestRustFiles.map(async (file) => [
        canonicalRelative(file),
        await readFile(path.join(root, file), "utf8"),
      ]),
    )),
  ];
  for (const error of rustSrcIncludeTargetErrors(rustIncludeSources, (target) =>
    existsSync(path.join(root, target)),
  )) {
    fail(error);
  }
  const rustTestOnly = rustTestOnlyFiles(scannedRustSources);
  for (const [file, source] of scannedSources) {
    for (const error of testDoubleStructErrors(file, source, rustTestOnly)) {
      fail(error);
    }
    for (const error of crateUntypedResultErrors(file, source, rustTestOnly)) {
      fail(error);
    }
  }
  for (const [rule, pending, label] of [
    [
      stringErrorNewtypeErrors,
      PENDING_STRING_ERROR_NEWTYPE_FILES,
      "single-String error newtype",
    ],
    [directSqliteErrors, PENDING_DIRECT_SQLITE_FILES, "direct SQLite"],
  ]) {
    for (const error of pendingRuleErrors(
      scannedRustSources,
      rule,
      pending,
      label,
      rustTestOnly,
    )) {
      fail(error);
    }
  }
  const productionFiles = securityFiles.filter(
    (file) =>
      /\.(?:ts|tsx|rs)$/.test(file) &&
      !/\.test\.tsx?$/u.test(file) &&
      !/(?:^|[\\/])tests(?:[\\/]|\.rs$)/u.test(file) &&
      !/(?:^|[\\/])[^\\/]+_tests\.rs$/u.test(file),
  );

  const productionCssFiles = sourceInventory.cssFiles.map(canonicalRelative);
  for (const error of await cssHighlightPolicyErrors(
    root,
    productionCssFiles,
  )) {
    fail(error);
  }
  for (const error of await cssHygienePolicyErrors(root, productionCssFiles)) {
    fail(error);
  }
  for (const error of await cssScalePolicyErrors(root, productionCssFiles)) {
    fail(error);
  }
  const productionScriptFiles = sourceInventory.files
    .filter((file) => /\.tsx?$/u.test(file) && !/\.test\.tsx?$/u.test(file))
    .map(canonicalRelative);
  for (const error of await cssTokenPolicyErrors(
    root,
    productionCssFiles,
    productionScriptFiles,
  )) {
    fail(error);
  }
  for (const error of await cssInlineControlPolicyErrors(
    root,
    productionCssFiles,
  )) {
    fail(error);
  }

  // Reviewed per-file exceptions to the 400-line production cap, as
  // [path, { limit, reason }]. Delete an entry once its module fits the cap.
  const productionLineExceptions = new Map();

  const tsProductionLineCounts = new Map();

  for (const file of productionFiles) {
    const source = await readFile(path.join(root, file), "utf8");
    if (
      file.startsWith("crates/sage-acp-core/src/transport/") &&
      source.includes("#![allow(dead_code")
    ) {
      fail(`${file} must not use module-wide dead-code suppression.`);
    }
    const forbiddenRuntimePatterns = [
      ["agent_client_protocol::Builder", "ACP runtime Builder"],
      ["agent_client_protocol::Stdio", "ACP runtime Stdio"],
      ["agent_client_protocol::ConnectionTo", "ACP runtime ConnectionTo"],
      ["AsyncBufReadExt::lines", "unbounded async line reader"],
      ["mpsc::unbounded_channel", "unbounded MPSC channel"],
      ["EnvFilter", "ambient tracing filter"],
      ["RUST_LOG", "ambient tracing configuration"],
    ];
    for (const [pattern, description] of forbiddenRuntimePatterns) {
      if (source.includes(pattern)) {
        fail(`${file} contains forbidden ${description}.`);
      }
    }
    const productionSource = file.endsWith(".rs")
      ? splitRustCfgTestItems(source).production
      : source;
    for (const error of unboundedStdChannelErrors(file, source)) fail(error);
    const lineCount = productionLineCount(productionSource);
    const normalizedFile = file.split(path.sep).join("/");
    if (isSmallTsRatchetFile(normalizedFile)) {
      tsProductionLineCounts.set(normalizedFile, lineCount);
    }
    const exception = productionLineExceptions.get(normalizedFile);
    const lineLimit = exception?.limit ?? 400;
    if (lineCount > lineLimit && !isPureDataModule(normalizedFile, source)) {
      const exceptionContext = exception
        ? `; reviewed exception: ${exception.reason}`
        : "";
      fail(
        `${file} has ${lineCount} non-comment lines (limit ${lineLimit})${exceptionContext}.`,
      );
    }
  }

  for (const error of await smallTsFileRatchetErrors(
    root,
    tsProductionLineCounts,
  )) {
    fail(error);
  }
  for (const error of await eslintDisableRatchetErrors(root)) {
    fail(error);
  }
  for (const error of await workbenchTransportParityErrors(root)) {
    fail(error);
  }
  for (const error of await acpTransportParityErrors(root)) {
    fail(error);
  }
  for (const error of await browserTestPolicyErrors(root)) {
    fail(error);
  }
  for (const error of await lineCountRatchetErrors(root)) {
    fail(error);
  }

  if (failures.length > 0) {
    for (const failure of failures) {
      console.error(`policy: ${failure}`);
    }
    process.exitCode = 1;
  } else {
    console.log(
      `policy: passed (${productionFiles.length} production modules checked)`,
    );
  }
}

const isMain =
  process.argv[1] &&
  path.resolve(process.argv[1]) ===
    path.resolve(fileURLToPath(import.meta.url));

if (isMain) {
  await runPolicyChecks();
}

// Every dependency table of a workspace member takes its crate from the
// workspace and may only add `optional`, so the pins, default features and
// feature sets the checks above read from the workspace manifest are what
// builds.
function memberDependencyErrors(file, manifest) {
  const storeSqlManifests = new Set([
    "crates/sage-acp-store/Cargo.toml",
    "crates/sage-workbench-store/Cargo.toml",
  ]);
  const errors = [];
  const tables = manifest.matchAll(
    /^\[(?:target\.[^\]]+\.)?(build-|dev-)?dependencies\]\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/gmu,
  );
  for (const [, kind, body] of tables) {
    for (const line of body.split(/\r?\n/u)) {
      if (line.trim() === "" || line.trimStart().startsWith("#")) continue;
      const testSupport =
        /^[A-Za-z0-9_-]+\s*=\s*\{\s*workspace\s*=\s*true\s*,\s*features\s*=\s*\["test-support"\]\s*\}\s*$/u.test(
          line,
        );
      const fixtureDevDep =
        /^sage-test-fixtures\s*=\s*\{\s*workspace\s*=\s*true\s*,\s*features\s*=\s*\["fixture"\]\s*\}\s*$/u.test(
          line,
        );
      const storeSqlDep =
        kind === undefined &&
        storeSqlManifests.has(file) &&
        /^sage-db\s*=\s*\{\s*workspace\s*=\s*true\s*,\s*features\s*=\s*\["store-sql"\]\s*\}\s*$/u.test(
          line,
        );
      if (
        !(kind === "dev-" && (testSupport || fixtureDevDep)) &&
        !storeSqlDep &&
        !/^[A-Za-z0-9_-]+(?:\.workspace\s*=\s*true|\s*=\s*\{\s*workspace\s*=\s*true\s*,\s*optional\s*=\s*true\s*\})\s*$/u.test(
          line,
        )
      ) {
        errors.push(
          `${file} must take dependencies from the workspace: ${line.trim()}`,
        );
      }
    }
  }
  return errors;
}
