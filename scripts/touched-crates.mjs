import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";

import { cargoFeatureArgs } from "./cargo-features.mjs";

const WORKSPACE_FILE = /^(?:Cargo\.(?:toml|lock)|rust-toolchain\.toml)$/u;
const SHARED_DATA = /^(?:tests\/|docs\/performance\/)/u;
const FINDS_CHECKOUT = /CARGO_MANIFEST_DIR/u;
const RELATIVE_INCLUDE = /\binclude(?:_str|_bytes)?!\s*\(\s*"(\.\.?\/[^"]+)"/gu;
const TEST_ATTR = /#\[(?:[A-Za-z0-9_]+::)*test\b/u;
const HELPER_MODULE_NAME =
  /^(?:common|support|helpers?|fixtures?|shared|utils?)$/u;

export const slashes = (file) => file.replaceAll("\\", "/");

function run(command, args, cwd) {
  return execFileSync(command, args, {
    cwd,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  });
}

export function changedFilesWithStatus(repo, base) {
  const fork = run("git", ["merge-base", base, "HEAD"], repo).trim();
  const diffTokens = run(
    "git",
    ["diff", "--name-status", "--no-renames", "-z", fork],
    repo,
  ).split("\0");
  const files = new Set();
  const deleted = new Set();
  for (let i = 0; i + 1 < diffTokens.length; i += 2) {
    const status = diffTokens[i];
    const file = diffTokens[i + 1];
    if (!status || !file) continue;
    files.add(file);
    if (status.startsWith("D")) deleted.add(file);
  }
  for (const file of run(
    "git",
    ["ls-files", "--others", "--exclude-standard", "-z"],
    repo,
  )
    .split("\0")
    .filter(Boolean)) {
    files.add(file);
  }
  return {
    files: [...files].sort(),
    deleted: [...deleted].sort(),
  };
}

export function changedFiles(repo, base) {
  return changedFilesWithStatus(repo, base).files;
}

export function partitionTrackedRustFiles(root, trackedFiles, crateDirs) {
  const byDir = new Map(crateDirs.map((dir) => [dir, []]));
  for (const relRaw of trackedFiles) {
    const rel = slashes(relRaw);
    const full = path.join(root, rel);
    let cur = path.posix.dirname(rel);
    if (cur === ".") cur = "";
    while (true) {
      const bucket = byDir.get(cur);
      if (bucket !== undefined) bucket.push(full);
      if (cur === "") break;
      const slash = cur.lastIndexOf("/");
      cur = slash === -1 ? "" : cur.slice(0, slash);
    }
  }
  return byDir;
}

