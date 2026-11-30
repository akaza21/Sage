#!/usr/bin/env node
// What changed in each harness's protocol since its newest checked contract.
// Generates the contract of the harness's newest published release (or the
// version given) from its official definitions and prints every added or
// removed kind and field. Exits 1 when a harness changed, so a scheduled run
// flags it. It only reports: it works in a temporary folder and never changes
// the checked contracts. To admit a release, run `contract.mjs generate
// <harness> <version>`, recapture the corpus at that version (`capture.mjs`),
// triage `shape.mjs --diff`, rerun `contract.mjs check` and the replay tests
// (`cargo test -p sage --lib wire_`), and review both diffs in one PR.
//
//   node scripts/harness-wire/upgrade.mjs [harness[@version] ...]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { CONTRACTS, contracts, diffContracts, generate } from "./contract.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));

export function classifyChanges(before, after) {
  const [, ...changes] = diffContracts(before, after);
  const breaking = [];
  const guided = [];
  const additive = [];
  for (const line of changes) {
    if (/^(?:in|out) removed /.test(line) || /: - /.test(line)) {
      breaking.push(line);
    } else if (/^in added /.test(line)) {
      guided.push(line);
    } else {
      additive.push(line);
    }
  }
  return { breaking, guided, additive };
}

// What a regenerated contract means against the checked one: its report
// lines, and whether the protocol changed. A newer release that changed
// nothing is not a change; the same release regenerating differently (a
// corrected provider, a mis-generated contract) is one.
export function report(before, after) {
  const [header, ...changes] = diffContracts(before, after);
  const same = before.version === after.version;
  if (!changes.length)
    return {
      changed: false,
      lines: [
        same
          ? `${after.harness}: no newer release`
          : `${header}: no protocol changes`,
      ],
    };
  return {
    changed: true,
    lines: [
      same
        ? `${after.harness} ${after.version}: the regenerated contract differs from the checked one`
        : header,
      ...changes,
    ],
  };
}

async function upgrade(target, classify = false) {
  const [harness, asked] = target.split("@");
  const provider = await import(
    pathToFileURL(path.join(HERE, `${harness}.contract.mjs`)).href
  );
  const version = asked ?? provider.latest();
  const kept = contracts(harness).at(-1);
  if (!kept) throw new Error(`${harness}: no checked contract to compare`);
  const before = JSON.parse(fs.readFileSync(kept.file, "utf8"));
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "sage-upgrade-"));
  try {
    const { contract } = await generate(harness, version, root);
    const result = report(before, contract);
    if (!classify || !result.changed) return result;
    const { breaking, guided, additive } = classifyChanges(before, contract);
    const lines = [result.lines[0]];
    if (breaking.length)
      lines.push("  [BREAKING]", ...breaking.map((l) => `    ${l}`));
    if (guided.length)
      lines.push(
        "  [NEW INBOUND - run `npm run harness:codegen` and classify]",
        ...guided.map((l) => `    ${l}`),
      );
    if (additive.length)
      lines.push("  [ADDITIVE]", ...additive.map((l) => `    ${l}`));
    return { changed: true, lines };
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

async function main() {
  const args = process.argv.slice(2);
  const classify = args.includes("--classify");
  const named = args.filter((arg) => arg !== "--classify");
  const targets = named.length
    ? named
    : fs
        .readdirSync(CONTRACTS)
        .filter((harness) => contracts(harness).length)
        .sort();
  let changed = false;
  let failed = false;
  // One harness failing still reports the others, and fails the run.
  for (const target of targets) {
    try {
      const result = await upgrade(target, classify);
      for (const line of result.lines) console.log(line);
      changed ||= result.changed;
    } catch (error) {
      console.log(`${target}: check failed: ${error.message}`);
      failed = true;
    }
  }
  if (failed || changed) process.exit(1);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) await main();
