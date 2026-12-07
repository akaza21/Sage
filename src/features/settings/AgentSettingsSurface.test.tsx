import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useSessionAccessModeStore } from "../../app/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import { useUiAppearanceStore } from "../../app/uiAppearanceStore";
import { DEFAULT_UI_APPEARANCE } from "../../domain/uiAppearance";
import type { SessionAccessModes } from "../../domain/sessionAccessMode";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { AgentSettingsSurface } from "./AgentSettingsSurface";
import AgentArchivedSettings from "./AgentArchivedSettings";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import {
  pinAgentChatOwner,
  clearAgentChatOwner,
} from "../../app/agentChatOwner";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "../../app/acpProjectionRegistry";
import { page as chatPage } from "../chat/acp/acpProjection.fixture";
import { findWarning } from "../../test/notice";

const workbench = useWorkbenchStore.getState();
const access = useSessionAccessModeStore.getState();
const appearance = useUiAppearanceStore.getState();
beforeEach(() => {
  useAgentSettingsState.getState().open("Chats");
  useWorkbenchStore.setState({
    project: { id: "project-a", name: "A", roots: [] },
    projectTransitioning: false,
    selectedHarnessId: "adapter-a",
    harnessDiscoveryPhase: "ready",
    harnesses: [
      {
        id: "adapter-a",
        name: "Test harness",
        description: "Discovered adapter",
        source: "builtIn",
        transport: "acp",
        installState: "available",
        bindingId: "binding-a",
        accountModelDiscovery: false,
        accessModes: [
          {
            id: "readOnly",
            label: "Read only",
            description: "Read files",
            fallback: true,
          },
        ],
      },
    ],
    models: [{ id: "model-a", name: "Advertised model" }],
    selectedModelId: "model-a",
  });
  useSessionAccessModeStore.setState({ ready: true, modes: {}, error: null });
});

it("shows installation and sign-in evidence without treating an installed adapter as signed in", async () => {
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Harnesses" }));
  await screen.findByRole("button", { name: "Refresh discovery" });
  expect(screen.getByText("Test harness")).toBeVisible();
  expect(screen.getByText(/Sign-in status is not exposed/)).toBeVisible();
  expect(screen.queryByText("Signed in")).toBeNull();
});

it("states each harness's install state once and puts the sign-in command before its follow-up step", async () => {
  const harness = useWorkbenchStore.getState().harnesses[0];
  useWorkbenchStore.setState({
    harnesses: [
      {
        ...harness,
        id: "pi",
        name: "Pi",
        version: "0.9.0",
        signIn: { command: "pi", hint: "Then run /login." },
      },
      {
        ...harness,
        id: "missing",
        name: "Missing",
        installState: "notInstalled",
        signIn: { command: "missing login", hint: "Follow the prompts." },
      },
    ],
  });
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Harnesses" }));
  expect(
    await screen.findByText("Sign-in status is not exposed by this harness."),
  ).toBeVisible();
  expect(screen.getByText("v0.9.0")).toBeVisible();
  fireEvent.click(screen.getAllByRole("button", { name: "Configure" })[0]);
  expect(
    await screen.findByText(
      (_, node) =>
        node?.tagName === "P" &&
        node.textContent === "Run pi in a terminal. Then run /login.",
    ),
  ).toBeVisible();
  expect(screen.getByText("Not installed")).toBeVisible();
  expect(
    screen.getByText("Install it, then choose Refresh discovery."),
  ).toBeVisible();
  expect(screen.queryByText(/missing login/)).toBeNull();
});

it("shows a published update with the command that installs it", async () => {
  const harness = useWorkbenchStore.getState().harnesses[0];
  useWorkbenchStore.setState({
    harnesses: [
      {
        ...harness,
        id: "pi",
        name: "Pi",
        version: "0.74.2",
        update: {
          latestVersion: "0.75.0",
          command: "npm install -g @earendil-works/pi-coding-agent@latest",
        },
      },
      { ...harness, id: "current", name: "Current", version: "1.0.0" },
    ],
  });
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Harnesses" }));
  expect(await screen.findByText("Update 0.75.0")).toBeVisible();
  const piCard = screen
    .getByRole("heading", { level: 3, name: "Pi" })
    .closest("section") as HTMLElement;
  fireEvent.click(piCard.querySelector("button[aria-expanded]") as HTMLElement);
  const line = await screen.findByText(/Update available/);
  expect(line).toHaveTextContent(
    "Update available: 0.74.2 → 0.75.0. Run npm install -g @earendil-works/pi-coding-agent@latest in a terminal, then choose Refresh discovery.",
  );
  expect(screen.getAllByText(/Update available/)).toHaveLength(1);
});

