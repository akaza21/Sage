import { readFile, readdir } from "node:fs/promises";
import path from "node:path";

export const BROWSER_POLICY_LIMITS = Object.freeze({
  files: 20_000,
  depth: 16,
  fileBytes: 512 * 1024,
});
const SCAN_ROOTS = ["src", "src-tauri/src", "src-tauri/tests", "tests"];
const TEST_FILE =
  /(\.test\.tsx?|\.visual\.ts|\.spec\.ts|(^|\/)tests?\.rs|_tests?\.rs)$|^src-tauri\/tests\//u;
const BROWSER_PATH = /browser/iu;
// Every file of the real-backend journeys, whatever its name.
const JOURNEY_PATH = /^tests\/journeys\//u;
const TS_BYPASS = [
  [
    /\b(?:test|it|describe)(?:\.describe)?\.(?:skip|only|fixme|todo|fails?|skipIf|runIf)\b/u,
    "skips, narrows or inverts a test",
  ],
  [/\b(?:context|testInfo)\.(?:skip|fixme|fail)\s*\(/u, "skips a running test"],
  [/\bx(?:it|describe|test)\s*\(/u, "disables a test"],
  [/\bretries\s*[:,}=]|--retries\b/u, "retries a browser test"],
];
const RUST_BYPASS = [
  [/#\[(?:cfg_attr\([^\]]*)?\bignore\b/u, "ignores a Rust test"],
];
async function filesBelow(root, relativeDirectory, budget, depth = 0) {
  if (depth > BROWSER_POLICY_LIMITS.depth)
    throw new Error(`${relativeDirectory} exceeds the policy walk depth.`);
  let entries;
  try {
    entries = await readdir(path.join(root, relativeDirectory), {
      withFileTypes: true,
    });
  } catch (error) {
    if (error.code === "ENOENT") return [];
    throw error;
  }
  const files = [];
  for (const entry of entries) {
    if (entry.name === "node_modules" || entry.name === "target") continue;
    const relativePath = `${relativeDirectory}/${entry.name}`;
    if (entry.isDirectory())
      files.push(...(await filesBelow(root, relativePath, budget, depth + 1)));
    else if (entry.isFile()) {
      budget.files += 1;
      if (budget.files > BROWSER_POLICY_LIMITS.files)
        throw new Error("browser policy walk exceeds its file cap.");
      files.push(relativePath);
    }
  }
  return files;
}

async function readBounded(root, relativePath) {
  const source = await readFile(path.join(root, relativePath), "utf8");
  if (Buffer.byteLength(source) > BROWSER_POLICY_LIMITS.fileBytes)
    throw new Error(`${relativePath} exceeds the policy file byte cap.`);
  return source;
}

function isCommentLine(line) {
  return /^\s*(\/\/|\/\*|\*)/u.test(line);
}

export function bypassErrors(relativePath, source) {
  const patterns = relativePath.endsWith(".rs") ? RUST_BYPASS : TS_BYPASS;
  const errors = [];
  source.split("\n").forEach((line, index) => {
    if (isCommentLine(line)) return;
    for (const [pattern, reason] of patterns) {
      if (pattern.test(line))
        errors.push(
          `${relativePath}:${index + 1} ${reason}; browser checks may not be bypassed.`,
        );
    }
  });
  return errors;
}

export async function browserTestPolicyErrors(root) {
  const errors = [];
  const budget = { files: 0 };
  for (const directory of SCAN_ROOTS) {
    for (const file of await filesBelow(root, directory, budget)) {
      if (!JOURNEY_PATH.test(file)) {
        if (!BROWSER_PATH.test(file)) continue;
        const rustUnderBrowser = file.endsWith(".rs");
        if (!TEST_FILE.test(file) && !rustUnderBrowser) continue;
      }
      const source = await readBounded(root, file);
      errors.push(...bypassErrors(file, source));
    }
  }
  return errors;
}
