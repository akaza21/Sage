import { readFileSync } from "node:fs";

// The Cargo features of src-tauri that build only on some platforms, by
// Node platform name. A feature listed here must refuse to compile elsewhere
// with `compile_error!`. Every other feature builds everywhere; none is
// platform-bound today.
export const platformFeatures = Object.freeze({});

// Tests that drive installed, signed-in harness programs. Lint covers them on
// every platform, but the cargo test phases leave them out; `npm run test:e2e`
// runs them in the batch real-use check.
export const e2eFeatures = Object.freeze(["e2e"]);

const manifestUrl = new URL("../src-tauri/Cargo.toml", import.meta.url);
// These development tools need their own pass: they cannot coexist with
// production features such as custom-protocol in the aggregate gates.
export const isolatedDebugFeatures = Object.freeze(["browser-bridge"]);

export function declaredCargoFeatures(
  manifest = readFileSync(manifestUrl, "utf8"),
) {
  const section = manifest.match(
    /^\[features\]\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/m,
  );
  if (!section) throw new Error("src-tauri/Cargo.toml declares no [features]");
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

// What the cargo test phases and the fixture build use on `platform`.
export function testFeatures(
  platform = process.platform,
  declared = declaredCargoFeatures(),
) {
  return lintFeatures(platform, declared).filter(
    (feature) => !e2eFeatures.includes(feature),
  );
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
