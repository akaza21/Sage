// @vitest-environment node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { build, resolveConfig, type InlineConfig } from "vite";
import { describe, expect, it } from "vitest";

import {
  CHAT_SETUP_MODULES,
  CHUNK_MANIFEST,
  chunkGroupModules,
  DESKTOP_NATIVE_BUILD_MODE,
  DESKTOP_NATIVE_CODE_SPLITTING_GROUPS,
  LAZY_FEATURE_ENTRIES,
  resolveSimulatorWorkbenchRuntime,
  simulatorWorkbenchRuntimePlugin,
  UI_FIXTURE_MODE,
  type ChunkGroupSpec,
} from "./vite.config";
import viteConfig from "./vite.config";

const root = path.resolve(import.meta.dirname);
const importer = path.join(root, "src/app/store.ts");
const simulatorRuntime = path.join(
  root,
  "tests/ui/simulator/workbenchRuntime.ts",
);

const DESKTOP_GROUPS = DESKTOP_NATIVE_CODE_SPLITTING_GROUPS;
const BASELINE_DESKTOP_GROUPS: typeof DESKTOP_GROUPS = [
  { name: "initial-deps", tags: ["$initial"], priority: 2 },
  {
    name: "workbench-deps",
    priority: 1,
    test: /src[\\/]shell[\\/]Workbench\.tsx$/,
  },
  {
    name: "codemirror-deps",
    priority: 1,
    test: /node_modules[\\/]@codemirror[\\/](?:state|view|language|commands|autocomplete)[\\/]/,
  },
];
const LANE_BASE_DESKTOP_GROUPS: typeof DESKTOP_GROUPS = [
  BASELINE_DESKTOP_GROUPS[0]!,
  {
    ...BASELINE_DESKTOP_GROUPS[1]!,
    test: /src[\\/]shell[\\/](?:Workbench|agent[\\/]AgentWorkbenchBody)\.tsx$/,
  },
  BASELINE_DESKTOP_GROUPS[2]!,
  {
    name: "chat-ui",
    priority: 1,
    includeDependenciesRecursively: false,
    test: /src[\\/]features[\\/]chat[\\/]acp[\\/](?:[^\\/]+[\\/])?(?!(?:AcpChatPresentation|MermaidFigure|AcpChatProjection|AcpAnnouncementRegions|approvalCard))[^\\/]+\.tsx$/,
  },
  ...DESKTOP_GROUPS.filter((group) =>
    [
      "markdown-rendering",
      "diff-rendering",
      "snapshotDiff",
      "agent-diff-model",
      "lezer-shared",
    ].includes(group.name),
  ).map((group) =>
    group.name === "snapshotDiff"
      ? {
          ...group,
          test: /src[\\/]features[\\/]diff[\\/]snapshotDiff\.ts$/,
        }
      : group,
  ),
];
const BROWSER_FIXTURE_MODULE = "/tests/ui/simulator/browserWorkspaceFixture.ts";
const BUDGET_LAZY_GROUPS: readonly { group: string }[] = (
  JSON.parse(
    readFileSync(path.join(root, "docs/performance/budgets.json"), "utf8"),
  ) as { bundle: { lazyFeatureChunks: readonly { group: string }[] } }
).bundle.lazyFeatureChunks;

const BUDGETED_LAZY_FEATURE_FACADES: readonly string[] = BUDGET_LAZY_GROUPS.map(
  (chunk) => {
    const entry = LAZY_FEATURE_ENTRIES[chunk.group];
    if (!entry) {
      throw new Error(
        `Unknown lazy feature group "${chunk.group}" in docs/performance/budgets.json`,
      );
    }
    return entry;
  },
);

const CODEMIRROR_LANGUAGE_DYNAMIC_FACADES = Object.fromEntries(
  BUDGETED_LAZY_FEATURE_FACADES.flatMap((entry) => {
    const match =
      /^src\/features\/files\/editor\/editorLanguage([A-Z][A-Za-z]+)\.ts$/u.exec(
        entry,
      );
    return match ? [[match[1]!.toLowerCase(), entry]] : [];
  }),
) as Record<
  "css" | "html" | "javascript" | "json" | "markdown" | "python" | "rust",
  string
>;

const COMPOSER_MENU_DYNAMIC_FACADES =
  CHUNK_MANIFEST.dynamicFacades.composerMenu;
const REQUEST_ONLY_DYNAMIC_FACADES = CHUNK_MANIFEST.dynamicFacades.requestOnly;
const UNBUDGETED_DYNAMIC_FACADES = CHUNK_MANIFEST.dynamicFacades.unbudgeted;

const REQUIRED_DYNAMIC_FACADES = Array.from(
  new Set([
    ...BUDGETED_LAZY_FEATURE_FACADES,
    ...REQUEST_ONLY_DYNAMIC_FACADES,
    ...COMPOSER_MENU_DYNAMIC_FACADES,
    ...Object.values(CODEMIRROR_LANGUAGE_DYNAMIC_FACADES),
    ...UNBUDGETED_DYNAMIC_FACADES,
  ]),
).sort();

const ORDINARY_DYNAMIC_FACADES = Array.from(
  new Set([
    ...REQUIRED_DYNAMIC_FACADES,
    ...CHUNK_MANIFEST.dynamicFacades.ordinaryOnly,
  ]),
).sort();

// Mermaid bundles its own diagram grammars, parser chunks and optional KaTeX
// behind dynamic imports reachable only from `mermaidEngine.ts`.
const MERMAID_VENDOR_DYNAMIC_FACADE =
  /^node_modules\/(?:@mermaid-js\/|mermaid\/|katex\/)/;

const MERMAID_PRUNE_PREFIX = "\0sage-mermaid-prune:";

const isMermaidVendorDynamicFacade = (id: string) =>
  MERMAID_VENDOR_DYNAMIC_FACADE.test(id) || id.startsWith(MERMAID_PRUNE_PREFIX);

const appDynamicFacades = (facades: readonly string[]) =>
  facades.filter((id) => !isMermaidVendorDynamicFacade(id));

// Off-startup, CSS-free dynamic entries folded into the shared `deferred-js`
// chunk in desktop-native grouped builds.
const DEFERRED_JS_FOLDED_FACADES: readonly string[] =
  CHUNK_MANIFEST.dynamicFacades.foldedIntoDeferredJs;

const DEFERRED_CHAT_GROUPS: Record<string, readonly string[]> = {
  "chat-setup": CHAT_SETUP_MODULES,
};
const GROUPED_DYNAMIC_FACADES = REQUIRED_DYNAMIC_FACADES.filter(
  (entry) =>
    !Object.values(DEFERRED_CHAT_GROUPS).flat().includes(entry) &&
    !DEFERRED_JS_FOLDED_FACADES.includes(entry),
);

const DEFERRED_PREVIEW_MODULES = chunkGroupModules("deferred-js")
  .filter(
    (entry) =>
      entry.startsWith("src/features/preview/") &&
      !entry.endsWith("/harnessBrowse.ts"),
  )
  .sort();