it("restores an archived chat through the existing project-scoped action", async () => {
  const restoreChat = vi.fn(async () => true);
  useWorkbenchStore.setState({
    archivedChats: [{ id: "archived-a", title: "Archived work" }],
    restoreChat,
  });
  render(<AgentArchivedSettings page="Archived chats" />);
  fireEvent.click(
    await screen.findByRole("button", { name: "Unarchive Archived work" }),
  );
  await waitFor(() =>
    expect(restoreChat).toHaveBeenCalledWith("archived-a", "project-a"),
  );
  expect(await screen.findByText("Chat unarchived.")).toBeVisible();
});

it("uses persisted appearance settings and exposes AGY-parity Appearance controls", async () => {
  const setAppearance = vi.fn();
  useUiAppearanceStore.setState({
    ready: true,
    error: null,
    appearance: DEFAULT_UI_APPEARANCE,
    setAppearance,
  });
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Appearance" }));
  fireEvent.click(await screen.findByRole("radio", { name: "Light" }));
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    theme: "light",
  });
  fireEvent.change(
    screen.getByRole("combobox", { name: "Interface font size" }),
    { target: { value: "16" } },
  );
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    fontSize: 16,
  });
  fireEvent.change(
    screen.getByRole("combobox", { name: "Interface density" }),
    { target: { value: "compact" } },
  );
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    density: "compact",
  });
  fireEvent.click(screen.getByRole("radio", { name: "Verbose" }));
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    conversationSteps: "verbose",
  });
  fireEvent.click(screen.getByRole("radio", { name: "Strong" }));
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    contrast: "strong",
  });
  fireEvent.change(screen.getByRole("combobox", { name: "Font" }), {
    target: { value: "system" },
  });
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    fontFamily: "system",
  });

  // Lazy Dark Theme customizer: preset selection & hex validation.
  const preset = await screen.findByRole("combobox", { name: "Preset" });
  expect(
    screen.getByRole("heading", { level: 3, name: "Dark Theme" }),
  ).toBeVisible();
  fireEvent.change(preset, { target: { value: "nord" } });
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    darkTheme: {
      preset: "nord",
      background: "#2E3440",
      foreground: "#ECEFF4",
      accent: "#88C0D0",
    },
  });

  const bgHex = screen.getByRole("textbox", { name: "Background hex" });
  fireEvent.change(bgHex, { target: { value: "#123" } });
  fireEvent.keyDown(bgHex, { key: "Enter" });
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    darkTheme: {
      ...DEFAULT_UI_APPEARANCE.darkTheme,
      preset: "custom",
      background: "#112233",
    },
  });
  fireEvent.change(bgHex, { target: { value: "zzzz" } });
  expect(bgHex).toHaveAttribute("aria-invalid", "true");
  fireEvent.blur(bgHex);
  expect(bgHex).toHaveValue("#070708");

  // Advanced Settings: conversation width, context indicator, reduce motion.
  fireEvent.click(screen.getByText("Advanced Settings"));
  fireEvent.click(screen.getByRole("radio", { name: "Wide" }));
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    conversationWidth: "wide",
  });
  fireEvent.click(
    screen.getByRole("switch", { name: "Context and quota indicator" }),
  );
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    showContextUsage: false,
  });
  fireEvent.click(screen.getByRole("switch", { name: "Reduce motion" }));
  expect(setAppearance).toHaveBeenCalledWith({
    ...DEFAULT_UI_APPEARANCE,
    reducedMotion: true,
  });
  expect(screen.queryByRole("switch", { name: "Code folding" })).toBeNull();
});

afterEach(() => {
  useAgentSettingsState.getState().close();
  useWorkbenchStore.setState(workbench, true);
  useSessionAccessModeStore.setState(access, true);
  useUiAppearanceStore.setState(appearance, true);
  vi.restoreAllMocks();
  clearAgentChatOwner();
  clearAcpProjectionRegistry();
});

