/**
 * The real Workbench and surface registry, with Rust faked at the IPC edge.
 *
 * Each named surface module records when it is first evaluated, through a
 * pass-through at its dynamic import boundary that returns the real module
 * unchanged. A static import anywhere on the startup path would evaluate it
 * before the Workbench renders; a lazy import evaluates it only when the
 * user opens that surface.
 */
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { clearAcpProjectionRegistry } from "../app/acpProjectionRegistry";
import { snapshotPage, snapshotRef } from "../app/agentDiff.fixture";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import { pinAgentChatOwner } from "../app/agentChatOwner";
import { openAgentArtifact } from "../app/openAgentArtifact";
import { useWorkbenchStore } from "../app/store";
import type { AcpChatPage, ProjectGeneration } from "../domain/acp";
import { parseAgentDiffRef } from "../domain/agentDiff";
import { utf8Bytes } from "../domain/text";
import { fakeNativeEachTest } from "../test/fakeNative";
import { settleLazyModules } from "../test/settleLazyModules";
import { registerWorkbenchSurfaces } from "./registeredSurfaces";
import { renderFileOrDiffCanvas } from "./surfaceRegistry";
import { Workbench } from "./Workbench";
import { writeWorkbenchLayout } from "./workbenchLayoutStorage";

const evaluated = vi.hoisted(() => new Set<string>());
const recordEvaluation = (name: string) => async (original: () => unknown) => {
  evaluated.add(name);
  return original();
};
vi.mock("./SettingsSurface", (original) =>
  recordEvaluation("SettingsSurface")(original),
);
vi.mock("./AgentWorkbenchBody", (original) =>
  recordEvaluation("AgentWorkbenchBody")(original),
);
vi.mock("./SourceControlView", (original) =>
  recordEvaluation("SourceControlView")(original),
);
vi.mock("../features/search/SearchSurface", (original) =>
  recordEvaluation("SearchSurface")(original),
);
vi.mock("../features/diff/DiffSurface", (original) =>
  recordEvaluation("DiffSurface")(original),
);
vi.mock("./TerminalDockShell", (original) =>
  recordEvaluation("TerminalDockShell")(original),
);

const native = fakeNativeEachTest();
const initialState = useWorkbenchStore.getState();
const SESSION_ID = "f99cd56a-32d9-4600-a1f6-000000000001";

beforeEach(() => {
  writeWorkbenchLayout({ windowMode: "editor" });
  // jsdom has no media queries or layout observers (platform edges): a wide
  // window that matches no query.
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: false,
    media: query,
    addEventListener() {},
    removeEventListener() {},
  }));
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  native.handle("get_terminal_dock_visible", () => false);
  native.handle("set_terminal_dock_visible", () => null);
  native.handle("terminal_create", () => ({
    sessionId: SESSION_ID,
    revision: "1",
    shellPath: "/bin/sh",
  }));
  native.handle("terminal_read", () => ({
    bytesBase64: "",
    nextCursor: "0",
    truncated: false,
  }));
  native.handle("terminal_resize", () => null);
  native.handle("terminal_close", () => null);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
  clearAcpProjectionRegistry();
  pinAgentChatOwner(null);
  useWorkbenchStore.setState(initialState, true);
});

