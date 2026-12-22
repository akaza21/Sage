// Works out which workspace crates a change touches, and the Cargo steps that
// check and test only those. Used by `node scripts/gate.mjs touched`.
//
// `cargo test -p <crate>` alone is not enough: test-only features such as
// `test-support` are switched on by other members, so Cargo would silently
// leave out the tests behind them. Each crate is therefore given the features
// a `cargo test --workspace` run gives it.

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";

import { cargoFeatureArgs } from "./cargo-features.mjs";

// Files every crate is built with.
const WORKSPACE_FILE = /^(?:Cargo\.(?:toml|lock)|rust-toolchain\.toml)$/u;
// Shared test data. Crates often build these paths at run time, so a change
// here counts for every crate that looks up its own checkout.
const SHARED_DATA = /^(?:tests\/|docs\/performance\/)/u;
const FINDS_CHECKOUT = /CARGO_MANIFEST_DIR/u;
const RELATIVE_INCLUDE = /\binclude(?:_str|_bytes)?!\s*\(\s*"(\.\.?\/[^"]+)"/gu;

const slashes = (file) => file.replaceAll("\\", "/");

function run(command, args, cwd) {
  return execFileSync(command, args, {
    cwd,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  });
}

// Files that differ from where this checkout left `base`, including
// uncommitted and untracked ones. A renamed file counts at both paths.
export function changedFiles(repo, base) {
  const fork = run("git", ["merge-base", base, "HEAD"], repo).trim();
  const list = (args) => run("git", args, repo).split("\0").filter(Boolean);
  return [
    ...new Set([
      ...list(["diff", "--name-only", "--no-renames", "-z", fork]),
      ...list(["ls-files", "--others", "--exclude-standard", "-z"]),
    ]),
  ].sort();
}

// One entry per workspace member: where it lives, the features a workspace
// run gives it, the members it depends on, and the files it reads from
// outside its own folder.
export function workspaceCrates(repo) {
  const metadata = JSON.parse(
    run("cargo", ["metadata", "--format-version", "1", "--locked"], repo),
  );
  const root = metadata.workspace_root;
  const members = new Set(metadata.workspace_members);
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const names = new Map(metadata.packages.map((pkg) => [pkg.id, pkg.name]));
  return metadata.packages
    .filter((pkg) => members.has(pkg.id))
    .map((pkg) => {
      const dir = path.dirname(pkg.manifest_path);
      const node = nodes.get(pkg.id);
      return {
        name: pkg.name,
        dir: slashes(path.relative(root, dir)),
        features: node.features.filter((feature) => feature !== "default"),
        dependencies: node.deps
          .filter((dep) => members.has(dep.pkg))
          .map((dep) => names.get(dep.pkg)),
        ...outsideReads(root, dir),
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

function outsideReads(root, dir) {
  const files = run("git", ["ls-files", "-z", "--", "*.rs"], dir)
    .split("\0")
    .filter(Boolean)
    .map((file) => path.join(dir, file))
    .filter((file) => existsSync(file)); // deleted but not committed
  const includes = new Set();
  let findsCheckout = false;
  for (const file of files) {
    const source = readFileSync(file, "utf8");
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

// `touched` crates own or read a changed file. `dependents` build on those,
// directly or through another crate, so the change can stop them compiling.
export function selectCrates(files, crates) {
  const touched = new Set();
  const all = () => crates.forEach((crate) => touched.add(crate.name));
  for (const file of files) {
    const owner = crates.find((crate) => file.startsWith(`${crate.dir}/`));
    // A crate that was moved or deleted no longer has an owner to name.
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
  // A Set visits names added while it is being walked.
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

function packageArgs(names, crates) {
  const chosen = crates.filter((crate) => names.includes(crate.name));
  const features = chosen.flatMap((crate) =>
    crate.features.map((feature) => `${crate.name}/${feature}`),
  );
  return [
    ...chosen.flatMap((crate) => ["-p", crate.name]),
    ...cargoFeatureArgs(features),
  ];
}

// The check covers the touched crates and everything built on them, and
// reports every compile error in one go. The tests are the touched crates' own.
export function touchedSteps(files, crates) {
  const { touched, dependents } = selectCrates(files, crates);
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
