import react from "@vitejs/plugin-react";
import { configDefaults, defineConfig } from "vitest/config";
import path from "node:path";
import { fileURLToPath } from "node:url";
import type { Plugin } from "vite";
import type { OutputOptions } from "rolldown";
import { devBridgeRunPlugin } from "./scripts/devBridgeRun";
import {
  htmlCompletionSchemaPlugin,
  lezerClassHighlighterPlugin,
  mermaidPrunePlugin,
} from "./scripts/htmlCompletionSchema";
import { desktopReactRuntimeProjectionPlugin } from "./scripts/reactRuntimeProjection";
import chunkManifest from "./scripts/chunk-manifest.json";

const host = process.env.TAURI_DEV_HOST;
const sourceMaps = process.env.SAGE_BUILD_SOURCEMAPS === "1";
const root = path.dirname(fileURLToPath(import.meta.url));
const workbenchRuntime = path.join(root, "src/ports/workbenchRuntime.ts");
const workbenchRuntimeTest = path.join(
  root,
  "src/ports/workbenchRuntime.test.ts",
);
const simulatorWorkbenchRuntime = path.join(
  root,
  "tests/ui/simulator/workbenchRuntime.ts",
);
const devWatchIgnoredRoots = new Set([
  "src-tauri",
  "target",
  "work",
  "output",
  "local-evidence",
  ".sage-dev",
]);

export const DESKTOP_NATIVE_BUILD_MODE = "desktop-native";
export const UI_FIXTURE_MODE = "ui-fixture";

/**
 * Keep startup dependencies and bounded editor-core dependencies separate.
 * Language packages and feature implementations stay on their own demand paths.
 */
type DesktopCodeSplitting = Exclude<
  OutputOptions["codeSplitting"],
  boolean | undefined
>;

interface ChunkDirectoryRule {
  readonly directory: string;
  readonly extensions: readonly string[];
  readonly excludePrefixes?: readonly string[];
}

export interface ChunkGroupSpec {
  readonly name: string;
  readonly priority: number;
  readonly tags?: readonly string[];
  readonly includeDependenciesRecursively?: boolean;
  readonly comment?: string;
  readonly modules?: readonly string[];
  readonly nodeModules?: readonly string[];
  readonly directoryRules?: readonly ChunkDirectoryRule[];
}

