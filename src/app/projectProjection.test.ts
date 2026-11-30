import { expect, it } from "vitest";
import type {
  BootstrapSnapshot,
  HarnessDefinition,
  ModelOption,
} from "../domain/workbench";
import { currentProjectLayout, snapshotProjection } from "./projectProjection";
import { useWorkbenchStore } from "./store";

it("compacts stale tab positions before persisting layout for a chat send", () => {
  const state = useWorkbenchStore.getState();
  const tabs = [
    {
      id: "settings",
      kind: "settings" as const,
      title: "Settings",
      position: 0,
      pinned: false,
      dirty: false,
    },
    {
      id: "browser-1",
      kind: "browser" as const,
      title: "Browser",
      position: 2,
      pinned: false,
      dirty: false,
    },
    {
      id: "browser-2",
      kind: "browser" as const,
      title: "Browser",
      position: 2,
      pinned: false,
      dirty: false,
    },
  ];
  const layout = currentProjectLayout({
    ...state,
    project: { id: "project", name: "Project", roots: [] },
    tabs,
  });
  expect(layout?.tabs.map((tab) => [tab.id, tab.position])).toEqual([
    ["settings", 0],
    ["browser-1", 1],
    ["browser-2", 2],
  ]);
  expect(tabs.map((tab) => tab.position)).toEqual([0, 2, 2]);
});

it("preserves a valid gapped layout for authoritative transition comparisons", () => {
  const state = useWorkbenchStore.getState();
  const tabs = [
    {
      id: "chat",
      kind: "chat" as const,
      title: "Chat",
      position: 2,
      pinned: false,
      dirty: false,
    },
  ];
  const layout = currentProjectLayout({
    ...state,
    project: { id: "project", name: "Project", roots: [] },
    tabs,
  });
  expect(layout?.tabs).toBe(tabs);
});

it("omits empty-path root selections from persisted selectedResource", () => {
  const state = useWorkbenchStore.getState();
  const layout = currentProjectLayout({
    ...state,
    project: { id: "project", name: "Project", roots: [] },
    selectedRootId: "root-1",
    selectedResource: { rootId: "root-1", relativePath: "" },
  });
  expect(layout?.selectedRootId).toBe("root-1");
  expect(layout?.selectedResource).toBeNull();

  const fileLayout = currentProjectLayout({
    ...state,
    project: { id: "project", name: "Project", roots: [] },
    selectedRootId: "root-1",
    selectedResource: { rootId: "root-1", relativePath: "src/main.rs" },
  });
  expect(fileLayout?.selectedResource).toEqual({
    rootId: "root-1",
    relativePath: "src/main.rs",
  });
});

it("shows the remembered listing for a restored harness still being checked", () => {
  const harness = (
    id: string,
    installState: HarnessDefinition["installState"],
  ) =>
    ({
      id,
      name: id,
      description: "",
      source: "builtIn",
      accountModelDiscovery: false,
      transport: "acp",
      installState,
      bindingId: installState === "available" ? `${id}-binding` : null,
      versionChecking: installState !== "available",
    }) as HarnessDefinition;
  const snapshot = {
    transitionEpoch: 0,
    projects: [],
    project: null,
    tabs: [],
    archivedChats: [],
    activeTabId: null,
    selectedRootId: null,
    selectedResource: null,
    harnesses: [harness("fast", "available"), harness("slow", "unavailable")],
    sessionId: null,
    selectedHarnessId: "slow",
    selectedModelId: "sonnet",
    rememberedModels: [{ id: "sonnet", name: "Sonnet" }],
    messages: [],
    repositories: { roots: [], truncated: false, elapsedMs: 0 },
    turnChanges: [],
    recoveredBuffers: [],
    recoveryNotice: null,
  } as BootstrapSnapshot & { rememberedModels: ModelOption[] };
  // Still being checked, the restored harness keeps its place and listing,
  // though another harness already answered.
  const restored = snapshotProjection(snapshot);
  expect(restored.selectedHarnessId).toBe("slow");
  expect(restored.selectedModelId).toBe("sonnet");
  expect(restored.models).toEqual(snapshot.rememberedModels);
  expect(restored.harnessDiscoveryPhase).toBe("idle");
});