it("shows protocol diagnostics under the originating harness in Settings", async () => {
  const page = chatPage("completed");
  page.projectId = "project-a" as never;
  page.sessions[0].bindingId = "binding-a" as never;
  page.sessionNotices = [
    {
      level: "warning",
      diagnostic: true,
      text: "Unknown configuration key",
      source: "fixture",
    },
    {
      level: "warning",
      diagnostic: false,
      text: "Approval needs attention in Chat",
      source: "fixture",
    },
    {
      level: "error",
      diagnostic: true,
      text: "Session blocked",
      source: "fixture",
    },
  ];
  acpProjectionStoreFor(page.chatId).setState({
    page,
    scope: {
      projectId: page.projectId,
      projectGeneration: String(
        useWorkbenchStore.getState().projectGeneration,
      ) as never,
      chatId: page.chatId,
    },
  });
  pinAgentChatOwner(page.chatId);
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Harnesses" }));
  expect(
    await screen.findByRole("region", { name: "Test harness diagnostics" }),
  ).toHaveTextContent("Unknown configuration key");
  expect(screen.queryByText("Session blocked")).toBeNull();
  expect(screen.queryByText("Approval needs attention in Chat")).toBeNull();
  act(() => useWorkbenchStore.setState({ projectTransitioning: true }));
  expect(screen.queryByText("Unknown configuration key")).toBeNull();
  act(() =>
    useWorkbenchStore.setState({
      projectTransitioning: false,
      projectGeneration: useWorkbenchStore.getState().projectGeneration + 1,
    }),
  );
  expect(screen.queryByText("Unknown configuration key")).toBeNull();
});

it("labels transient harness/model selection honestly and exposes only real access defaults", () => {
  const selectHarness = vi.fn(async () => undefined);
  const selectModel = vi.fn();
  const setMode = vi.fn();
  useWorkbenchStore.setState({ selectHarness, selectModel });
  useSessionAccessModeStore.setState({ setMode });
  render(<AgentSettingsSurface />);
  fireEvent.change(screen.getByRole("combobox", { name: "Current harness" }), {
    target: { value: "adapter-a" },
  });
  expect(selectHarness).toHaveBeenCalledWith("adapter-a");
  fireEvent.change(screen.getByRole("combobox", { name: "Current model" }), {
    target: { value: "model-a" },
  });
  expect(selectModel).toHaveBeenCalledWith("model-a");
  fireEvent.change(screen.getByRole("combobox", { name: "Default access" }), {
    target: { value: "readOnly" },
  });
  expect(setMode).toHaveBeenCalledWith("binding-a", "readOnly");
  expect(
    screen.queryByRole("combobox", { name: /Default (harness|model|effort)/ }),
  ).toBeNull();
  expect(screen.getByText(/not a saved app-wide default/)).toBeVisible();
  expect(screen.queryByRole("option", { name: "High" })).toBeNull();
});

it("lists all ten unified searchable settings sections with no mode-exit link", () => {
  render(<AgentSettingsSurface />);
  const nav = screen.getByRole("navigation", {
    name: "Settings sections",
  });
  expect(
    Array.from(nav.querySelectorAll("button"), (button) => button.textContent),
  ).toEqual([
    "Appearance",
    "Editor",
    "Keyboard Shortcuts",
    "Harnesses",
    "Chats",
    "Voice",
    "Browser",
    "Passwords",
    "Resources",
    "Data",
  ]);
  expect(screen.getByRole("heading", { name: "Chats" })).toBeVisible();
  expect(
    screen.getByText(
      "Default harness, permissions, titles, and notifications.",
    ),
  ).toBeVisible();
  expect(screen.queryByRole("button", { name: "Editor settings" })).toBeNull();
});

it("opens the saved passwords page", async () => {
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Passwords" }));
  expect(useAgentSettingsState.getState().page).toBe("Passwords");
  expect(
    await screen.findByText(
      "Saved passwords are available in the Sage desktop app.",
    ),
  ).toBeVisible();
  expect(
    screen.getByText(
      "Passwords you've saved for websites. Each use requires your confirmation.",
    ),
  ).toBeVisible();
});