function escapeRegexPath(value: string): string {
  return value
    .replace(/[.*+?^${}()|[\]\\]/gu, "\\$&")
    .replace(/\//gu, "[\\\\/]");
}

function compileChunkGroupTest(group: ChunkGroupSpec): RegExp | undefined {
  const parts: string[] = [];
  if (group.nodeModules && group.nodeModules.length > 0) {
    const pkgs = group.nodeModules.map(escapeRegexPath).join("|");
    parts.push(`node_modules[\\\\/](?:${pkgs})[\\\\/]`);
  }
  if (group.modules && group.modules.length > 0) {
    const mods = group.modules
      .map((entry) => escapeRegexPath(entry.replace(/^src\//u, "")))
      .join("|");
    parts.push(`src[\\\\/](?:${mods})$`);
  }
  for (const rule of group.directoryRules ?? []) {
    const dir = escapeRegexPath(rule.directory);
    const exts = rule.extensions
      .map((ext) => escapeRegexPath(ext.replace(/^\./u, "")))
      .join("|");
    const negative =
      rule.excludePrefixes && rule.excludePrefixes.length > 0
        ? `(?!(?:${rule.excludePrefixes.map(escapeRegexPath).join("|")}))`
        : "";
    parts.push(`${dir}[\\\\/]${negative}[^\\\\/]+\\.(?:${exts})$`);
  }
  if (parts.length === 0) return undefined;
  return new RegExp(parts.length === 1 ? parts[0]! : `(?:${parts.join("|")})`);
}

export const CHUNK_MANIFEST = chunkManifest;

export const LAZY_FEATURE_ENTRIES: Readonly<Record<string, string>> =
  chunkManifest.lazyFeatures;

const staticGroupModules = new Set(
  (chunkManifest.groups as readonly ChunkGroupSpec[]).flatMap(
    (group) => group.modules ?? [],
  ),
);
for (const [groupKey, entryPath] of Object.entries(LAZY_FEATURE_ENTRIES)) {
  if (staticGroupModules.has(entryPath)) {
    throw new Error(
      `Chunk manifest lazyFeatures["${groupKey}"] (${entryPath}) overlaps static code-splitting groups`,
    );
  }
}

// Feature barrels (`src/features/*/index.ts`) only re-export their feature's
// modules, so importing one must not evaluate the rest of the feature: the
// bundle binds each import to the module that defines it and emits no barrel
// facade chunk. Every other module keeps its default side-effect handling.
const FEATURE_BARREL =
  /[\\/]src[\\/](?:features[\\/][^\\/]+[\\/](?:index|featureLoaders|agent|shell)|features[\\/]chat[\\/]acp[\\/]index|ports[\\/]workbenchNativePort|ui[\\/]leanIcons)\.ts$/u;
export function featureBarrelSideEffects(id: string): boolean | undefined {
  return FEATURE_BARREL.test(id) ? false : undefined;
}

export function chunkGroupModules(name: string): readonly string[] {
  const group = (chunkManifest.groups as readonly ChunkGroupSpec[]).find(
    (entry) => entry.name === name,
  );
  if (!group?.modules) {
    throw new Error(`Missing modules list for chunk group "${name}"`);
  }
  return group.modules;
}

export const CHAT_SETUP_MODULES = chunkGroupModules("chat-setup");

export const DESKTOP_NATIVE_CODE_SPLITTING_GROUPS: NonNullable<
  DesktopCodeSplitting["groups"]
> = (chunkManifest.groups as readonly ChunkGroupSpec[]).map((group) => {
  const test = compileChunkGroupTest(group);
  return {
    name: group.name,
    priority: group.priority,
    ...(group.tags
      ? {
          tags: group.tags as NonNullable<
            DesktopCodeSplitting["groups"]
          >[number]["tags"],
        }
      : {}),
    ...(group.includeDependenciesRecursively !== undefined
      ? {
          includeDependenciesRecursively: group.includeDependenciesRecursively,
        }
      : {}),
    ...(test ? { test } : {}),
  };
});

// The browser simulator is a test fixture. Only these mode/command pairs swap
// the app's runtime import for it: Playwright's dev server and Vitest. The production runtime's own test keeps the
// real module.
const SIMULATOR_MODES: Readonly<Record<string, string>> = {
  [UI_FIXTURE_MODE]: "serve",
  test: "serve",
};

export function resolveSimulatorWorkbenchRuntime(
  command: string,
  mode: string,
  source: string,
  importer?: string,
): string | undefined {
  if (SIMULATOR_MODES[mode] !== command) return undefined;
  const from = importer && path.resolve(importer.split("?")[0]!);
  if (from === workbenchRuntimeTest) return undefined;
  const resolved = source.startsWith("/src/")
    ? path.join(root, source)
    : source.startsWith(".") && from
      ? path.resolve(path.dirname(from), source)
      : path.resolve(source);
  if (resolved === workbenchRuntime || `${resolved}.ts` === workbenchRuntime) {
    return simulatorWorkbenchRuntime;
  }
  return undefined;
}

export function simulatorWorkbenchRuntimePlugin(
  command: string,
  mode: string,
): Plugin | undefined {
  if (SIMULATOR_MODES[mode] !== command) return undefined;
  return {
    name: "sage-simulator-workbench-runtime",
    enforce: "pre",
    resolveId(source, importer) {
      return resolveSimulatorWorkbenchRuntime(command, mode, source, importer);
    },
  };
}

export function desktopNativeBuildTargetPlugin(
  command: string,
  mode: string,
): Plugin | undefined {
  if (command !== "build" || mode !== DESKTOP_NATIVE_BUILD_MODE) {
    return undefined;
  }
  return {
    name: "sage-desktop-native-build-target",
    generateBundle() {
      this.emitFile({
        type: "asset",
        fileName: ".sage-web-build-target.json",
        source: `${JSON.stringify({ schemaVersion: 1, target: DESKTOP_NATIVE_BUILD_MODE })}\n`,
      });
    },
  };
}

export default defineConfig(({ command, mode }) => ({
  cacheDir: process.env.SAGE_VITE_CACHE_DIR,
  ...(command === "build" && mode === DESKTOP_NATIVE_BUILD_MODE
    ? {
        // Desktop WebView builds never expose Node's `process`; folding it
        // dead-code-eliminates parser debug logging (@lezer/lr) and Node hooks.
        define: { "typeof process": '"undefined"' },
      }
    : {}),
  plugins: [
    react(),
    desktopReactRuntimeProjectionPlugin(command, mode),
    desktopNativeBuildTargetPlugin(command, mode),
    simulatorWorkbenchRuntimePlugin(command, mode),
    htmlCompletionSchemaPlugin(),
    lezerClassHighlighterPlugin(),
    mermaidPrunePlugin(),
    devBridgeRunPlugin(),
  ],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host ?? "127.0.0.1",
    // Every page, the HMR client and the Tauri window load from the dev
    // server's own origin; no other site may read its responses.
    cors: false,
    fs: {
      // Replaces Vite 8's default list, so the defaults are repeated. An old
      // throwaway profile left in a checkout (.sage-dev/) is never served.
      deny: [
        ".env",
        ".env.*",
        "*.{crt,pem,key,p12,pfx,cer,der}",
        ".npmrc",
        ".yarnrc.yml",
        "**/.git/**",
        "**/.sage-dev/**",
      ],
    },
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: (file: string) => {
        const directory = path.relative(root, file).split(path.sep)[0] ?? "";
        return devWatchIgnoredRoots.has(
          process.platform === "win32" ? directory.toLowerCase() : directory,
        );
      },
    },
  },
  build: {
    manifest: true,
    modulePreload: false,
    target: "es2022",
    sourcemap: sourceMaps,
    reportCompressedSize: true,
    ...(command === "build" && mode === DESKTOP_NATIVE_BUILD_MODE
      ? {
          rolldownOptions: {
            optimization: { inlineConst: true },
            treeshake: {
              moduleSideEffects: featureBarrelSideEffects,
              propertyReadSideEffects: false,
            },
            output: {
              entryFileNames: "assets/[hash].js",
              chunkFileNames: "assets/[hash].js",
              codeSplitting: {
                groups: DESKTOP_NATIVE_CODE_SPLITTING_GROUPS,
              },
            },
          },
        }
      : {}),
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    restoreMocks: true,
    clearMocks: true,
    // Run after-hooks in definition order so the setup file's RTL cleanup
    // unmounts components before a test file's own afterEach resets stores
    // or native globals. With the default "stack" order a store reset reaches
    // still-mounted subscribers.
    sequence: { hooks: "list" },
    exclude: [
      ...configDefaults.exclude,
      "**/.claude/worktrees/**",
      "**/work/**",
    ],
  },
}));