// Derive expected chunk membership directly from the actual `groups` compiled
// by `vite.config.ts` (`DESKTOP_NATIVE_CODE_SPLITTING_GROUPS`), rather than a
// separate test-only topology table in `chunk-manifest.json`.
function groupMatcher(name: string): RegExp {
  const test = DESKTOP_GROUPS.find((group) => group.name === name)?.test;
  if (!(test instanceof RegExp)) {
    throw new Error(`Expected RegExp matcher for build chunk group "${name}"`);
  }
  return test;
}

const FACADES = {
  workbench: chunkGroupModules("workbench-deps").find((m) =>
    m.endsWith("/Workbench.tsx"),
  )!,
  agent: chunkGroupModules("agent-workbench").find((m) =>
    m.endsWith("/AgentWorkbenchBody.tsx"),
  )!,
  chat: "src/features/chat/ChatSurface.tsx",
  chatPresentation: "src/features/chat/acp/AcpChatPresentation.tsx",
  file: LAZY_FEATURE_ENTRIES["file-surface"]!,
  diff: LAZY_FEATURE_ENTRIES["diff-surface"]!,
  search: LAZY_FEATURE_ENTRIES["search-surface"]!,
  editorRuntime: chunkGroupModules("codemirror-deps")[0]!,
  browser: LAZY_FEATURE_ENTRIES["browser-surface"]!,
  subagent: "src/shell/agent/SubagentSurface.tsx",
  taskResources: LAZY_FEATURE_ENTRIES["agent-task-resources"]!,
  commandPanel: LAZY_FEATURE_ENTRIES["composer-command-panel"]!,
  commandRuntime: LAZY_FEATURE_ENTRIES["composer-command-runtime"]!,
  mcpServers: chunkGroupModules("deferred-js").find((m) =>
    m.endsWith("/ComposerMcpServers.tsx"),
  )!,
  chatSearch: LAZY_FEATURE_ENTRIES["chat-search-control"]!,
  conversationActions: LAZY_FEATURE_ENTRIES["conversation-actions"]!,
  messageActionsTrigger:
    "src/features/chat/conversation/MessageActionsTrigger.tsx",
} as const;

const SPOT_MODULES = {
  shellPageLayers: chunkGroupModules("workbench-deps").find((m) =>
    m.endsWith("/nativePageLayers.ts"),
  )!,
  snapshotProjection: chunkGroupModules("workbench-deps").find((m) =>
    m.endsWith("/snapshotProjection.ts"),
  )!,
  toolItemDetails: "src/features/chat/acp/activity/ToolItemDetails.tsx",
  turnWorkspaceBridge: "src/features/chat/acp/turns/turnWorkspaceBridge.ts",
  agentEditSummary: chunkGroupModules("agent-diff-model").find((m) =>
    m.endsWith("/agentEditSummary.ts"),
  )!,
  snapshotDiff: chunkGroupModules("snapshotDiff").find((m) =>
    m.endsWith("/snapshotDiff.ts"),
  )!,
  agentSettingsState: "src/shared/state/agentSettingsState.ts",
  mermaidEngine: "src/features/artifacts/mermaidEngine.ts",
} as const;

const EDITOR_SURFACE_FACADES = [
  FACADES.workbench,
  FACADES.file,
  FACADES.diff,
  FACADES.search,
  FACADES.editorRuntime,
] as const;

// Derived from the build's `agent-workbench` group rules (explicit modules +
// matched Agent shell/chat modules).
const AGENT_WORKBENCH_MATCHER = groupMatcher("agent-workbench");
const CONSOLIDATED_AGENT_MODULES = [
  ...chunkGroupModules("agent-workbench"),
  "src/shared/state/subagentPaneStore.ts",
  "src/features/chat/acp/projection/chatLiveSnapshot.ts",
  "src/features/chat/acp/projection/useAcpChatLiveSnapshot.ts",
  "src/features/chat/composer/composerChrome.ts",
  "src/shared/state/harnessBrowseStore.ts",
  "src/shell/agent/AgentChatPanes.tsx",
  "src/shell/agent/AgentTaskHeader.tsx",
  "src/shell/agent/agentTaskHeaderLazy.ts",
  "src/shell/artifacts/AgentArtifactCollapsedPane.tsx",
  "src/shell/artifacts/AgentArtifactPane.tsx",
  "src/shell/artifacts/useAgentArtifactFollowLifecycle.ts",
  "src/shell/navigation/AgentRailOptionsMenu.tsx",
  "src/shell/navigation/AgentRailSections.tsx",
  "src/shell/navigation/LeftSidebar.tsx",
  "src/shell/navigation/agentChatRail.ts",
  "src/shell/navigation/agentRailStatusView.ts",
  "src/shell/navigation/agentRailViewPrefs.ts",
]
  .filter((mod) => AGENT_WORKBENCH_MATCHER.test(mod) || mod.startsWith("src/"))
  .sort();