describe("Workbench surfaces load on demand", () => {
  // Runs first: the module graph is shared by the whole file.
  it("starts the Editor with every named surface still unloaded", async () => {
    render(createElement(Workbench));
    await settleLazyModules();

    expect(
      screen.getByRole("complementary", { name: "Project tools" }),
    ).toBeInTheDocument();
    expect([...evaluated]).toEqual([]);
  });

  it("loads Settings only when it is opened and shows it", async () => {
    render(createElement(Workbench));
    await settleLazyModules();
    expect(evaluated.has("SettingsSurface")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Open settings" }));
    await settleLazyModules();

    expect(evaluated.has("SettingsSurface")).toBe(true);
    const settings = await screen.findByRole("region", { name: "Settings" });
    expect(
      within(settings).getByRole("tab", { name: "Editor" }),
    ).toBeInTheDocument();
  });

  it("loads Search and Source Control only when their tools are opened", async () => {
    useWorkbenchStore.setState({ sidebarOpen: true, sidebarView: "explorer" });
    render(createElement(Workbench));
    await settleLazyModules();
    expect(evaluated.has("SearchSurface")).toBe(false);
    expect(evaluated.has("SourceControlView")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Search" }));
    await settleLazyModules();
    expect(evaluated.has("SearchSurface")).toBe(true);
    expect(
      await screen.findByRole("searchbox", { name: "Search text" }),
    ).toBeInTheDocument();
    expect(evaluated.has("SourceControlView")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Source Control" }));
    await settleLazyModules();
    expect(evaluated.has("SourceControlView")).toBe(true);
    expect(
      await screen.findByRole("button", { name: "Refresh Source Control" }),
    ).toBeInTheDocument();
  });

  it("loads the Agent workspace only when Agent mode is chosen", async () => {
    render(createElement(Workbench));
    await settleLazyModules();
    expect(evaluated.has("AgentWorkbenchBody")).toBe(false);

    fireEvent.click(
      within(screen.getByRole("radiogroup", { name: "Window mode" })).getByRole(
        "radio",
        { name: "Agent" },
      ),
    );
    await settleLazyModules();

    expect(evaluated.has("AgentWorkbenchBody")).toBe(true);
    expect(
      await screen.findByRole("complementary", { name: "Projects and chats" }),
    ).toBeInTheDocument();
  });

  it("loads the terminal only when opened and scopes it to the pinned Agent chat", async () => {
    const chat = (id: string, position: number) => ({
      id,
      kind: "chat" as const,
      title: id,
      position,
      pinned: false,
      dirty: false,
    });
    useWorkbenchStore.setState({
      phase: "ready",
      project: { id: "project-a", name: "A", roots: [] },
      nativeTransitionEpoch: 7,
      tabs: [chat("chat:first", 0), chat("chat:pinned", 1)],
      activeTabId: null,
    });
    pinAgentChatOwner("chat:pinned");
    render(createElement(Workbench));
    await settleLazyModules();
    expect(evaluated.has("TerminalDockShell")).toBe(false);

    fireEvent.click(
      await screen.findByRole("button", { name: "Toggle terminal" }),
    );
    await settleLazyModules();

    expect(evaluated.has("TerminalDockShell")).toBe(true);
    await vi.waitFor(() =>
      expect(native.argsOf("terminal_create")).toHaveLength(1),
    );
    const [create] = native.argsOf("terminal_create") as Array<{
      request: { scope: unknown };
    }>;
    // Neither the first chat nor no chat: the pinned Agent chat owns it.
    expect(create.request.scope).toEqual({
      projectId: "project-a",
      projectGeneration: "7",
      chatId: "chat:pinned",
    });
  });
});

/** The framed SHA-256 Rust records for a saved edit's before/after pair. */
async function pairDigest(oldText: string, newText: string) {
  const prefix = utf8Bytes("sage-file-diff-v1\0");
  const old = utf8Bytes(oldText);
  const next = utf8Bytes(newText);
  const bytes = new Uint8Array(prefix.length + 16 + old.length + next.length);
  const lengths = new DataView(bytes.buffer);
  bytes.set(prefix);
  lengths.setBigUint64(prefix.length, BigInt(old.length));
  bytes.set(old, prefix.length + 8);
  lengths.setBigUint64(prefix.length + 8 + old.length, BigInt(next.length));
  bytes.set(next, prefix.length + 16 + old.length);
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(digest), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
}

describe("Surface registry", () => {
  it("opens a saved-edit Diff read-only with line comments, and editable without them", async () => {
    const contentDigest = await pairDigest("old\n", "new\n");
    const ref = parseAgentDiffRef({ ...snapshotRef, contentDigest })!;
    const base = snapshotPage();
    const [turn] = base.turns;
    const [item] = turn.items as unknown as Array<{
      payload: { changes: Array<Record<string, unknown>> };
    }>;
    const page = {
      ...base,
      turns: [
        {
          ...turn,
          items: [
            {
              ...item,
              contentDigest,
              payload: {
                ...item.payload,
                changes: [{ ...item.payload.changes[0], contentDigest }],
              },
            },
          ],
        },
      ],
    } as unknown as AcpChatPage;
    const scope = {
      projectId: page.projectId,
      chatId: page.chatId,
      projectGeneration: "1" as ProjectGeneration,
    };
    useWorkbenchStore.setState({
      project: {
        id: page.projectId,
        name: "Project",
        roots: [
          {
            id: "root-a",
            name: "Root",
            ordinal: 0,
            availability: "available",
            message: null,
          },
        ],
      },
      projectGeneration: 1,
      flushActiveEditor: vi.fn(async () => undefined),
      tabs: [
        {
          id: page.chatId,
          kind: "chat",
          title: "Chat",
          position: 0,
          pinned: true,
          dirty: false,
        },
      ],
      activeTabId: page.chatId,
      chatOwnershipEpoch: 1,
      chatUiById: {
        [page.chatId]: {
          composerText: "",
          attachedContext: [],
          sending: false,
          error: null,
          errorKind: null,
          requestGeneration: 0,
        },
      },
    });
    const projection = acpProjectionStoreFor(page.chatId);
    projection.getState().activateScope(scope);
    projection.getState().applyAuthoritativePage(scope, page);
    native.handle("get_acp_file_snapshot", ({ request }) => ({
      ...(request as Record<string, unknown>),
      projectionRevision: (request as { expectedProjectionRevision: string })
        .expectedProjectionRevision,
      oldText: "old\n",
      newText: "new\n",
      oldBytes: 4,
      newBytes: 4,
    }));
    await openAgentArtifact({
      owner: ref,
      target: "diff",
      resource: { rootId: ref.rootId, relativePath: ref.relativePath },
      diffRef: ref,
    });
    pinAgentChatOwner(page.chatId);
    const diffTab = useWorkbenchStore
      .getState()
      .tabs.find((tab) => tab.kind === "diff")!;
    registerWorkbenchSurfaces();

    const readOnly = render(
      createElement(
        "div",
        null,
        renderFileOrDiffCanvas(diffTab, { readOnly: true }),
      ),
    );
    await settleLazyModules();
    expect(
      await readOnly.findByRole("table", { name: "Unified file diff" }),
    ).toBeVisible();
    expect(
      readOnly.getByRole("button", { name: "Comment on old line 1" }),
    ).toBeInTheDocument();
    readOnly.unmount();

    const editable = render(
      createElement("div", null, renderFileOrDiffCanvas(diffTab)),
    );
    await settleLazyModules();
    expect(
      await editable.findByRole("table", { name: "Unified file diff" }),
    ).toBeVisible();
    expect(
      editable.queryAllByRole("button", { name: /Comment on/ }),
    ).toHaveLength(0);
    expect(native.argsOf("get_acp_file_snapshot")).not.toHaveLength(0);
  });
});
