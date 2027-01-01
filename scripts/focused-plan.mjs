import { cargoFeatureArgs } from "./cargo-features.mjs";
import { packageArgs, selectCrates, slashes } from "./touched-crates.mjs";

const MANIFEST_OR_TOOLCHAIN =
  /(?:^|\/)Cargo\.toml$|^Cargo\.lock$|^rust-toolchain\.toml$/u;
const SHARED_DATA_OR_FIXTURE =
  /^(?:tests\/|docs\/performance\/)|(?:^|\/)fixtures\//u;
const POLICY_OR_SCRIPT_FILE = /^(?:scripts\/|\.github\/|deny\.toml$)/u;
const KNOWN_NON_RUST_FILE =
  /^(?:docs\/(?!performance\/)|.*\.md$|LICENSE$|NOTICE$|\.vscode\/|\.gitignore$|\.prettierignore$|\.editorconfig$|\.gitattributes$)/u;
const HELPER_MODULE_NAME =
  /^(?:common|support|helpers?|fixtures?|shared|utils?)$/u;

function focusedPackageArgs(crate, targetNames, targetByName) {
  const features = [
    ...new Set([
      ...crate.features,
      ...targetNames.flatMap(
        (targetName) => targetByName.get(targetName)?.requiredFeatures ?? [],
      ),
    ]),
  ]
    .sort()
    .map((feature) => `${crate.name}/${feature}`);
  return {
    args: ["-p", crate.name, ...cargoFeatureArgs(features)],
    features,
  };
}

function classifyCrateFile(file, crate) {
  const inner = crate.dir ? file.slice(crate.dir.length + 1) : file;
  if (inner === "Cargo.toml" || inner === "build.rs") {
    return {
      kind: "manifest",
      reason: `manifest or build script changed (${file})`,
    };
  }
  const targets = crate.testTargets ?? [];
  const direct = targets.find((target) => target.srcPath === file);
  if (direct) {
    return { kind: "target", target: direct.name, filter: null };
  }
  const contracts = targets.find((target) =>
    target.srcPath.endsWith("/tests/contracts/main.rs"),
  );
  if (contracts) {
    const match = inner.match(/^tests\/contracts\/([A-Za-z0-9_]+)\.rs$/u);
    if (
      match &&
      match[1] !== "main" &&
      !HELPER_MODULE_NAME.test(match[1]) &&
      (contracts.submodules ?? []).includes(match[1])
    ) {
      return {
        kind: "target",
        target: contracts.name,
        filter: `${match[1]}::`,
      };
    }
  }
  if (inner.startsWith("tests/")) {
    return {
      kind: "helper",
      reason: `shared helper or unmapped test file (${file})`,
    };
  }
  return {
    kind: "source",
    reason: `production or non-test source changed (${file})`,
  };
}

