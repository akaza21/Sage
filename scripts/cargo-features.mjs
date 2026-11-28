import { readFileSync } from "node:fs";

// The Cargo features of src-tauri that build only on some platforms, by
// Node platform name. Each one's crate code refuses to compile elsewhere with
// `compile_error!`, so `--all-features` cannot build on any platform and
// every Cargo gate names its features instead. Every other feature builds
// everywhere.
export const platformFeatures = Object.freeze({
  // Drives headless Chromium over CDP (src/browser/devtools/mod.rs).
  "cdp-lane": Object.freeze(["darwin", "linux"]),
  // Boots WebView2, Windows debug builds only (src/lib.rs).
  "native-lane": Object.freeze(["win32"]),
});

// Device lanes run in their own after-merge jobs (`npm run test:cdp-lane`,
// `npm run test:native-lane`), which need the browser they drive.
export const deviceLaneFeatures = Object.freeze(Object.keys(platformFeatures));

// Tests that drive installed, signed-in harness programs. `npm run test:e2e`
// runs them in the batch real-use check.
export const e2eFeatures = Object.freeze(["e2e"]);

// Lint covers every feature; the cargo test phases leave these out.
const testExcludedFeatures = Object.freeze([
  ...deviceLaneFeatures,
  ...e2eFeatures,
]);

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
    (feature) => !testExcludedFeatures.includes(feature),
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
