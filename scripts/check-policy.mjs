// Pure-Rust repository policy enforcement:
// - Reviewed process-spawn boundary (no raw Command::new outside reviewed modules)
// - Bounded queues, channels, and async line readers (AGENTS.md)
// - Direct SQLite isolation (store crates only), typed crate errors, no prod test doubles
// - Workspace layering, manifest hygiene, test-support isolation, target-dep hygiene
// - Workspace dependency pins (no git2, agent-client-protocol, tauri/wry/tao; exact tracing/windows-sys)
// - 400-line non-comment production cap + line-count ratchet

import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import {
  crateManifestHygieneErrors,
  workspaceLayeringErrors,
} from "./cargo-layering-policy.mjs";
import {
  readMemberRustSources,
  targetDependencyErrors,
} from "./cargo-target-deps-policy.mjs";
import { testSupportGraphErrors } from "./cargo-test-support-policy.mjs";
import { lineCountRatchetErrors } from "./line-count-ratchet.mjs";
import {
  PENDING_DIRECT_SQLITE_FILES,
  PENDING_STRING_ERROR_NEWTYPE_FILES,
  directSqliteErrors,
  pendingRuleErrors,
  stringErrorNewtypeErrors,
  unboundedStdChannelErrors,
} from "./rust-source-policy.mjs";
import {
  isRustTestPath,
  maskRustLiteralsAndComments,
  rustProductionCode,
  rustTestOnlyFiles,
  splitRustCfgTestItems,
} from "./lib/rust-source.mjs";

