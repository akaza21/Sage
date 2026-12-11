import { readFileSync } from "node:fs";

// Optional Cargo features of apps/sage-gpui that only build on a subset of
// platforms, keyed by Node platform name. Every other feature builds
// everywhere.
export const platformFeatures = Object.freeze({});

// Device-backed feature lanes, if any are declared on apps/sage-gpui.
export const deviceLaneFeatures = Object.freeze(Object.keys(platformFeatures));

// Tests that drive installed, signed-in harness programs.
export const e2eFeatures = Object.freeze(["e2e"]);

// Lint covers every compatible feature; the default cargo test pass omits these.
const testExcludedFeatures = Object.freeze([
  ...deviceLaneFeatures,
  ...e2eFeatures,
]);

const manifestUrl = new URL("../apps/sage-gpui/Cargo.toml", import.meta.url);

// Development-only features that must run in their own pass rather than in
// aggregate gates.
export const isolatedDebugFeatures = Object.freeze([]);

export function declaredCargoFeatures(
  manifest = readFileSync(manifestUrl, "utf8"),
) {
  const section = manifest.match(
    /^\[features\]\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/m,
  );
  if (!section) return [];
  return section[1]
    .split(/\r?\n/)
    .map((line) => line.match(/^([A-Za-z0-9_-]+)\s*=/)?.[1])
    .filter((name) => name !== undefined && name !== "default")
    .sort();
}

function buildsOn(feature, platform) {
  const platforms = platformFeatures[feature];
  return platforms === undefined || platforms.includes(platform);
}

// Compatible features for the aggregate Clippy pass; isolated tools run separately.
export function lintFeatures(
  platform = process.platform,
  declared = declaredCargoFeatures(),
) {
  return declared.filter(
    (feature) =>
      buildsOn(feature, platform) && !isolatedDebugFeatures.includes(feature),
  );
}

// Features passed to `cargo test --workspace` on `platform`.
export function testFeatures(
  platform = process.platform,
  declared = declaredCargoFeatures(),
) {
  return lintFeatures(platform, declared).filter(
    (feature) => !testExcludedFeatures.includes(feature),
  );
}

// Formats a Cargo `--features` argument pair, returning `[]` when empty so
// callers never pass `--features ""` to Cargo.
export function cargoFeatureArgs(features) {
  return features.length > 0 ? ["--features", features.join(",")] : [];
}

// The planner emits only requested runners; matrix.include must never add an
// unrequested platform merely to attach its feature metadata.
export function runnerFeatures(os) {
  const platform = {
    "windows-latest": "win32",
    "ubuntu-latest": "linux",
    "macos-latest": "darwin",
  }[os];
  if (platform === undefined) throw new Error(`unsupported Rust runner: ${os}`);
  return {
    os,
    "lint-features": lintFeatures(platform).join(","),
    "test-features": testFeatures(platform).join(","),
  };
}