const TOPOLOGY = {
  transcriptDecoders: [
    "src/services/acpDesktopResponseTurns.ts",
    "src/services/acpDesktopResponseItems.ts",
    "src/services/acpDesktopResponsePayloads.ts",
    "src/services/acpDesktopPreview.ts",
    "src/services/acpDesktopPermission.ts",
  ],
  agentOnlyExcludedFromEditor: [
    "src/features/chat/composer/composerChrome.ts",
    "src/shell/navigation/agentChatRail.ts",
    "src/shell/navigation/agentRailStatusView.ts",
  ],
  editorTabAndGitExcludedFromAgent: [
    "src/features/git/gitDecorations.ts",
    "src/features/git/GitDecorationsView.tsx",
    "src/shell/tabs/TabStrip.tsx",
    "src/features/git/git-decorations.css",
  ],
  chatOnlyExcludedFromEditor: [
    FACADES.chat,
    "src/features/chat/composer/ComposerQueuedPrompts.tsx",
    "src/features/chat/acp/projection/AcpAnnouncementRegions.tsx",
    SPOT_MODULES.agentEditSummary,
    "src/features/chat/acp/turns/chatEditSummary.ts",
    SPOT_MODULES.turnWorkspaceBridge,
  ],
  conversationDetailModules: [
    "src/features/chat/conversation/ForkChat.tsx",
    "src/features/chat/conversation/RewindChatDialog.tsx",
    "src/features/chat/conversation/ForkHistory.tsx",
  ],
  conversationEligibilityModule:
    "src/features/chat/conversation/conversationActionAvailability.ts",
  chatHelperModules: [
    "src/features/chat/acp/activity/TurnActivityItem.tsx",
    "src/features/chat/acp/activity/PrimaryActivities.tsx",
    "src/features/chat/acp/turns/ChatCodeBlock.tsx",
  ],
  offPaintDeferredModules: [
    FACADES.taskResources,
    LAZY_FEATURE_ENTRIES["agent-resources-popover"]!,
    "src/features/chat/home/ChatProjectCreationSurface.tsx",
    LAZY_FEATURE_ENTRIES["chat-search-execution"]!,
    "src/features/chatSearch/ChatSearchResults.tsx",
    LAZY_FEATURE_ENTRIES["agent-archived-settings"]!,
    LAZY_FEATURE_ENTRIES["composer-chrome"]!,
    "src/shell/navigation/ProjectChatHoverCard.tsx",
  ],
  colocatedPairs: [
    [
      "src/features/chat/home/draftImages.ts",
      LAZY_FEATURE_ENTRIES["composer-section-menu"]!,
    ],
    ["src/features/chat/home/draftCommands.ts", FACADES.commandRuntime],
    [
      "src/features/chat/state/draftFileHandoffSelectors.ts",
      LAZY_FEATURE_ENTRIES["composer-paste"]!,
    ],
    ["src/features/chatSearch/api/chatSearchDesktop.ts", FACADES.chatSearch],
  ],
  chatSearchIncluded: [
    "src/features/chatSearch/chatSearchDomain.ts",
    "src/features/chatSearch/chatSearchFanout.ts",
  ],
  chatSearchExcluded: [
    LAZY_FEATURE_ENTRIES["chat-search-execution"]!,
    "src/features/chatSearch/ChatSearchResults.tsx",
  ],
  isolatedDeferredModules: [
    LAZY_FEATURE_ENTRIES["agent-artifact-tab-strip"]!,
    "src/shell/artifacts/artifactChipStats.ts",
    LAZY_FEATURE_ENTRIES["chat-handoff-dialog"]!,
    LAZY_FEATURE_ENTRIES["chat-handoff-control"]!,
  ],
  commandRuntimeModules: [
    "src/features/chat/commands/slashCommandTurn.ts",
    "src/services/acpCommandsDesktop.ts",
    "src/domain/acp/acpCommandPlacement.ts",
  ],
  offInitialGraphModules: [
    "src/features/files/markdown/markdownPreview.ts",
    "src/features/files/markdown/markdownTokens.ts",
    ...chunkGroupModules("agent-diff-model").filter((m) =>
      m.endsWith("/agentDiff.ts"),
    ),
    ...chunkGroupModules("snapshotDiff").filter((m) =>
      /(?:acpFileSnapshot|agentDiffAdmission|agentDiffLoad|snapshotDiff)\.ts$/.test(
        m,
      ),
    ),
    FACADES.agent,
    FACADES.taskResources,
    LAZY_FEATURE_ENTRIES["agent-resources-popover"]!,
    LAZY_FEATURE_ENTRIES["settings-surface"]!,
    LAZY_FEATURE_ENTRIES["source-control-view"]!,
    FACADES.workbench,
  ],
  fileClosureExcludedMarkdown: [
    "src/features/files/markdown/markdownPreview.ts",
    "src/features/files/markdown/markdownTokens.ts",
    "src/features/files/markdown/MarkdownBlocks.tsx",
  ],
} as const;

// `@lezer/lr` is grouped with css/html/javascript in `lezer-shared`, so every
// language facade shares those three while keeping json/markdown/python/rust
// isolated to their own lazy language packs.
const LEZER_SHARED_PARSERS = [
  "@lezer/css",
  "@lezer/html",
  "@lezer/javascript",
] as const;

const CODEMIRROR_LANGUAGE_PARSER_ALLOWLIST = {
  css: [...LEZER_SHARED_PARSERS],
  html: [...LEZER_SHARED_PARSERS],
  json: [...LEZER_SHARED_PARSERS, "@lezer/json"],
  markdown: [...LEZER_SHARED_PARSERS, "@lezer/markdown"],
  python: [...LEZER_SHARED_PARSERS, "@lezer/python"],
  rust: [...LEZER_SHARED_PARSERS, "@lezer/rust"],
} as const;

type EditorLanguageWithParser =
  keyof typeof CODEMIRROR_LANGUAGE_PARSER_ALLOWLIST;

type DesktopRolldownOutput = NonNullable<
  NonNullable<NonNullable<InlineConfig["build"]>["rolldownOptions"]>["output"]
>;

function codeSplittingGroups(output: DesktopRolldownOutput | undefined) {
  if (!output || Array.isArray(output)) return undefined;
  const codeSplitting = output.codeSplitting;
  if (!codeSplitting || typeof codeSplitting !== "object") return undefined;
  return codeSplitting.groups;
}

function initialGroupConfig(command: "build" | "serve", mode: string) {
  return viteConfig({ command, mode });
}

function setDesktopGraphGroups(
  configured: InlineConfig,
  groups?: typeof DESKTOP_GROUPS,
) {
  const output = configured.build?.rolldownOptions?.output;
  if (!output || Array.isArray(output))
    throw new Error("Expected one desktop output configuration");
  output.codeSplitting = groups ? { groups } : undefined;
}

function desktopGraphConfig(withInitialGroup: boolean): InlineConfig {
  const configured = initialGroupConfig("build", DESKTOP_NATIVE_BUILD_MODE);
  const buildConfig = { ...configured.build };
  if (!withInitialGroup) setDesktopGraphGroups(configured);
  return {
    ...configured,
    configFile: false,
    mode: DESKTOP_NATIVE_BUILD_MODE,
    root,
    build: {
      ...buildConfig,
      emptyOutDir: false,
      write: false,
    },
  };
}

function legacyChunkGroupConfig(): InlineConfig {
  const configured = desktopGraphConfig(true);
  setDesktopGraphGroups(configured, LANE_BASE_DESKTOP_GROUPS);
  return configured;
}