export function planFocused(
  rawFiles,
  crates,
  { deleted: rawDeleted = [] } = {},
) {
  const deletedSet = new Set(rawDeleted.map(slashes));
  const files = [...new Set([...rawFiles, ...rawDeleted].map(slashes))].sort();
  const crateByName = new Map(crates.map((crate) => [crate.name, crate]));
  const globalFallbacks = [];
  let runPolicy = false;
  let forceAllCrates = false;

  for (const file of files) {
    const owner = crates.find((crate) => file.startsWith(`${crate.dir}/`));
    if (MANIFEST_OR_TOOLCHAIN.test(file)) {
      globalFallbacks.push(`manifest or toolchain changed (${file})`);
    }
    if (SHARED_DATA_OR_FIXTURE.test(file)) {
      globalFallbacks.push(`shared data or fixture changed (${file})`);
    }
    if (POLICY_OR_SCRIPT_FILE.test(file)) {
      runPolicy = true;
      globalFallbacks.push(`policy or script file changed (${file})`);
    }
    if (!owner && /^(?:apps|crates)\//u.test(file)) {
      globalFallbacks.push(`unowned crate path changed (${file})`);
    }
    if (
      !owner &&
      !MANIFEST_OR_TOOLCHAIN.test(file) &&
      !SHARED_DATA_OR_FIXTURE.test(file) &&
      !POLICY_OR_SCRIPT_FILE.test(file) &&
      !KNOWN_NON_RUST_FILE.test(file) &&
      !/^(?:apps|crates)\//u.test(file)
    ) {
      forceAllCrates = true;
      runPolicy = true;
      globalFallbacks.push(`unknown input path (${file})`);
    }
    if (
      deletedSet.has(file) &&
      (owner ||
        MANIFEST_OR_TOOLCHAIN.test(file) ||
        SHARED_DATA_OR_FIXTURE.test(file) ||
        POLICY_OR_SCRIPT_FILE.test(file) ||
        /^(?:apps|crates)\//u.test(file))
    ) {
      globalFallbacks.push(`deleted or renamed file (${file})`);
    }
  }

  const selected = forceAllCrates
    ? { touched: crates.map((crate) => crate.name).sort(), dependents: [] }
    : selectCrates(files, crates);

  const fallbackReasons = [...new Set(globalFallbacks)];
  const focusedTargets = [];
  const fullTestCrates = [];
  const skippedWork = [];
  const steps = [];
  const extraFeatureFlags = new Set();
  let needsDownstreamCheck = false;
  let hasNonTestRootEdit = false;

  if (runPolicy) {
    steps.push({ name: "policy", gateStep: "policy" });
    steps.push({ name: "layering", gateStep: "layering" });
  }

  for (const name of selected.touched) {
    const crate = crateByName.get(name);
    const owned = files.filter((file) => file.startsWith(`${crate.dir}/`));
    if (globalFallbacks.length > 0) {
      fullTestCrates.push(name);
      needsDownstreamCheck = true;
      continue;
    }
    const targetMap = new Map();
    const crateFallbacks = [];
    let onlySourceFallbacks = true;
    for (const file of owned) {
      const cls = classifyCrateFile(file, crate);
      if (cls.kind === "target") {
        const existing = targetMap.get(cls.target);
        if (existing === undefined) {
          targetMap.set(
            cls.target,
            cls.filter === null ? null : new Set([cls.filter]),
          );
        } else if (cls.filter === null) {
          targetMap.set(cls.target, null);
        } else if (existing !== null) {
          existing.add(cls.filter);
        }
      } else {
        crateFallbacks.push(`${name}: ${cls.reason}`);
        if (cls.kind !== "source") onlySourceFallbacks = false;
        if (
          cls.kind === "source" &&
          /^(?:examples|benches)\//u.test(file.slice(crate.dir.length + 1))
        ) {
          hasNonTestRootEdit = true;
        }
      }
    }
    if (owned.length === 0) {
      crateFallbacks.push(
        `${name}: touched via cross-crate include or shared data`,
      );
      onlySourceFallbacks = false;
    }
    if (
      targetMap.size > 0 &&
      (crateFallbacks.length === 0 || onlySourceFallbacks)
    ) {
      const targetByName = new Map(
        (crate.testTargets ?? []).map((target) => [target.name, target]),
      );
      const unfiltered = [];
      const summaries = [];
      for (const target of [...targetMap.keys()].sort()) {
        const filters = targetMap.get(target);
        if (filters === null) {
          unfiltered.push(target);
          summaries.push(target);
        } else {
          const sortedFilters = [...filters].sort();
          const { args: pkgArgs, features } = focusedPackageArgs(
            crate,
            [target],
            targetByName,
          );
          for (const feature of features) extraFeatureFlags.add(feature);
          summaries.push(`${target} (${sortedFilters.join(", ")})`);
          steps.push({
            name: `focused-${name}-${target}`,
            command: [
              "cargo",
              "test",
              ...pkgArgs,
              "--test",
              target,
              "--no-fail-fast",
              "--",
              ...sortedFilters,
            ],
            requireMatchedTests: true,
          });
        }
      }
      if (unfiltered.length > 0) {
        const { args: pkgArgs, features } = focusedPackageArgs(
          crate,
          unfiltered,
          targetByName,
        );
        for (const feature of features) extraFeatureFlags.add(feature);
        steps.push({
          name: `focused-${name}-tests`,
          command: [
            "cargo",
            "test",
            ...pkgArgs,
            ...unfiltered.flatMap((target) => ["--test", target]),
            "--no-fail-fast",
          ],
        });
      }
      focusedTargets.push(`${name}: ${summaries.join(", ")}`);
    }
    if (crateFallbacks.length > 0) {
      fallbackReasons.push(...crateFallbacks);
      fullTestCrates.push(name);
      needsDownstreamCheck = true;
    } else {
      const totalTargets = (crate.testTargets ?? []).length;
      if (totalTargets > targetMap.size) {
        skippedWork.push(
          `full crate tests (${name}: ${targetMap.size} of ${totalTargets} test targets selected)`,
        );
      }
    }
  }

  if (fullTestCrates.length > 0) {
    steps.push({
      name: "rust-test",
      command: [
        "cargo",
        "test",
        ...packageArgs(fullTestCrates, crates),
        "--no-fail-fast",
      ],
    });
  }

  const hasNarrowedTouched = selected.touched.some(
    (name) => !fullTestCrates.includes(name),
  );
  if (
    needsDownstreamCheck &&
    (selected.dependents.length > 0 || hasNonTestRootEdit || hasNarrowedTouched)
  ) {
    const checkNames = [
      ...new Set([...selected.touched, ...selected.dependents]),
    ].sort();
    steps.push({
      name: "rust-check",
      command: [
        "cargo",
        "check",
        ...packageArgs(checkNames, crates),
        "--all-targets",
        "--keep-going",
      ],
    });
    if (selected.dependents.length > 0) {
      skippedWork.push(
        `dependent tests (compiled, not tested: ${selected.dependents.join(", ")})`,
      );
    }
  } else if (selected.touched.length > 0 && !needsDownstreamCheck) {
    skippedWork.push("downstream check (test-only edit)");
  } else if (selected.touched.length > 0 && selected.dependents.length === 0) {
    skippedWork.push("downstream check (no dependent crates)");
  }

  const featureFlags = [
    ...new Set([
      ...extraFeatureFlags,
      ...crates
        .filter(
          (crate) =>
            selected.touched.includes(crate.name) ||
            (needsDownstreamCheck && selected.dependents.includes(crate.name)),
        )
        .flatMap((crate) => crate.features.map((f) => `${crate.name}/${f}`)),
    ]),
  ].sort();

  return {
    files,
    selected,
    focusedTargets,
    featureFlags,
    fallbackReasons,
    skippedWork,
    steps,
  };
}

export function formatFocusedDryRun(plan, resolveStepCommand) {
  const lines = [
    `changed files (${plan.files.length}): ${plan.files.join(", ") || "none"}`,
    `selected packages: ${plan.selected.touched.join(", ") || "none"}${
      plan.selected.dependents.length > 0
        ? ` (dependents: ${plan.selected.dependents.join(", ")})`
        : ""
    }`,
    `focused targets: ${plan.focusedTargets.join("; ") || "none"}`,
    `feature flags: ${plan.featureFlags.join(", ") || "none"}`,
    `fallback reasons: ${plan.fallbackReasons.join("; ") || "none"}`,
    `skipped work: ${plan.skippedWork.join("; ") || "none"}`,
  ];
  for (const step of plan.steps) {
    const command = step.command ?? resolveStepCommand(step.gateStep);
    lines.push(`${step.name}: ${command.join(" ")}`);
  }
  return lines;
}

export function hasMatchedTests(output) {
  let total = 0;
  for (const match of output.matchAll(/\brunning (\d+) tests?\b/gu)) {
    total += Number(match[1]);
  }
  return total > 0;
}