it("closes from its close button and Escape, and Ctrl+, keeps its section", () => {
  render(<AgentSettingsSurface />);
  expect(screen.getByRole("dialog", { name: "Settings" })).toHaveAttribute(
    "aria-modal",
    "true",
  );
  fireEvent.click(screen.getByRole("button", { name: "Close settings" }));
  expect(useAgentSettingsState.getState().page).toBeNull();
  useAgentSettingsState.getState().open("Chats");
  fireEvent.keyDown(screen.getByRole("button", { name: "Chats" }), {
    key: "Escape",
  });
  expect(useAgentSettingsState.getState().page).toBeNull();
  act(() => useAgentSettingsState.getState().open("Chats"));
  fireEvent.pointerDown(screen.getByRole("heading", { name: "Chats" }));
  expect(useAgentSettingsState.getState().page).toBe("Chats");
  fireEvent.pointerDown(screen.getByRole("dialog", { name: "Settings" }));
  expect(useAgentSettingsState.getState().page).toBeNull();
  useAgentSettingsState.getState().open("Browser", "tab-a");
  useAgentSettingsState.getState().open();
  expect(useAgentSettingsState.getState()).toMatchObject({
    page: "Browser",
    browserTabId: "tab-a",
  });
});

it("focuses the open section, then returns focus to what opened it when Escape closes it (B-16)", () => {
  const opener = document.createElement("button");
  document.body.append(opener);
  useAgentSettingsState.getState().close();
  opener.focus();
  // Only the open call sees the opener: focus can move before Settings mounts.
  useAgentSettingsState.getState().open("Chats");
  opener.blur();
  try {
    const { rerender } = render(<AgentSettingsSurface />);
    expect(screen.getByRole("button", { name: "Chats" })).toHaveFocus();
    fireEvent.keyDown(screen.getByRole("button", { name: "Chats" }), {
      key: "Escape",
    });
    // The workbench unmounts Settings once no page is open.
    rerender(<></>);
    expect(opener).toHaveFocus();
  } finally {
    opener.remove();
  }
});

it("moves between sections with the arrow keys, wrapping at either end", () => {
  render(<AgentSettingsSurface />);
  const appearance = screen.getByRole("button", { name: "Appearance" });
  appearance.focus();
  fireEvent.keyDown(appearance, { key: "ArrowDown" });
  expect(screen.getByRole("button", { name: "Editor" })).toHaveFocus();
  fireEvent.keyDown(screen.getByRole("button", { name: "Editor" }), {
    key: "ArrowUp",
  });
  expect(appearance).toHaveFocus();
  fireEvent.keyDown(appearance, { key: "ArrowUp" });
  expect(screen.getByRole("button", { name: "Data" })).toHaveFocus();
  fireEvent.keyDown(screen.getByRole("button", { name: "Data" }), {
    key: "ArrowDown",
  });
  expect(appearance).toHaveFocus();
  fireEvent.keyDown(appearance, { key: "End" });
  expect(screen.getByRole("button", { name: "Data" })).toHaveFocus();
  fireEvent.keyDown(screen.getByRole("button", { name: "Data" }), {
    key: "Home",
  });
  expect(appearance).toHaveFocus();
  expect(
    fireEvent.keyDown(appearance, { key: "ArrowDown", altKey: true }),
  ).toBe(true);
  expect(appearance).toHaveFocus();
});

it("restores the real per-harness access default from its persistence boundary after renderer state is discarded", async () => {
  let stored: SessionAccessModes = {};
  const settings = getWorkbenchPorts().settings;
  vi.spyOn(settings, "getSessionAccessModes").mockImplementation(
    async () => stored,
  );
  vi.spyOn(settings, "setSessionAccessModes").mockImplementation(
    async (modes) => {
      stored = modes;
      return modes;
    },
  );
  useWorkbenchStore.setState((state) => ({
    harnesses: [
      {
        ...state.harnesses[0],
        accessModes: [
          {
            id: "readOnly",
            label: "Read only",
            description: "Read",
            fallback: true,
          },
          {
            id: "workspaceWrite",
            label: "Workspace edits",
            description: "Write workspace files",
          },
        ],
      },
    ],
  }));
  await useSessionAccessModeStore.getState().restore();
  const first = render(<AgentSettingsSurface />);
  fireEvent.change(screen.getByRole("combobox", { name: "Default access" }), {
    target: { value: "workspaceWrite" },
  });
  await useSessionAccessModeStore.getState().settle();
  first.unmount();
  useSessionAccessModeStore.setState({ ready: false, modes: {} });
  await useSessionAccessModeStore.getState().restore();
  render(<AgentSettingsSurface />);
  expect(screen.getByRole("combobox", { name: "Default access" })).toHaveValue(
    "workspaceWrite",
  );
  expect(stored).toEqual({ "binding-a": "workspaceWrite" });
});