const REVIEWED_SPAWN_MODULES = new Map([
  [
    "apps/sage-host/src/stdio_proxy.rs",
    "On-demand detached launch of `sage-host --daemon --idle-exit-secs 1800` with stripped SSH_AUTH_SOCK",
  ],
  [
    "crates/sage-remote-transport/src/ssh_transport.rs",
    "Contained OpenSSH ControlMaster, multiplexed stdio-proxy channel, bootstrap exec, and loopback port forwards",
  ],
  [
    "crates/sage-remote-transport/src/tailscale_cli.rs",
    "Bounded `tailscale status` and `tailscale serve` calls with env_clear allowlist, a time limit, 2 MiB cap, and closed error enum",
  ],
  [
    "apps/sage-gpui/src/browser/chromium_launch.rs",
    "Opt-in headless OS Chromium sidecar with Windows JobBoundary / Linux PR_SET_PDEATHSIG",
  ],
  [
    "apps/sage-gpui/src/runtime/external_vault.rs",
    "Opt-in external password manager CLI lookup (`op`, `bw`, `rbw`) with 5s timeout, 2 MiB stdout cap, flag rejection, and drop-zeroing",
  ],
  [
    "apps/sage-gpui/src/runtime/voice.rs",
    "Out-of-process offline Parakeet voice dictation worker (`--voice-worker`) with CREATE_NO_WINDOW and drop/shutdown cleanup",
  ],
  [
    "apps/sage-gpui/src/updater/apply.rs",
    "Detached cross-OS desktop self-updater swapper passing paths exclusively via env vars with PID-wait, .prev rollback, and --replace-running relaunch",
  ],
  ["crates/sage-git/src/process.rs", "Git CLI execution boundary"],
  [
    "crates/sage-host-runtime/src/harness_login.rs",
    "Contained sign-in command of a curated agent CLI: fixed arguments, 9 min limit, 64 KiB output cap, ended on cancel and shutdown",
  ],
  [
    "crates/sage-host-runtime/src/harness_install.rs",
    "Contained 1-click curated harness CLI installer: command resolved strictly from static KNOWN_HARNESS_SPECS by harness_id, 5 min timeout, 64 KiB redacted output cap, JobBoundary/ProcessGroup termination on cancel/shutdown",
  ],
  [
    "crates/sage-lsp/src/spawn.rs",
    "Contained LSP server and CLI linter launch via sage-process JobBoundary / ProcessGroup",
  ],
  [
    "crates/sage-acp-core/src/process/unix/spawn.rs",
    "Contained ACP harness launch on Unix",
  ],
  ["crates/sage-terminal/src/unix.rs", "User terminal shell launch on Unix"],
  [
    "crates/sage-acp-core/src/harness_discovery/version_probe.rs",
    "Bounded harness version discovery",
  ],
  [
    "crates/sage-acp-core/src/system_browser.rs",
    "Validated HTTPS system browser opener on macOS and Linux",
  ],
  [
    "crates/sage-repo-state/src/forge/gh_process.rs",
    "Contained gh launcher: suspended spawn + Job Object/process group, env allowlist, 10s timeout, bounded stdout/stderr, token redaction",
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
    "crates/sage-binding-acp/src/import_runner.rs",
    "Contained ephemeral `agy acp` session importer (`session/list` + `session/load`) via sage-process JobBoundary/ProcessGroup, 15s per-RPC / 2m total deadline, 64 MiB capture cap",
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

const RUST_PROCESS_PATTERN =
  /\bCommand\s*::\s*new\s*\(|\bstd\s*::\s*process\s*::\s*Command\b/u;
const RUST_SOURCE_PATH = /^(?:apps\/(?:sage-gpui|sage-host)|crates\/[^/]+)\/src\/.+\.rs$/u;
const CRATE_RUST_SOURCE_PATH = /^crates\/[^/]+\/src\/.+\.rs$/u;
const TEST_SOURCE_PATH = /(?:^|\/)tests(?:\/|\.rs$)|_tests\.rs$/u;
const TEST_DOUBLE_STRUCT = /\bstruct\s+((?:Fake|Mock|Stub)\w*)/gu;
const RUST_FN_DECL =
  /\b(?:pub(?:\s*\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern(?:\s+[^\s{;]+)?\s+)?fn\s+(?:r#)?(\w+)/gu;
const UNTYPED_ERRS = new Set([
  "String",
  "std::string::String",
  "alloc::string::String",
  "()",
]);

const FORBIDDEN_RUNTIME_PATTERNS = [
  ["agent_client_protocol::Builder", "ACP runtime Builder"],
  ["agent_client_protocol::Stdio", "ACP runtime Stdio"],
  ["agent_client_protocol::ConnectionTo", "ACP runtime ConnectionTo"],
  ["AsyncBufReadExt::lines", "unbounded async line reader"],
  ["mpsc::unbounded_channel", "unbounded MPSC channel"],
  ["EnvFilter", "ambient tracing filter"],
  ["RUST_LOG", "ambient tracing configuration"],
];

const WINDOWS_FEATURES = [
  "Wdk_Storage_FileSystem",
  "Win32_Foundation",
  "Win32_Security",
  "Win32_Storage_FileSystem",
  "Win32_System_Console",
  "Win32_System_IO",
  "Win32_System_JobObjects",
  "Win32_System_Pipes",
  "Win32_System_Performance",
  "Win32_System_Registry",
  "Win32_System_SystemInformation",
  "Win32_System_Threading",
];

function canonicalRelative(value) {
  return value.split(path.sep).join("/").replace(/^\.\//u, "");
}

export function productionLineCount(source) {
  const masked = maskRustLiteralsAndComments(source);
  return masked.split(/\r?\n/u).filter((line) => line.trim().length > 0).length;
}

export function rustProductionCapLineCount(source) {
  return productionLineCount(splitRustCfgTestItems(source).production);
}

const SUBAGENT_NO_ROBOT_FILES = new Set([
  "apps/sage-gpui/src/agent/right_pane/header_model.rs",
  "apps/sage-gpui/src/agent/right_pane/tab_strip.rs",
  "apps/sage-gpui/src/shell/overview.rs",
  "apps/sage-gpui/src/shell/overview_model.rs",
  "apps/sage-gpui/src/shell/overview_sections.rs",
  "apps/sage-gpui/src/agent/chat_pane/header_breadcrumb.rs",
  "apps/sage-gpui/src/agent/chat_pane/tool_groups.rs",
  "apps/sage-gpui/src/agent/chat_pane/display_prefs.rs",
  "apps/sage-gpui/src/theme_icons.rs",
]);

const SUBAGENT_ROBOT_PATTERN =
  /\b(?:IconName|AssetIcon)\s*::\s*Bot\b|generic\.svg/u;

export function noRobotSubagentErrors(file, source, testOnly = new Set()) {
  const relative = canonicalRelative(file);
  if (
    TEST_SOURCE_PATH.test(relative) ||
    isRustTestPath(relative) ||
    testOnly.has(relative)
  ) {
    return [];
  }
  const isSubagentPath =
    SUBAGENT_NO_ROBOT_FILES.has(relative) ||
    /^apps\/sage-gpui\/src\/.*subagent[^/]*\.rs$/u.test(relative);
  if (!isSubagentPath) return [];
  const raw = splitRustCfgTestItems(source).production;
  if (SUBAGENT_ROBOT_PATTERN.test(raw)) {
    return [
      `${relative} references a forbidden robot icon (IconName::Bot / AssetIcon::Bot / generic.svg) in a subagent surface (R0).`,
    ];
  }
  return [];
}

export function sourceSecurityErrors(file, source, testOnly = new Set()) {
  const relative = canonicalRelative(file);
  if (
    TEST_SOURCE_PATH.test(relative) ||
    isRustTestPath(relative) ||
    testOnly.has(relative)
  ) {
    return [];
  }
  if (
    RUST_SOURCE_PATH.test(relative) &&
    !REVIEWED_SPAWN_MODULES.has(relative) &&
    RUST_PROCESS_PATTERN.test(rustProductionCode(source))
  ) {
    return [`${relative} creates processes outside a reviewed spawn module.`];
  }
  return [];
}

export function testDoubleStructErrors(
  file,
  source,
  testOnlyFiles = new Set(),
) {
  const relative = canonicalRelative(file);
  if (
    !RUST_SOURCE_PATH.test(relative) ||
    TEST_SOURCE_PATH.test(relative) ||
    isRustTestPath(relative) ||
    testOnlyFiles.has(relative)
  ) {
    return [];
  }
  return [...rustProductionCode(source).matchAll(TEST_DOUBLE_STRUCT)].map(
    (match) =>
      `${relative} declares test double struct ${match[1]} in production code; gate it behind cfg(test) or move it to test_support or a fixture module.`,
  );
}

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
    if (UNTYPED_ERRS.has(err)) return err;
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
  if (!CRATE_RUST_SOURCE_PATH.test(rel) || TEST_SOURCE_PATH.test(rel))
    return [];
  if (isRustTestPath(rel) || testOnly.has(rel)) return [];
  const prod = rustProductionCode(source);
  const errors = [];
  for (const m of prod.matchAll(RUST_FN_DECL)) {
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
      const gpuiTestSupport =
        file === "apps/sage-gpui/Cargo.toml" &&
        kind === "dev-" &&
        /^gpui\s*=\s*\{\s*package\s*=\s*"gpui-pre"\s*,\s*version\s*=\s*"=0\.3\.14"\s*,\s*features\s*=\s*\["test-support"\]\s*\}\s*$/u.test(
          line,
        );
      const storeSqlDep =
        kind === undefined &&
        storeSqlManifests.has(file) &&
        /^sage-db\s*=\s*\{\s*workspace\s*=\s*true\s*,\s*features\s*=\s*\["store-sql"\]\s*\}\s*$/u.test(
          line,
        );
      if (
        !(kind === "dev-" && (testSupport || gpuiTestSupport)) &&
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

async function filesBelow(root, relativeDirectory) {
  const directory = path.join(root, relativeDirectory);
  if (!existsSync(directory)) return [];
  const entries = await readdir(directory, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const rel = path.join(relativeDirectory, entry.name);
    if (entry.isDirectory()) {
      files.push(...(await filesBelow(root, rel)));
    } else {
      files.push(rel);
    }
  }
  return files;
}

async function runPolicyChecks(root = process.cwd()) {
  const failures = [];
  const fail = (message) => failures.push(message);

  const workspaceCargoToml = await readFile(
    path.join(root, "Cargo.toml"),
    "utf8",
  );
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--format-version", "1"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    }),
  );

  for (const error of workspaceLayeringErrors(metadata)) fail(error);
  for (const error of testSupportGraphErrors(metadata)) fail(error);
  for (const error of targetDependencyErrors(metadata, readMemberRustSources)) {
    fail(error);
  }

  const memberIds = new Set(metadata.workspace_members ?? []);
  const memberManifests = [];
  for (const pkg of (metadata.packages ?? []).filter((p) =>
    memberIds.has(p.id),
  )) {
    const rel = canonicalRelative(path.relative(root, pkg.manifest_path));
    const manifest = await readFile(pkg.manifest_path, "utf8");
    memberManifests.push([rel, manifest]);
    for (const error of crateManifestHygieneErrors(rel, manifest)) fail(error);
    for (const error of memberDependencyErrors(rel, manifest)) fail(error);
  }

  const allManifests = [workspaceCargoToml, ...memberManifests.map(([, m]) => m)];
  if (allManifests.some((m) => /^git2(?:\.workspace)?\s*=/mu.test(m))) {
    fail("git2 is forbidden; Sage uses the installed Git CLI.");
  }
  if (
    allManifests.some((m) =>
      /^agent-client-protocol(?:\.workspace)?\s*=/mu.test(m),
    )
  ) {
    fail(
      "The ACP runtime crate is forbidden; Sage owns bounded transport and process control.",
    );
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
  const declaredWindowsFeatures = windowsDeclaration
    ?.split(/features\s*=\s*\[/u)[1]
    ?.match(/"[^"]+"/gu)
    ?.map((feature) => feature.slice(1, -1));
  if (
    windowsDeclaration === undefined ||
    !/version\s*=\s*"=0\.61\.2"/u.test(windowsDeclaration) ||
    !/default-features\s*=\s*false/u.test(windowsDeclaration) ||
    declaredWindowsFeatures === undefined ||
    declaredWindowsFeatures.length !== WINDOWS_FEATURES.length ||
    declaredWindowsFeatures.some(
      (feature, index) => feature !== WINDOWS_FEATURES[index],
    )
  ) {
    fail(
      "windows-sys must expose exactly the reviewed Windows containment API set.",
    );
  }

  const rustFiles = [
    ...(await filesBelow(root, "apps/sage-gpui/src")),
    ...(await filesBelow(root, "apps/sage-host/src")),
    ...(await filesBelow(root, "crates")),
  ].filter((file) => file.endsWith(".rs"));

  const scannedRustSources = await Promise.all(
    rustFiles.map(async (file) => [
      canonicalRelative(file),
      await readFile(path.join(root, file), "utf8"),
    ]),
  );
  const rustTestOnly = rustTestOnlyFiles(scannedRustSources);

  for (const [file, source] of scannedRustSources) {
    for (const error of sourceSecurityErrors(file, source, rustTestOnly)) {
      fail(error);
    }
    for (const error of noRobotSubagentErrors(file, source, rustTestOnly)) {
      fail(error);
    }
    for (const error of testDoubleStructErrors(file, source, rustTestOnly)) {
      fail(error);
    }
    for (const error of crateUntypedResultErrors(file, source, rustTestOnly)) {
      fail(error);
    }
    for (const error of unboundedStdChannelErrors(file, source)) {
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

  const productionFiles = scannedRustSources.filter(
    ([file]) =>
      RUST_SOURCE_PATH.test(file) &&
      !TEST_SOURCE_PATH.test(file) &&
      !isRustTestPath(file) &&
      !rustTestOnly.has(file),
  );

  for (const [file, source] of productionFiles) {
    const prod = rustProductionCode(source);
    if (
      file.startsWith("crates/sage-acp-core/src/transport/") &&
      source.includes("#![allow(dead_code")
    ) {
      fail(`${file} must not use module-wide dead-code suppression.`);
    }
    for (const [pattern, description] of FORBIDDEN_RUNTIME_PATTERNS) {
      if (prod.includes(pattern)) {
        fail(`${file} contains forbidden ${description}.`);
      }
    }
    const lineCount = rustProductionCapLineCount(source);
    if (lineCount > 400) {
      fail(`${file} has ${lineCount} non-comment lines (limit 400).`);
    }
  }

  for (const error of await lineCountRatchetErrors(root)) fail(error);

  if (failures.length > 0) {
    for (const failure of failures) console.error(`policy: ${failure}`);
    process.exitCode = 1;
  } else {
    console.log(
      `policy: passed (${productionFiles.length} production Rust modules checked)`,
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