function graphInventory(result: Awaited<ReturnType<typeof build>>) {
  const outputs = Array.isArray(result) ? result : [result];
  const chunks = outputs
    .flatMap((output) => ("output" in output ? output.output : []))
    .filter((asset) => asset.type === "chunk");
  const byFileName = new Map(chunks.map((chunk) => [chunk.fileName, chunk]));
  const modules = (entries: readonly (typeof chunks)[number][]) =>
    entries.flatMap((chunk) => Object.keys(chunk.modules)).sort();
  const staticChunkFiles = (entry: (typeof chunks)[number]) => {
    const files = new Set([entry.fileName]);
    const pending = [entry.fileName];
    while (pending.length > 0) {
      const fileName = pending.pop();
      if (!fileName) continue;
      const chunk = byFileName.get(fileName);
      for (const imported of chunk?.imports ?? []) {
        if (!files.has(imported)) {
          files.add(imported);
          pending.push(imported);
        }
      }
    }
    return [...files]
      .map((fileName) => byFileName.get(fileName))
      .filter((chunk): chunk is (typeof chunks)[number] => Boolean(chunk));
  };
  const staticChunkClosure = (entry: (typeof chunks)[number]) =>
    modules(staticChunkFiles(entry));
  const initialFiles = new Set(
    chunks.filter((chunk) => chunk.isEntry).map((chunk) => chunk.fileName),
  );
  const pending = [...initialFiles];
  while (pending.length > 0) {
    const fileName = pending.pop();
    if (!fileName) continue;
    const chunk = byFileName.get(fileName);
    for (const imported of chunk?.imports ?? []) {
      if (!initialFiles.has(imported)) {
        initialFiles.add(imported);
        pending.push(imported);
      }
    }
  }
  const normalizeModuleId = (id: string) => {
    const rel = path.relative(root, id).split(path.sep).join("/");
    const nm = rel.lastIndexOf("/node_modules/");
    return nm >= 0 ? rel.slice(nm + 1) : rel;
  };
  const dynamicFiles = new Set(chunks.flatMap((chunk) => chunk.dynamicImports));
  const dynamicStaticClosures = chunks
    .filter((chunk) => chunk.isDynamicEntry || dynamicFiles.has(chunk.fileName))
    .map((chunk) => ({
      facadeModuleId: chunk.facadeModuleId
        ? normalizeModuleId(chunk.facadeModuleId)
        : undefined,
      modules: Object.keys(chunk.modules).sort(),
      staticClosure: staticChunkClosure(chunk),
    }));
  return {
    allModules: modules(chunks),
    staticClosuresByFile: new Map(
      chunks.map((chunk) => [chunk.fileName, staticChunkClosure(chunk)]),
    ),
    moduleFiles: new Map(
      chunks.flatMap((chunk) =>
        Object.keys(chunk.modules).map((id) => [
          normalizeModuleId(id),
          chunk.fileName,
        ]),
      ),
    ),
    chunkNames: new Map(chunks.map((chunk) => [chunk.fileName, chunk.name])),
    dynamicFacades: dynamicStaticClosures
      .flatMap(({ facadeModuleId }) => (facadeModuleId ? [facadeModuleId] : []))
      .sort(),
    dynamicStaticClosures,
    entryCount: chunks.filter((chunk) => chunk.isEntry).length,
    initialModules: modules(
      [...initialFiles]
        .map((fileName) => byFileName.get(fileName))
        .filter((chunk): chunk is (typeof chunks)[number] => Boolean(chunk)),
    ),
  };
}

function parserPackages(closure: readonly string[]): string[] {
  return closure
    .map((id) => id.replaceAll("\\", "/"))
    .flatMap((id) => {
      const match = id.match(
        /node_modules\/@lezer\/(css|html|javascript|json|markdown|python|rust)\//,
      );
      return match ? [`@lezer/${match[1]}`] : [];
    })
    .filter((value, index, values) => values.indexOf(value) === index)
    .sort();
}

function languageStaticClosure(
  graph: ReturnType<typeof graphInventory>,
  language: EditorLanguageWithParser,
): readonly string[] {
  const facadeModuleId = CODEMIRROR_LANGUAGE_DYNAMIC_FACADES[language];
  const matches = graph.dynamicStaticClosures.filter(
    (closure) => closure.facadeModuleId === facadeModuleId,
  );
  expect(matches).toHaveLength(1);
  return matches[0]!.staticClosure;
}

function closureForModule(
  graph: ReturnType<typeof graphInventory>,
  id: string,
) {
  const file = graph.moduleFiles.get(id);
  const closure = graph.staticClosuresByFile.get(file ?? "");
  if (!closure) throw new Error(`Missing static closure for ${id}`);
  return closure;
}

// The workbench-deps group pins shared page-layer state to the shell chunk,
// whichever menu or dialog imports it first, so it joins every closure that
// loads that chunk: the Workbench and the Editors, but not the Agent body.
const SHELL_PAGE_LAYERS = SPOT_MODULES.shellPageLayers;
const SHELL_PAGE_LAYER_FACADES = new Set<string>([
  ...EDITOR_SURFACE_FACADES,
  ...Object.values(CODEMIRROR_LANGUAGE_DYNAMIC_FACADES),
]);

function expectNoNewFeatureModules(
  graph: ReturnType<typeof graphInventory>,
  baseline: ReturnType<typeof graphInventory>,
  facade: string,
  additionalBaseline: readonly string[] = [],
) {
  const allowed = new Set([
    ...closureForModule(baseline, facade),
    ...additionalBaseline,
  ]);
  if (SHELL_PAGE_LAYER_FACADES.has(facade)) {
    const pageLayers = graph.moduleFiles.get(SHELL_PAGE_LAYERS);
    expect(graph.chunkNames.get(pageLayers ?? "")).toBe("workbench-deps");
    allowed.add(path.join(root, SHELL_PAGE_LAYERS).split(path.sep).join("/"));
  }
  expect(
    closureForModule(graph, facade).filter(
      (id) =>
        !allowed.has(id) && !id.endsWith(`/${SPOT_MODULES.snapshotProjection}`),
    ),
    facade,
  ).toEqual([]);
}

describe("desktop-native runtime resolver", () => {
  it("loads transcript decoders with Chat rather than harness discovery", async () => {
    const graph = graphInventory(await build(desktopGraphConfig(true)));
    for (const module of TOPOLOGY.transcriptDecoders) {
      expect(
        graph.initialModules.some((id) => id.endsWith(`/${module}`)),
        module,
      ).toBe(false);
      expect(
        closureForModule(graph, FACADES.chatPresentation).some((id) =>
          id.endsWith(`/${module}`),
        ),
        module,
      ).toBe(true);
    }
  }, 90_000);

  it("keeps Agent-only rail and composer logic out of Editor closures", async () => {
    const graph = graphInventory(await build(desktopGraphConfig(true)));
    for (const facade of EDITOR_SURFACE_FACADES) {
      for (const module of TOPOLOGY.agentOnlyExcludedFromEditor) {
        expect(
          closureForModule(graph, facade).some((id) =>
            id.endsWith(`/${module}`),
          ),
          `${facade}: ${module}`,
        ).toBe(false);
      }
    }
  }, 90_000);

  it("keeps the Editor tab strip and its Git decorations (EP-13) out of the Agent first-Chat closure", async () => {
    const graph = graphInventory(await build(desktopGraphConfig(true)));
    for (const facade of [
      FACADES.workbench,
      FACADES.agent,
      FACADES.chat,
      FACADES.chatPresentation,
    ]) {
      for (const module of TOPOLOGY.editorTabAndGitExcludedFromAgent) {
        expect(
          closureForModule(graph, facade).some((id) =>
            id.endsWith(`/${module}`),
          ),
          `${facade}: ${module}`,
        ).toBe(false);
      }
    }
  }, 90_000);

  it("redirects only the canonical runtime import to the simulator in fixture modes", () => {
    for (const [command, mode] of [
      ["serve", UI_FIXTURE_MODE],
      ["serve", "test"],
    ]) {
      expect(
        resolveSimulatorWorkbenchRuntime(
          command!,
          mode!,
          "../ports/workbenchRuntime",
          importer,
        ),
      ).toBe(simulatorRuntime);
      expect(
        resolveSimulatorWorkbenchRuntime(
          command!,
          mode!,
          "/src/ports/workbenchRuntime.ts",
        ),
      ).toBe(simulatorRuntime);
      expect(
        resolveSimulatorWorkbenchRuntime(
          command!,
          mode!,
          "../ports/nativeWorkbenchPorts",
          importer,
        ),
      ).toBeUndefined();
    }
  });

  it("keeps the app and the desktop build on the native-only runtime", () => {
    for (const [command, mode] of [
      ["build", DESKTOP_NATIVE_BUILD_MODE],
      ["serve", "development"],
      ["build", UI_FIXTURE_MODE],
    ]) {
      expect(
        resolveSimulatorWorkbenchRuntime(
          command!,
          mode!,
          "../ports/workbenchRuntime",
          importer,
        ),
      ).toBeUndefined();
      expect(simulatorWorkbenchRuntimePlugin(command!, mode!)).toBeUndefined();
    }
    expect(
      resolveSimulatorWorkbenchRuntime(
        "serve",
        "test",
        "./workbenchRuntime",
        path.join(root, "src/ports/workbenchRuntime.test.ts"),
      ),
    ).toBeUndefined();
  });
});