it("keeps failed restores visible and sends foreign project identity to unarchive", async () => {
  const restoreChat = vi.fn(async () => false);
  useWorkbenchStore.setState({
    restoreChat,
    error: "Native restore refused",
    projects: [
      {
        id: "foreign",
        name: "Other project",
        rootCount: 0,
        lastOpenedAt: 0,
        railArchived: [{ id: "chat-other", title: "Other archived chat" }],
      },
    ],
  });
  render(<AgentArchivedSettings page="Archived chats" />);
  fireEvent.change(
    screen.getByRole("combobox", { name: "Archived chats project" }),
    { target: { value: "foreign" } },
  );
  fireEvent.click(
    screen.getByRole("button", { name: "Unarchive Other archived chat" }),
  );
  const refusal = await findWarning();
  expect(refusal).toHaveTextContent("Native restore refused");
  // The refusal sits on the row of the chat that could not be restored.
  expect(refusal.closest(".agent-settings__row")).toHaveTextContent(
    "Other archived chat",
  );
  expect(restoreChat).toHaveBeenCalledWith("chat-other", "foreign");
  expect(
    screen.getByRole("button", { name: "Unarchive Other archived chat" }),
  ).toBeEnabled();
  expect(screen.queryByText("Chat unarchived.")).toBeNull();
});

it("paginates archived chats without mounting more than fifty rows", () => {
  useWorkbenchStore.setState({
    archivedChats: Array.from({ length: 51 }, (_, index) => ({
      id: `archived-${index}`,
      title: `Archived ${index}`,
    })),
  });
  render(<AgentArchivedSettings page="Archived chats" />);
  expect(screen.getAllByRole("button", { name: /^Unarchive / })).toHaveLength(
    50,
  );
  expect(
    screen.queryByRole("button", { name: "Unarchive Archived 50" }),
  ).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Next chats" }));
  expect(screen.getAllByRole("button", { name: /^Unarchive / })).toHaveLength(
    1,
  );
  expect(
    screen.getByRole("button", { name: "Unarchive Archived 50" }),
  ).toBeVisible();
});

it("never substitutes a permissive mode when the selected harness advertises no access modes", () => {
  const harness = useWorkbenchStore.getState().harnesses[0];
  useWorkbenchStore.setState({ harnesses: [{ ...harness, accessModes: [] }] });
  render(<AgentSettingsSurface />);
  expect(
    screen.getByRole("combobox", { name: "Default access" }),
  ).toBeDisabled();
  expect(screen.queryByRole("option", { name: "Workspace edits" })).toBeNull();
});

it("does not apply an obsolete discovery result after leaving and reopening Harnesses", async () => {
  const oldInventory = useWorkbenchStore.getState().harnesses;
  const newerInventory = [{ ...oldInventory[0], name: "New discovery" }];
  let finishOld!: (value: typeof oldInventory) => void;
  vi.spyOn(getWorkbenchPorts().agent, "refreshHarnesses")
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishOld = resolve;
        }),
    )
    .mockResolvedValueOnce(newerInventory);
  const apply = vi.fn(async (harnesses: typeof oldInventory) => {
    useWorkbenchStore.setState({ harnesses });
  });
  useWorkbenchStore.setState({ applyHarnessDiscovery: apply });
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Harnesses" }));
  fireEvent.click(screen.getByRole("button", { name: "Refresh discovery" }));
  fireEvent.click(screen.getByRole("button", { name: "Chats" }));
  fireEvent.click(screen.getByRole("button", { name: "Harnesses" }));
  fireEvent.click(screen.getByRole("button", { name: "Refresh discovery" }));
  await waitFor(() => expect(apply).toHaveBeenCalledWith(newerInventory));
  const { act } = await import("@testing-library/react");
  await act(async () => {
    finishOld(oldInventory);
  });
  expect(apply).toHaveBeenCalledOnce();
});