function readContractsSubmodules(root, mainRelPath) {
  const mainAbs = path.join(root, mainRelPath);
  if (!existsSync(mainAbs)) return [];
  const mainDir = path.dirname(mainAbs);
  const source = readFileSync(mainAbs, "utf8");
  const submodules = [];
  let hasPathAttr = false;
  for (const rawLine of source.split(/\r?\n/u)) {
    const line = rawLine.replace(/\/\/.*$/u, "").trim();
    if (!line) continue;
    if (/^#\[\s*path\s*=/u.test(line)) {
      hasPathAttr = true;
      continue;
    }
    if (line.startsWith("#[")) continue;
    const modMatch = line.match(
      /^(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*;/u,
    );
    if (modMatch) {
      const name = modMatch[1];
      if (!hasPathAttr && !HELPER_MODULE_NAME.test(name)) {
        const filePath = path.join(mainDir, `${name}.rs`);
        if (
          existsSync(filePath) &&
          TEST_ATTR.test(readFileSync(filePath, "utf8"))
        ) {
          submodules.push(name);
        }
      }
      hasPathAttr = false;
      continue;
    }
    hasPathAttr = false;
  }
  return submodules.sort();
}

export function workspaceCrates(repo) {
  const metadata = JSON.parse(
    run("cargo", ["metadata", "--format-version", "1", "--locked"], repo),
  );
  const root = metadata.workspace_root;
  const members = new Set(metadata.workspace_members);
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const names = new Map(metadata.packages.map((pkg) => [pkg.id, pkg.name]));
  const memberDirs = metadata.packages
    .filter((pkg) => members.has(pkg.id))
    .map((pkg) => {
      const dir = path.dirname(pkg.manifest_path);
      const rel = slashes(path.relative(root, dir));
      return { pkg, dir, rel: rel === "." ? "" : rel };
    });
  const trackedRoot = run("git", ["ls-files", "-z", "--", "*.rs"], root)
    .split("\0")
    .filter(Boolean);
  const filesByDir = partitionTrackedRustFiles(
    root,
    trackedRoot,
    memberDirs.filter((entry) => !entry.rel.startsWith("..")).map((e) => e.rel),
  );
  return memberDirs
    .map(({ pkg, dir, rel }) => {
      const node = nodes.get(pkg.id);
      const files = rel.startsWith("..")
        ? run("git", ["ls-files", "-z", "--", "*.rs"], dir)
            .split("\0")
            .filter(Boolean)
            .map((file) => path.join(dir, file))
        : (filesByDir.get(rel) ?? []);
      const testTargets = (pkg.targets ?? [])
        .filter((target) => (target.kind ?? []).includes("test"))
        .map((target) => {
          const srcPath = slashes(path.relative(root, target.src_path));
          const entry = {
            name: target.name,
            srcPath,
            requiredFeatures: target["required-features"] ?? [],
          };
          if (srcPath.endsWith("/tests/contracts/main.rs")) {
            entry.submodules = readContractsSubmodules(root, srcPath);
          }
          return entry;
        })
        .sort((a, b) => a.name.localeCompare(b.name));
      return {
        name: pkg.name,
        dir: rel,
        features: node.features.filter((feature) => feature !== "default"),
        dependencies: node.deps
          .filter((dep) => members.has(dep.pkg))
          .map((dep) => names.get(dep.pkg)),
        testTargets,
        ...outsideReads(root, dir, files),
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

function outsideReads(root, dir, files) {
  const includes = new Set();
  let findsCheckout = false;
  for (const file of files) {
    let source;
    try {
      source = readFileSync(file, "utf8");
    } catch (error) {
      if (error?.code === "ENOENT") continue;
      throw error;
    }
    findsCheckout ||= FINDS_CHECKOUT.test(source);
    for (const [, target] of source.matchAll(RELATIVE_INCLUDE)) {
      const resolved = path.resolve(path.dirname(file), target);
      if (path.relative(dir, resolved).startsWith("..")) {
        includes.add(slashes(path.relative(root, resolved)));
      }
    }
  }
  return { includes: [...includes].sort(), findsCheckout };
}

export function selectCrates(files, crates) {
  const touched = new Set();
  const all = () => crates.forEach((crate) => touched.add(crate.name));
  for (const file of files) {
    const owner = crates.find((crate) => file.startsWith(`${crate.dir}/`));
    if (
      WORKSPACE_FILE.test(file) ||
      (!owner && /^(?:apps|crates)\//u.test(file))
    )
      all();
    if (owner) touched.add(owner.name);
    for (const crate of crates) {
      if (
        crate.includes.includes(file) ||
        (crate.findsCheckout && SHARED_DATA.test(file))
      )
        touched.add(crate.name);
    }
  }
  const reached = new Set(touched);
  for (const name of reached) {
    for (const crate of crates) {
      if (crate.dependencies.includes(name)) reached.add(crate.name);
    }
  }
  return {
    touched: [...touched].sort(),
    dependents: [...reached].filter((name) => !touched.has(name)).sort(),
  };
}

export function packageArgs(names, crates) {
  const chosen = crates.filter((crate) => names.includes(crate.name));
  const features = chosen.flatMap((crate) =>
    crate.features.map((feature) => `${crate.name}/${feature}`),
  );
  return [
    ...chosen.flatMap((crate) => ["-p", crate.name]),
    ...cargoFeatureArgs(features),
  ];
}

export function touchedSteps({ touched, dependents }, crates) {
  if (touched.length === 0) return [];
  const check = packageArgs([...touched, ...dependents], crates);
  return [
    {
      name: "rust-check",
      command: ["cargo", "check", ...check, "--all-targets", "--keep-going"],
    },
    {
      name: "rust-test",
      command: [
        "cargo",
        "test",
        ...packageArgs(touched, crates),
        "--no-fail-fast",
      ],
    },
  ];
}