describe("desktop-native chunk topology", () => {
  it("validates single-source chunk manifest ownership and paths on disk", () => {
    expect("topology" in CHUNK_MANIFEST).toBe(false);
    expect(BUDGET_LAZY_GROUPS.map((c) => c.group).sort()).toEqual(
      Object.keys(LAZY_FEATURE_ENTRIES).sort(),
    );
    const groups = CHUNK_MANIFEST.groups as readonly ChunkGroupSpec[];
    expect(DESKTOP_GROUPS.map((g) => g.name)).toEqual(
      groups.map((g) => g.name),
    );
    const seenModules = new Map<string, string>();
    for (const group of groups) {
      for (const mod of group.modules ?? []) {
        expect(mod.startsWith("src/"), `${group.name}: ${mod}`).toBe(true);
        expect(existsSync(path.join(root, mod)), `${group.name}: ${mod}`).toBe(
          true,
        );
        expect(
          seenModules.has(mod),
          `${mod} duplicated in ${seenModules.get(mod)} and ${group.name}`,
        ).toBe(false);
        seenModules.set(mod, group.name);
      }
    }
    const deferredSet = new Set(chunkGroupModules("deferred-js"));
    for (const folded of DEFERRED_JS_FOLDED_FACADES) {
      expect(deferredSet.has(folded), `folded facade ${folded}`).toBe(true);
    }
    for (const facade of [
      ...COMPOSER_MENU_DYNAMIC_FACADES,
      ...REQUEST_ONLY_DYNAMIC_FACADES,
      ...UNBUDGETED_DYNAMIC_FACADES,
      ...CHUNK_MANIFEST.dynamicFacades.ordinaryOnly,
      ...Object.values(FACADES),
      ...EDITOR_SURFACE_FACADES,
      ...CONSOLIDATED_AGENT_MODULES,
      ...TOPOLOGY.transcriptDecoders,
      ...TOPOLOGY.agentOnlyExcludedFromEditor,
      ...TOPOLOGY.editorTabAndGitExcludedFromAgent,
      ...TOPOLOGY.chatOnlyExcludedFromEditor,
      ...TOPOLOGY.conversationDetailModules,
      TOPOLOGY.conversationEligibilityModule,
      ...TOPOLOGY.chatHelperModules,
      ...TOPOLOGY.offPaintDeferredModules,
      ...TOPOLOGY.colocatedPairs.flat(),
      ...TOPOLOGY.chatSearchIncluded,
      ...TOPOLOGY.chatSearchExcluded,
      ...TOPOLOGY.isolatedDeferredModules,
      ...TOPOLOGY.commandRuntimeModules,
      ...TOPOLOGY.offInitialGraphModules,
      ...Object.values(SPOT_MODULES),
      ...TOPOLOGY.fileClosureExcludedMarkdown,
    ]) {
      if (!facade.startsWith("node_modules/")) {
        expect(existsSync(path.join(root, facade)), facade).toBe(true);
      }
    }
  });

  it("ignores generated work and evidence paths without ignoring application source", () => {
    const config = initialGroupConfig("serve", DESKTOP_NATIVE_BUILD_MODE);
    const ignored = config.server?.watch?.ignored;
    const ignores = (file: string) =>
      (Array.isArray(ignored) ? ignored : [ignored]).some((matcher) =>
        typeof matcher === "function"
          ? matcher(file)
          : typeof matcher === "string"
            ? path.matchesGlob(file, matcher)
            : matcher instanceof RegExp && matcher.test(file),
      );
    for (const generated of [
      "work/landing-tmp/fixture/tsconfig.json",
      "work/landing-tmp/fixture/index.html",
      "output/ui-results/index.html",
      "local-evidence/receipt.json",
      "src-tauri/src/lib.rs",
    ]) {
      expect(ignores(path.join(root, generated)), generated).toBe(true);
    }
    for (const source of [
      "index.html",
      "tsconfig.json",
      "src/app/store.ts",
      "src/features/work/Surface.tsx",
      "tests/ui/fixtures/visualScenarios.ts",
    ]) {
      expect(ignores(path.join(root, source)), source).toBe(false);
    }
  });

  it("keeps chat announcements, edit summaries and queued-tray sizing out of Editor closures", async () => {
    const graph = graphInventory(await build(desktopGraphConfig(true)));
    const chatOnly = TOPOLOGY.chatOnlyExcludedFromEditor;
    for (const facade of EDITOR_SURFACE_FACADES) {
      const closure = closureForModule(graph, facade);
      for (const module of chatOnly)
        expect(
          closure.some((id) => id.endsWith(module)),
          `${facade}: ${module}`,
        ).toBe(false);
    }
    const chat = closureForModule(graph, FACADES.chat);
    for (const module of COMPOSER_MENU_DYNAMIC_FACADES) {
      expect(
        graph.dynamicStaticClosures.some((closure) =>
          closure.modules.some((id) => id.endsWith(module)),
        ),
        module,
      ).toBe(true);
      expect(
        chat.some((id) => id.endsWith(module)),
        module,
      ).toBe(false);
      expect(
        graph.initialModules.some((id) => id.endsWith(module)),
        module,
      ).toBe(false);
    }
    const conversationDetails = TOPOLOGY.conversationDetailModules;
    const conversation = closureForModule(graph, FACADES.conversationActions);
    const messageTrigger = closureForModule(
      graph,
      FACADES.messageActionsTrigger,
    );
    for (const module of conversationDetails) {
      expect(
        chat.some((id) => id.endsWith(module)),
        module,
      ).toBe(false);
      expect(
        messageTrigger.some((id) => id.endsWith(module)),
        module,
      ).toBe(false);
      expect(
        conversation.some((id) => id.endsWith(module)),
        module,
      ).toBe(true);
    }
    // Eligibility is needed before opening a menu; it still stays off startup.
    const eligibility = TOPOLOGY.conversationEligibilityModule;
    expect(messageTrigger.some((id) => id.endsWith(eligibility))).toBe(true);
    expect(conversation.some((id) => id.endsWith(eligibility))).toBe(true);
    expect(chat.some((id) => id.endsWith(eligibility))).toBe(false);
    expect(graph.initialModules.some((id) => id.endsWith(eligibility))).toBe(
      false,
    );
    // agentEditSummary, chatEditSummary and the lazy queued-message rows are not static.
    for (const module of chatOnly.filter(
      (id) =>
        !id.endsWith("agentEditSummary.ts") &&
        !id.endsWith("chatEditSummary.ts") &&
        !id.endsWith("ComposerQueuedPrompts.tsx"),
    ))
      expect(
        chat.some((id) => id.endsWith(module)),
        module,
      ).toBe(true);
    expect(chat.some((id) => id.endsWith(SPOT_MODULES.agentEditSummary))).toBe(
      false,
    );
  }, 90_000);

  it("keeps the Agent-body reserve separate from the Editor shell", () => {
    expect(DESKTOP_GROUPS[0]).toEqual(BASELINE_DESKTOP_GROUPS[0]);
    const workbench = DESKTOP_GROUPS.find(
      (group) => group.name === "workbench-deps",
    );
    const agent = DESKTOP_GROUPS.find(
      (group) => group.name === "agent-workbench",
    );
    expect(workbench?.priority).toBe(1);
    if (!(workbench?.test instanceof RegExp))
      throw new Error("Expected a bounded Workbench filter");
    if (!(agent?.test instanceof RegExp))
      throw new Error("Expected a bounded Agent filter");
    for (const separator of ["/", "\\"]) {
      const id = (module: string) =>
        `${root}/src/shell/${module}.tsx`.replaceAll("/", separator);
      expect(workbench.test.test(id("Workbench"))).toBe(true);
      expect(workbench.test.test(id("agent/AgentWorkbenchBody"))).toBe(false);
      expect(agent.test.test(id("agent/AgentWorkbenchBody"))).toBe(true);
      expect(agent.test.test(id("Workbench"))).toBe(false);
      for (const module of [
        "agent/SubagentSurface",
        "SettingsSurface",
        "sourceControl/SourceControlView",
        "terminal/TerminalDock",
        "terminal/TerminalDockShell",
      ]) {
        expect(workbench.test.test(id(module)), module).toBe(false);
        expect(agent.test.test(id(module)), module).toBe(false);
      }
    }
  });

  it("preserves chat-helper ownership without adding feature modules to lane-base closures", async () => {
    const baselineConfig = desktopGraphConfig(true);
    setDesktopGraphGroups(baselineConfig, LANE_BASE_DESKTOP_GROUPS);
    const baseline = await build(baselineConfig);
    const grouped = await build(desktopGraphConfig(true));
    const baselineGraph = graphInventory(baseline);
    const groupedGraph = graphInventory(grouped);
    const files = TOPOLOGY.chatHelperModules.map((id) =>
      groupedGraph.moduleFiles.get(id),
    );
    expect(files.every((file) => typeof file === "string")).toBe(true);
    expect(new Set(files).size).toBe(1);
    expect(groupedGraph.chunkNames.get(files[0]!)).toBe("agent-workbench");
    for (const facade of [
      FACADES.agent,
      FACADES.editorRuntime,
      FACADES.file,
      FACADES.diff,
    ]) {
      expectNoNewFeatureModules(
        groupedGraph,
        baselineGraph,
        facade,
        facade === FACADES.agent
          ? closureForModule(baselineGraph, FACADES.chatPresentation)
          : [],
      );
    }
  }, 90_000);

  it("preserves the legacy module graph while separating Agent and Editor closures", async () => {
    const baselineConfig = legacyChunkGroupConfig();
    const baseline = await build(baselineConfig);
    const grouped = await build(desktopGraphConfig(true));
    const baselineGraph = graphInventory(baseline);
    const groupedGraph = graphInventory(grouped);
    const workbench = FACADES.workbench;
    const agent = FACADES.agent;
    const sharedFile = groupedGraph.moduleFiles.get(workbench);
    expect(groupedGraph.chunkNames.get(sharedFile!)).toBe("workbench-deps");
    expect(groupedGraph.moduleFiles.get(SHELL_PAGE_LAYERS)).toBe(sharedFile);
    const agentFile = groupedGraph.moduleFiles.get(agent);
    expect(groupedGraph.chunkNames.get(agentFile!)).toBe("agent-workbench");
    expect(agentFile).not.toBe(sharedFile);
    expect(groupedGraph.moduleFiles.get(FACADES.chat)).toBe(agentFile);
    for (const module of CONSOLIDATED_AGENT_MODULES) {
      expect(groupedGraph.moduleFiles.get(module), module).toBe(agentFile);
    }
    const deferredFile = groupedGraph.moduleFiles.get(
      DEFERRED_PREVIEW_MODULES[0]!,
    );
    expect(groupedGraph.chunkNames.get(deferredFile!)).toBe("deferred-js");
    expect(deferredFile).not.toBe(agentFile);
    expect(deferredFile).not.toBe(sharedFile);
    for (const module of DEFERRED_PREVIEW_MODULES) {
      expect(groupedGraph.moduleFiles.get(module), module).toBe(deferredFile);
    }
    for (const isolatedModule of TOPOLOGY.isolatedDeferredModules) {
      const isolatedFile = groupedGraph.moduleFiles.get(isolatedModule);
      expect(isolatedFile, isolatedModule).toBeDefined();
      expect(isolatedFile, isolatedModule).not.toBe(agentFile);
      expect(isolatedFile, isolatedModule).not.toBe(sharedFile);
    }
    const resources = FACADES.taskResources;
    const resourcesFile = groupedGraph.moduleFiles.get(resources);
    expect(groupedGraph.chunkNames.get(resourcesFile!)).toBe(
      "AgentTaskResources",
    );
    expect(resourcesFile).not.toBe(agentFile);
    expect(resourcesFile).not.toBe(sharedFile);
    for (const facade of [workbench, agent]) {
      for (const module of TOPOLOGY.offPaintDeferredModules) {
        expect(closureForModule(groupedGraph, facade)).not.toContain(
          path.join(root, module).split(path.sep).join("/"),
        );
      }
    }
    for (const [moduleA, moduleB] of TOPOLOGY.colocatedPairs) {
      expect(
        groupedGraph.moduleFiles.get(moduleA!),
        `${moduleA} -> ${moduleB}`,
      ).toBe(groupedGraph.moduleFiles.get(moduleB!));
    }
    // Chat search's dialog and native adapter share a lazy chunk outside Agent and Workbench.
    const searchFile = groupedGraph.moduleFiles.get(FACADES.chatSearch);
    expect(searchFile).not.toBe(agentFile);
    expect(searchFile).not.toBe(sharedFile);
    // Domain and fan-out helpers stay with the dialog; deferred execution
    // imports only types from them.
    for (const module of TOPOLOGY.chatSearchIncluded) {
      expect(
        closureForModule(groupedGraph, FACADES.chatSearch),
        module,
      ).toContain(path.join(root, module).split(path.sep).join("/"));
    }
    for (const module of TOPOLOGY.chatSearchExcluded) {
      expect(
        closureForModule(groupedGraph, FACADES.chatSearch).some((id) =>
          id.endsWith(`/${module}`),
        ),
        module,
      ).toBe(false);
    }
    // The shared menu and the searchable picker list built on it load as
    // one chunk, outside the Agent body and the initial set. The Agent
    // header menu body keeps a chunk of its own.
    const menuModules = chunkGroupModules("menu-popover");
    const menuFile = groupedGraph.moduleFiles.get(menuModules[0]!);
    expect(groupedGraph.chunkNames.get(menuFile!)).toBe("menu-popover");
    expect(menuFile).not.toBe(agentFile);
    expect(menuFile).not.toBe(sharedFile);
    for (const module of menuModules) {
      expect(groupedGraph.moduleFiles.get(module), module).toBe(menuFile);
      expect(groupedGraph.initialModules, module).not.toContain(
        path.join(root, module).split(path.sep).join("/"),
      );
    }
    expect(groupedGraph.allModules).toEqual(baselineGraph.allModules);
    expect(groupedGraph.initialModules).toEqual(baselineGraph.initialModules);
    expect(new Set(groupedGraph.allModules).size).toBe(
      groupedGraph.allModules.length,
    );
    const subagent = FACADES.subagent;
    const childFile = groupedGraph.moduleFiles.get(subagent);
    expect(groupedGraph.chunkNames.get(childFile!)).toBe("SubagentSurface");
    expect(childFile).not.toBe(sharedFile);
    // Browser subscriptions load native APIs on demand, outside UI closures.
    for (const facade of [workbench, agent, FACADES.browser]) {
      expect(
        closureForModule(groupedGraph, facade).filter((id) =>
          /node_modules\/@tauri-apps\/api\/(?:core|event)\.js$/.test(id),
        ),
        facade,
      ).toEqual([]);
    }
    expect(appDynamicFacades(groupedGraph.dynamicFacades)).toEqual(
      GROUPED_DYNAMIC_FACADES,
    );
    expect(
      groupedGraph.dynamicFacades.filter((id) =>
        MERMAID_VENDOR_DYNAMIC_FACADE.test(id),
      ).length,
    ).toBeGreaterThan(0);
    for (const [name, modules] of Object.entries(DEFERRED_CHAT_GROUPS)) {
      const file = groupedGraph.moduleFiles.get(modules[0]!);
      expect(groupedGraph.chunkNames.get(file!)).toBe(name);
      expect(
        groupedGraph.dynamicStaticClosures.some((closure) =>
          closure.modules.some((id) => id.endsWith(modules[0]!)),
        ),
        name,
      ).toBe(true);
      for (const module of modules) {
        expect(groupedGraph.moduleFiles.get(module), module).toBe(file);
        for (const root of [workbench, agent]) {
          expect(
            closureForModule(groupedGraph, root).some((id) =>
              id.endsWith(module),
            ),
            `${root}: ${module}`,
          ).toBe(false);
        }
      }
    }
    const panel = FACADES.commandPanel;
    const commandRuntime = FACADES.commandRuntime;
    const commandRuntimeFile = groupedGraph.moduleFiles.get(commandRuntime);
    expect(commandRuntimeFile).toBeDefined();
    for (const module of TOPOLOGY.commandRuntimeModules) {
      expect(groupedGraph.moduleFiles.get(module), module).toBe(
        commandRuntimeFile,
      );
      for (const root of [workbench, agent]) {
        expect(
          closureForModule(groupedGraph, root).some((id) =>
            id.endsWith(module),
          ),
          `${root}: ${module}`,
        ).toBe(false);
      }
    }
    const mcp = FACADES.mcpServers;
    expect(
      groupedGraph.chunkNames.get(groupedGraph.moduleFiles.get(mcp)!),
    ).toBe("deferred-js");
    expect(groupedGraph.moduleFiles.get(mcp)).not.toBe(
      groupedGraph.moduleFiles.get(panel),
    );
    for (const root of [workbench, agent]) {
      expect(
        closureForModule(groupedGraph, root).some((id) => id.endsWith(mcp)),
        root,
      ).toBe(false);
    }
    for (const facade of [agent, ...EDITOR_SURFACE_FACADES]) {
      expectNoNewFeatureModules(
        groupedGraph,
        baselineGraph,
        facade,
        facade === agent
          ? closureForModule(baselineGraph, FACADES.chatPresentation)
          : [],
      );
    }
    for (const facade of [workbench, agent, FACADES.chatPresentation]) {
      expect(
        closureForModule(groupedGraph, facade).some((id) =>
          id.endsWith(subagent),
        ),
        facade,
      ).toBe(false);
    }
    for (const facade of [workbench, agent, subagent]) {
      expect(
        closureForModule(groupedGraph, facade).some((id) =>
          /(?:@codemirror|@xterm|MermaidFigure\.tsx|CodeMirrorEditorRuntime\.ts|TerminalDock\.tsx)/.test(
            id,
          ),
        ),
        facade,
      ).toBe(false);
    }
    for (const facade of Object.values(CODEMIRROR_LANGUAGE_DYNAMIC_FACADES)) {
      expectNoNewFeatureModules(
        groupedGraph,
        baselineGraph,
        facade,
        closureForModule(baselineGraph, FACADES.editorRuntime),
      );
    }
    const presentation = FACADES.chatPresentation;
    const presentationFile = groupedGraph.moduleFiles.get(presentation);
    expect(presentationFile).toBe(agentFile);
    expect(groupedGraph.chunkNames.get(presentationFile!)).toBe(
      "agent-workbench",
    );
    expect(closureForModule(groupedGraph, presentation)).toContain(
      path.join(root, SPOT_MODULES.toolItemDetails).split(path.sep).join("/"),
    );
    for (const facade of [workbench, agent, presentation]) {
      expect(
        closureForModule(groupedGraph, facade).filter((id) =>
          /(?:TurnEditSummary\.tsx|turnWorkspaceChanges\.ts|HarnessSignInStatus\.tsx|harnessSignIn(?:Bridge)?\.ts|InlineSavedDiff\.tsx|DiffHunks\.tsx|snapshotDiff\.ts|MermaidFigure\.tsx|mermaid[^/]+\.ts|@codemirror|CodeMirrorEditorRuntime\.ts)/.test(
            id,
          ),
        ),
        facade,
      ).toEqual([]);
      expect(
        closureForModule(groupedGraph, facade).some((id) =>
          id.endsWith(SPOT_MODULES.turnWorkspaceBridge),
        ),
        facade,
      ).toBe(facade !== workbench);
    }
    for (const facade of [agent, ...EDITOR_SURFACE_FACADES]) {
      expect(
        closureForModule(groupedGraph, facade).some((id) =>
          id.endsWith(presentation),
        ),
        facade,
      ).toBe(facade === agent);
    }
    const snapshotFile = groupedGraph.moduleFiles.get(
      SPOT_MODULES.snapshotDiff,
    );
    expect(groupedGraph.chunkNames.get(snapshotFile!)).toBe("snapshotDiff");
    for (const module of chunkGroupModules("snapshotDiff").filter(
      (entry) => entry !== SPOT_MODULES.snapshotDiff,
    )) {
      expect(groupedGraph.moduleFiles.get(module), module).toBe(snapshotFile);
      for (const facade of [agent, ...EDITOR_SURFACE_FACADES]) {
        expect(
          closureForModule(groupedGraph, facade).some((id) =>
            id.endsWith(module),
          ),
          `${facade}: ${module}`,
        ).toBe(false);
      }
    }
    const runtimeFile = groupedGraph.moduleFiles.get(FACADES.editorRuntime);
    expect(groupedGraph.chunkNames.get(runtimeFile!)).toBe("codemirror-deps");
  }, 90_000);

  it("enables bounded desktop groups only for the desktop-native build", async () => {
    expect(typeof Range).toBe("undefined");
    const desktopBuild = await resolveConfig(
      desktopGraphConfig(true),
      "build",
      DESKTOP_NATIVE_BUILD_MODE,
    );
    const desktopServe = initialGroupConfig("serve", DESKTOP_NATIVE_BUILD_MODE);
    const browserBuild = initialGroupConfig("build", "development");

    expect(
      codeSplittingGroups(desktopBuild.build.rolldownOptions?.output),
    ).toEqual(DESKTOP_GROUPS);
    expect(
      codeSplittingGroups(desktopServe.build?.rolldownOptions?.output),
    ).toBeUndefined();
    expect(
      codeSplittingGroups(browserBuild.build?.rolldownOptions?.output),
    ).toBeUndefined();
    expect(desktopBuild.build.rolldownOptions?.optimization).toEqual({
      inlineConst: true,
    });
    expect(desktopBuild.build.rolldownOptions?.output).toMatchObject({
      entryFileNames: "assets/[hash].js",
      chunkFileNames: "assets/[hash].js",
    });
    expect(desktopServe.build?.rolldownOptions).toBeUndefined();
    expect(browserBuild.build?.rolldownOptions).toBeUndefined();
  });

  it("preserves the complete desktop-native module graph and lazy facade oracle in memory", async () => {
    const ordinaryConfig = await resolveConfig(
      desktopGraphConfig(false),
      "build",
      DESKTOP_NATIVE_BUILD_MODE,
    );
    expect(
      codeSplittingGroups(ordinaryConfig.build.rolldownOptions?.output),
    ).toBeUndefined();

    const ordinary = await build(desktopGraphConfig(false));
    const grouped = await build(desktopGraphConfig(true));
    const ordinaryGraph = graphInventory(ordinary);
    const groupedGraph = graphInventory(grouped);

    expect(ordinaryGraph.entryCount).toBe(1);
    expect(groupedGraph.entryCount).toBe(1);
    // Preserve the lazy-boundary shape without making every new module a merge
    // conflict: the initial graph must remain a minority of the full graph.
    // The reference's icon-and-value composer row replaces labels that
    // truncated selected values, requiring one model glyph in the initial graph.
    expect(ordinaryGraph.initialModules.length).toBeLessThanOrEqual(281);
    expect(ordinaryGraph.initialModules.length).toBeLessThanOrEqual(
      Math.ceil(ordinaryGraph.allModules.length * 0.65),
    );
    for (const snapshotModule of [
      ...REQUEST_ONLY_DYNAMIC_FACADES,
      ...TOPOLOGY.offInitialGraphModules,
    ]) {
      expect(
        ordinaryGraph.allModules.some((id) =>
          id.endsWith(`/${snapshotModule}`),
        ),
      ).toBe(true);
      expect(
        ordinaryGraph.initialModules.some((id) =>
          id.endsWith(`/${snapshotModule}`),
        ),
      ).toBe(false);
    }
    expect(groupedGraph.allModules).toEqual(ordinaryGraph.allModules);
    expect(groupedGraph.initialModules).toEqual(ordinaryGraph.initialModules);
    expect(
      closureForModule(ordinaryGraph, FACADES.agent)?.some((id) =>
        id.endsWith(`/${SPOT_MODULES.agentSettingsState}`),
      ),
    ).toBe(true);
    expect(
      groupedGraph.allModules.some((id) => id.endsWith(BROWSER_FIXTURE_MODULE)),
    ).toBe(false);
    expect(
      ordinaryGraph.allModules.some((id) =>
        id.endsWith("node_modules/@tauri-apps/api/window.js"),
      ),
    ).toBe(false);
    expect(appDynamicFacades(groupedGraph.dynamicFacades)).toEqual(
      GROUPED_DYNAMIC_FACADES,
    );
    expect(
      groupedGraph.dynamicFacades.filter((id) =>
        MERMAID_VENDOR_DYNAMIC_FACADE.test(id),
      ).length,
    ).toBeGreaterThan(0);
    expect(appDynamicFacades(ordinaryGraph.dynamicFacades)).toEqual(
      ORDINARY_DYNAMIC_FACADES,
    );
    for (const facade of [
      FACADES.workbench,
      FACADES.agent,
      FACADES.file,
      FACADES.diff,
      FACADES.search,
    ]) {
      expect(
        closureForModule(groupedGraph, facade).some(
          (id) =>
            id.endsWith(`/${SPOT_MODULES.mermaidEngine}`) ||
            /node_modules\/(?:@mermaid-js\/|mermaid\/|katex\/)/.test(id),
        ),
        facade,
      ).toBe(false);
    }

    const fileClosure = closureForModule(groupedGraph, FACADES.file);
    expect(fileClosure).toBeDefined();
    for (const module of TOPOLOGY.fileClosureExcludedMarkdown) {
      expect(fileClosure!.some((id) => id.endsWith(`/${module}`))).toBe(false);
    }

    const editorRuntimeClosure = closureForModule(
      groupedGraph,
      FACADES.editorRuntime,
    );
    expect(
      editorRuntimeClosure?.some((id) =>
        id.includes("node_modules/@codemirror/state/"),
      ),
    ).toBe(true);
    expect(
      editorRuntimeClosure?.some((id) =>
        id.includes("node_modules/@codemirror/lang-"),
      ),
    ).toBe(false);
    expect(parserPackages(editorRuntimeClosure ?? [])).toEqual([]);
    expect(
      editorRuntimeClosure?.some((id) =>
        id.includes("node_modules/@lezer/lr/"),
      ),
    ).toBe(false);

    for (const [language, allowlist] of Object.entries(
      CODEMIRROR_LANGUAGE_PARSER_ALLOWLIST,
    ) as [EditorLanguageWithParser, readonly string[]][]) {
      expect(
        parserPackages(languageStaticClosure(groupedGraph, language)),
      ).toEqual(allowlist);
    }
  }, 90_000);
});