it("keeps native discovery updates that supersede a pending refresh", async () => {
  const oldInventory = useWorkbenchStore.getState().harnesses;
  const nativeInventory = [{ ...oldInventory[0], name: "Native discovery" }];
  let finishRefresh!: (value: typeof oldInventory) => void;
  vi.spyOn(
    getWorkbenchPorts().agent,
    "refreshHarnesses",
  ).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finishRefresh = resolve;
      }),
  );
  const apply = vi.fn(async () => undefined);
  useWorkbenchStore.setState({ applyHarnessDiscovery: apply });
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Harnesses" }));
  fireEvent.click(screen.getByRole("button", { name: "Refresh discovery" }));
  const { act } = await import("@testing-library/react");
  await act(async () => {
    useWorkbenchStore.setState({ harnesses: nativeInventory });
    finishRefresh(oldInventory);
  });
  expect(apply).not.toHaveBeenCalled();
  expect(screen.getByText("Native discovery")).toBeVisible();
  expect(
    screen.getByRole("button", { name: "Refresh discovery" }),
  ).toBeEnabled();
});

it("records a discovery refresh that finishes while the window is minimized", async () => {
  const oldInventory = useWorkbenchStore.getState().harnesses;
  const freshInventory = [{ ...oldInventory[0], name: "Fresh discovery" }];
  let finishRefresh!: (value: typeof oldInventory) => void;
  vi.spyOn(
    getWorkbenchPorts().agent,
    "refreshHarnesses",
  ).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finishRefresh = resolve;
      }),
  );
  useWorkbenchStore.setState({
    applyHarnessDiscovery: async (harnesses) => {
      useWorkbenchStore.setState({ harnesses });
    },
  });
  let visibility: DocumentVisibilityState = "visible";
  vi.spyOn(document, "visibilityState", "get").mockImplementation(
    () => visibility,
  );
  const setVisibility = (next: DocumentVisibilityState) => {
    visibility = next;
    document.dispatchEvent(new Event("visibilitychange"));
  };
  const { act } = await import("@testing-library/react");
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Harnesses" }));
  fireEvent.click(screen.getByRole("button", { name: "Refresh discovery" }));
  expect(
    screen.getByRole("button", { name: "Checking harnesses..." }),
  ).toBeDisabled();
  await act(async () => setVisibility("hidden"));
  await act(async () => finishRefresh(freshInventory));
  await act(async () => setVisibility("visible"));
  expect(screen.getByText("Fresh discovery")).toBeVisible();
  expect(
    screen.getByRole("button", { name: "Refresh discovery" }),
  ).toBeEnabled();
});

it("allows Escape from a checkbox but keeps text-entry edits open", () => {
  render(<AgentSettingsSurface />);
  const page = screen.getByRole("heading", { name: "Chats" }).parentElement!;
  const text = document.createElement("input");
  text.type = "text";
  page.append(text);
  text.focus();
  fireEvent.keyDown(text, { key: "Escape" });
  expect(useAgentSettingsState.getState().page).toBe("Chats");
  const checkbox = document.createElement("input");
  checkbox.type = "checkbox";
  page.append(checkbox);
  checkbox.focus();
  fireEvent.keyDown(checkbox, { key: "Escape" });
  expect(useAgentSettingsState.getState().page).toBeNull();
});

it("collapses an expanded Harness Configure drawer on first Escape before closing Settings on second Escape", async () => {
  render(<AgentSettingsSurface />);
  fireEvent.click(screen.getByRole("button", { name: "Harnesses" }));
  const configure = await screen.findByRole("button", { name: "Configure" });
  expect(configure).toHaveAttribute("aria-expanded", "false");

  fireEvent.click(configure);
  expect(configure).toHaveAttribute("aria-expanded", "true");
  await screen.findByLabelText("Binary path override");

  // First Escape from the Configure button collapses only the drawer.
  configure.focus();
  fireEvent.keyDown(configure, { key: "Escape" });
  expect(configure).toHaveAttribute("aria-expanded", "false");
  expect(useAgentSettingsState.getState().page).toBe("Harnesses");
  expect(screen.queryByLabelText("Binary path override")).toBeNull();

  // Reopen, focus a button inside the drawer, and verify nested Escape works there too.
  fireEvent.click(configure);
  await screen.findByLabelText("Binary path override");
  const verify = screen.getByRole("button", { name: "Verify" });
  verify.focus();
  fireEvent.keyDown(verify, { key: "Escape" });
  expect(configure).toHaveAttribute("aria-expanded", "false");
  expect(useAgentSettingsState.getState().page).toBe("Harnesses");
  expect(configure).toHaveFocus();

  // Second Escape with no open drawer closes the Settings modal.
  fireEvent.keyDown(configure, { key: "Escape" });
  expect(useAgentSettingsState.getState().page).toBeNull();
});
