#!/usr/bin/env node
// Sage local validation gate. Runs natively on Windows, macOS, and Linux.
//
//   node scripts/gate.mjs fast     pull-request CI, less the Rust tests
//   node scripts/gate.mjs changed  everything pull-request CI runs
//   node scripts/gate.mjs full     changed, plus this host's after-merge
//                                  lanes and the visual suite
//
// The tiers follow CI's split; see "How changes ship" in README.md.
//
// Rust tests must run in three phases: tests that spawn real child processes
// and assert bounded deadlines fail under CPU contention, so the parallel phase
// skips them and they run serially afterwards. Coverage is identical to a
// fully serial run.
//
// Every step writes its output to work/gate-logs/<step>.log (gitignored) and
// prints one PASS/FAIL line with timing. The process exits non-zero if any
// step failed. Steps keep running after a failure so one run reports all of
// them; pass --stop-on-fail to change that.

import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

import { plans, stepConfiguration } from "./gate-plan.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const logDir = resolve(repo, "work", "gate-logs");
mkdirSync(logDir, { recursive: true });
// tauri::generate_context! panics if frontendDist (../dist) is absent, which
// is the case in a fresh worktree before the first `npm run build`. Rust steps
// only need the directory to exist; the build step fills it.
mkdirSync(resolve(repo, "dist"), { recursive: true });

const args = process.argv.slice(2);
const stopOnFail = args.includes("--stop-on-fail");
const mode = args.find((a) => !a.startsWith("--")) ?? "fast";
const unknown = args.filter((a) => a.startsWith("-") && a !== "--stop-on-fail");
if (unknown.length > 0) {
  console.error(`unknown option ${unknown.join(" ")}; expected --stop-on-fail`);
  process.exit(2);
}
const plan = plans[mode]?.map((name) => ({ name, ...stepConfiguration(name) }));
if (!plan) {
  console.error(
    `unknown mode "${mode}"; expected one of ${Object.keys(plans).join(", ")}`,
  );
  process.exit(2);
}

const shell = process.platform === "win32";
let failed = 0;
const started = Date.now();
console.log(
  `gate ${mode}: ${plan.map(({ name }) => name).join(", ") || "nothing to check"}; logs in ${logDir}`,
);

for (const { name, command, env } of plan) {
  const [cmd, ...cmdArgs] = command;
  // npx and npm are .cmd shims on Windows, which only a shell starts. Avoid
  // routing cargo through cmd.exe so nextest filter expressions with `|` are
  // passed verbatim.
  const t0 = Date.now();
  const result = spawnSync(cmd, cmdArgs, {
    cwd: repo,
    shell: shell && (cmd === "npm" || cmd === "npx"),
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    env,
  });
  const seconds = ((Date.now() - t0) / 1000).toFixed(0);
  const output = `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
  writeFileSync(resolve(logDir, `${name}.log`), output);
  const ok = result.status === 0;
  if (!ok) failed += 1;
  console.log(
    `${name.padEnd(16)} ${ok ? "PASS" : "FAIL"}  ${seconds.padStart(5)}s${
      ok ? "" : `   (work/gate-logs/${name}.log)`
    }`,
  );
  if (!ok && stopOnFail) break;
}

const total = ((Date.now() - started) / 1000).toFixed(0);
console.log(
  `gate ${mode}: ${failed === 0 ? "PASS" : `${failed} FAILED`} in ${total}s`,
);
process.exit(failed === 0 ? 0 : 1);
