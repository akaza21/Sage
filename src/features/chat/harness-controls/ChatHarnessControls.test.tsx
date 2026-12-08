import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { readFile } from "node:fs/promises";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { preloadSearchablePicker } from "../../../ui/searchablePickerLoad";

import {
  cachedHarnessModels,
  harnessModelIdentity,
  resetHarnessModelCache,
} from "../../harness/state/harnessModelCache";
import { useChatEffortDraft } from "../state/chatEffortDraft";
import { useChatAccessStore } from "../state/sessionAccessActions";
import { useSessionAccessModeStore } from "../../../shared/state/sessionAccessModeStore";
import { useWorkbenchStore } from "../../../app/store";
import { decodeSessionConfig } from "../../../domain/acp/acpSessionConfig";
import { DEFAULT_SESSION_ACCESS_MODE } from "../../../domain/sessionAccessMode";
import {
  getWorkbenchPorts,
  resetWorkbenchPortsForTests,
} from "../../../ports/workbenchRuntime";
import { acpHarnessDesktop } from "../../../services/acpHarnessDesktop";
import { desktop } from "../../../services/desktop";
import { ChatHarnessControls } from "./ChatHarnessControls";
import { harness as makeHarness } from "../../../test/__tests__/factories";

beforeAll(async () => {
  await preloadSearchablePicker();
  await import("../commands/ComposerSectionMenu");
  const { unmount } = renderControls({
    addActions: { onAttachFiles: vi.fn() },
  });
  fireEvent.click(screen.getByRole("button", { name: "Composer options" }));
  await screen.findByRole("menu", { name: "Composer options menu" });
  unmount();
});
const chatAccess = vi.hoisted(() => ({
  get: vi.fn(() => Promise.resolve(null)),
  set: vi.fn(),
  prepare: vi.fn(),
  grant: vi.fn(),
}));
vi.mock("../../../ports/chatAccessChanges", () => ({
  chatAccessChanges: () => chatAccess,
}));

const noop = () => Promise.resolve();
// The toolbar's compaction stylesheet decides which controls are laid out.
const toolbarStyle = document.createElement("style");
const initialWorkbenchState = useWorkbenchStore.getState();
const nativeAccessModes = [
  {
    id: "readOnly" as const,
    label: "Read-only",
    description: "Read workspace files; no writes or network.",
    fallback: true,
  },
  {
    id: "workspaceWrite" as const,
    label: "Workspace edits",
    description:
      "Edits and commands run without asking inside the workspace and temp folders; no network access.",
  },
];

function renderControls(overrides: Record<string, unknown> = {}) {
  const renderWith = (props: Record<string, unknown>) => (
    <ChatHarnessControls
      availableBinding
      canPrompt
      modelLabelScope="project/chat/session-1"
      sessionHarnessId="access-test"
      sessionModelId={null}
      selectedHarnessId="access-test"
      selectedModelId={null}
      projectName={null}
      turnBusy={false}
      sessionConfig={null}
      modePending={false}
      modeError={null}
      focused={false}
      onSetSessionMode={noop}
      onSetSessionConfigOption={noop}
      onSelectHarness={noop}
      onSelectModel={() => {}}
      onModeRemoved={() => {}}
      {...props}
    />
  );
  const view = render(renderWith(overrides));
  return {
    ...view,
    rerenderControls: (props: Record<string, unknown>) =>
      view.rerender(renderWith(props)),
  };
}

beforeEach(async () => {
  toolbarStyle.textContent ||= await readFile(
    "src/styles/chat-container-controls.css",
    "utf8",
  );
  document.head.append(toolbarStyle);
  resetWorkbenchPortsForTests();
  useWorkbenchStore.setState({
    harnesses: [
      makeHarness({
        id: "access-test",
        name: "Native policy fixture",
        description: "",
        bindingId: "fixture",
        accessModes: nativeAccessModes,
      }),
    ],
  });
  await getWorkbenchPorts().settings.setSessionAccessModes({
    fixture: DEFAULT_SESSION_ACCESS_MODE,
  });
  useSessionAccessModeStore.setState({
    modes: { fixture: DEFAULT_SESSION_ACCESS_MODE },
    ready: true,
    error: null,
  });
  useChatAccessStore.setState({ modes: {}, error: null });
});

afterEach(() => {
  toolbarStyle.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  resetHarnessModelCache();
  useWorkbenchStore.setState(initialWorkbenchState, true);
});

it("keeps Harness and Access mutually exclusive without pointer events", async () => {
  renderControls();
  const access = screen.getByRole("button", { name: "Access options" });
  const harness = screen.getByRole("button", { name: "Harness and model" });
  fireEvent.click(access);
  fireEvent.click(harness);
  expect(screen.queryByRole("menu", { name: "Access mode" })).toBeNull();
  expect(
    await screen.findByRole("dialog", { name: "Harness and model" }),
  ).toBeInTheDocument();
  fireEvent.click(access);
  expect(
    screen.queryByRole("dialog", { name: "Harness and model" }),
  ).toBeNull();
  fireEvent.keyDown(await screen.findByRole("menu", { name: "Access mode" }), {
    key: "Escape",
  });
  expect(access).toHaveFocus();
});

// The thinking level shows on the unified button and is changed inline in its popover.
const modelButton = () =>
  screen.getByRole("button", { name: "Harness and model" });
const shownEffort = () =>
  modelButton().querySelector(".composer__model-effort")?.textContent ?? null;
async function findEffort(level: string) {
  await waitFor(() => expect(shownEffort()).toBe(level));
}
const effortRow = () =>
  screen.findByRole("radiogroup", { name: "Thinking effort" });
const noEffortRow = () =>
  screen.queryByRole("radiogroup", { name: "Thinking effort" });
const rowLevel = async () =>
  (await effortRow()).querySelector('[role="radio"][aria-checked="true"]')
    ?.textContent ?? null;
async function pickEffort(level: string) {
  const group = await effortRow();
  fireEvent.click(
    within(group).getByRole("radio", { name: new RegExp(`^${level}`) }),
  );
}

async function openModelPopover() {
  fireEvent.click(modelButton());
  const dialog = await screen.findByRole("dialog", {
    name: "Harness and model",
  });
  await waitFor(() =>
    expect(
      dialog.querySelector("[role=listbox], .composer-unified__effort"),
    ).not.toBeNull(),
  );
  return dialog;
}

it("waits for session confirmation before labeling the active model", () => {
  useWorkbenchStore.setState({
    selectedHarnessId: "access-test",
    models: [{ id: "gpt-5", name: "GPT-5" }],
  });
  renderControls({ selectedModelId: "gpt-5", sessionModelId: "gpt-5" });
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveTextContent(/^Native policy fixture$/);
});

it("does not offer Add for a project when there are no projects to choose", () => {
  useWorkbenchStore.setState({ projects: [] });
  renderControls({ projectName: "Alpha" });
  expect(
    screen.queryByRole("button", { name: "Composer options" }),
  ).toBeDisabled();
});

it("names a pending model by its ID when the catalog publishes no display name", () => {
  useWorkbenchStore.setState({
    selectedHarnessId: "access-test",
    models: [{ id: "custom-model", name: "", isDefault: true }],
  });
  renderControls({
    sessionHarnessId: null,
    selectedModelId: "custom-model",
    accessTarget: { bindingId: "fixture", draftChatId: "chat-draft" },
  });
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveTextContent(/^custom-model$/);
});

it("disables the add button when there are no composer actions", () => {
  renderControls();
  expect(
    screen.queryByRole("button", { name: "Composer options" }),
  ).toBeDisabled();
});

it("shows harness, unconfirmed model, effort availability and access before a first turn", async () => {
  useWorkbenchStore.setState({
    selectedHarnessId: "access-test",
    models: [
      { id: "claude-sonnet-4-5-20250929", name: "Claude Sonnet 4 5 20250929" },
    ],
  });
  const { rerenderControls } = renderControls({
    sessionHarnessId: null,
    selectedModelId: "claude-sonnet-4-5-20250929",
  });
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toBeVisible();
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveTextContent(/^Claude Sonnet 4\.5$/);
  expect(screen.getByRole("button", { name: "Access options" })).toBeVisible();
  expect(shownEffort()).toBeNull();
  await openModelPopover();
  expect(noEffortRow()).toBeNull();
  rerenderControls({
    sessionHarnessId: "access-test",
    sessionConfig: confirmedModelConfig(),
  });
  expect(shownEffort()).toBe("High");
  expect(
    within(await effortRow()).getByRole("radio", { name: "High" }),
  ).toBeEnabled();
});

it("holds a thinking level chosen before the first session for the listed model", async () => {
  useWorkbenchStore.setState({
    selectedHarnessId: "access-test",
    models: [
      {
        id: "default",
        name: "Default",
        isDefault: true,
        effortLevels: ["low", "high"],
      },
      { id: "haiku", name: "Haiku" },
    ],
  });
  const onSetSessionConfigOption = vi.fn(noop);
  const { rerenderControls } = renderControls({
    sessionHarnessId: null,
    selectedModelId: "default",
    accessTarget: { bindingId: "fixture", draftChatId: "chat-draft" },
    onSetSessionConfigOption,
  });
  await findEffort("Default");
  await openModelPopover();
  await pickEffort("High");
  await findEffort("High");
  expect(useChatEffortDraft.getState().draft).toEqual({
    chatId: "chat-draft",
    bindingId: "fixture",
    modelId: "default",
    effort: "high",
  });
  expect(onSetSessionConfigOption).not.toHaveBeenCalled();
  rerenderControls({
    sessionHarnessId: null,
    selectedModelId: "haiku",
    accessTarget: { bindingId: "fixture", draftChatId: "chat-draft" },
  });
  expect(shownEffort()).toBeNull();
  expect(noEffortRow()).toBeNull();
  useChatEffortDraft.setState({ draft: null });
});

const listedCodex = makeHarness({
  id: "codex",
  name: "Codex",
  description: "",
  accountModelDiscovery: true,
  version: "0.167.1",
});
const gptX = {
  id: "gpt-x",
  name: "GPT-X",
  isDefault: true,
  effortLevels: ["low", "xhigh"],
};

function renderListedCodexChat() {
  useWorkbenchStore.setState({
    harnesses: [...useWorkbenchStore.getState().harnesses, listedCodex],
    selectedHarnessId: "access-test",
    models: [{ id: "opus", name: "Opus 5" }],
  });
  return renderControls({
    sessionHarnessId: null,
    selectedHarnessId: "codex",
    selectedModelId: "gpt-x",
    accessTarget: { bindingId: "codex-app-server", draftChatId: "chat-draft" },
  });
}

it("lists a restored chat's harness models and thinking levels when the workbench selected another harness", async () => {
  vi.spyOn(desktop, "listHarnessModels").mockResolvedValue([gptX]);
  renderListedCodexChat();
  await findEffort("Default");
  await openModelPopover();
  expect(screen.getByRole("option", { name: /GPT-X/ })).toBeInTheDocument();
  expect(
    within(await effortRow()).getByRole("radio", { name: "Default" }),
  ).toBeEnabled();
  expect(
    within(await effortRow()).getByRole("radio", { name: "Extra" }),
  ).toBeEnabled();
  expect(
    within(await effortRow()).queryByRole("radio", { name: "Xhigh" }),
  ).toBeNull();
  expect(cachedHarnessModels(harnessModelIdentity(listedCodex))).toEqual([
    gptX,
  ]);
});

it("keeps models listed before an account change out and lists the new account's", async () => {
  let release: (models: (typeof gptX)[]) => void = () => undefined;
  const gptY = { ...gptX, id: "gpt-y", name: "GPT-Y" };
  vi.spyOn(desktop, "listHarnessModels")
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = resolve;
        }),
    )
    .mockResolvedValue([gptY]);
  const view = renderListedCodexChat();

  act(() => resetHarnessModelCache());
  await act(async () => release([gptX]));
  expect(cachedHarnessModels(harnessModelIdentity(listedCodex))).toEqual([
    gptY,
  ]);
  view.rerenderControls({
    sessionHarnessId: null,
    selectedHarnessId: "codex",
    selectedModelId: "gpt-y",
    accessTarget: { bindingId: "codex-app-server", draftChatId: "chat-draft" },
  });

  await findEffort("Default");
  await openModelPopover();
  expect(screen.getByRole("option", { name: /GPT-Y/ })).toBeInTheDocument();
  expect(screen.queryByRole("option", { name: /GPT-X/ })).toBeNull();
});

it("lists a restored chat's models for the account signed in from the composer once the workbench switches harness", async () => {
  // The signed-out build lists GPT-X; the signed-in account lists GPT-Y.
  const gptY = { ...gptX, id: "gpt-y", name: "GPT-Y" };
  let signedIn = false;
  const codexCatalog = () => (signedIn ? [gptY] : [gptX]);
  vi.spyOn(desktop, "listHarnessModels").mockImplementation((harnessId) =>
    Promise.resolve(
      harnessId === "codex" ? codexCatalog() : [{ id: "opus", name: "Opus 5" }],
    ),
  );
  vi.spyOn(acpHarnessDesktop, "startCodexAuth").mockImplementation(
    async (scope) => {
      signedIn = true;
      return { ...scope, phase: "signedIn", revision: "2" } as never;
    },
  );
  vi.spyOn(acpHarnessDesktop, "discoverCodex").mockImplementation(
    async (scope) =>
      ({
        ...scope,
        rootId: "root-a",
        runtimeEpoch: "1",
        account: signedIn ? "managedChatgpt" : "signedOut",
        models: codexCatalog(),
        defaultModelId: codexCatalog()[0].id,
      }) as never,
  );
  useWorkbenchStore.setState({
    projectGeneration: 0,
    nativeTransitionEpoch: 0,
    project: {
      id: "project-a",
      name: "A",
      roots: [
        {
          id: "root-a",
          name: "A",
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
  });
  const view = renderListedCodexChat();
  await findEffort("Default");

  await act(() => useWorkbenchStore.getState().selectHarness("codex"));
  await act(() =>
    useWorkbenchStore
      .getState()
      .signInHarnessWith(acpHarnessDesktop.startCodexAuth, "waiting"),
  );
  expect(useWorkbenchStore.getState().harnessDiscoveryPhase).toBe("ready");
  await act(() => useWorkbenchStore.getState().selectHarness("access-test"));
  view.rerenderControls({
    sessionHarnessId: null,
    selectedHarnessId: "codex",
    selectedModelId: "gpt-y",
    accessTarget: { bindingId: "codex-app-server", draftChatId: "chat-draft" },
  });

  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  expect(
    await screen.findByRole("option", { name: /GPT-Y/ }),
  ).toBeInTheDocument();
  expect(screen.queryByRole("option", { name: /GPT-X/ })).toBeNull();
});

it("asks a harness that listed nothing once more after its backoff", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  vi.spyOn(desktop, "listHarnessModels")
    .mockResolvedValueOnce([])
    .mockResolvedValue([gptX]);
  renderListedCodexChat();
  await act(async () => undefined);
  expect(shownEffort()).toBeNull();

  await act(async () => vi.advanceTimersByTime(60_000));

  await findEffort("Default");
  expect(modelButton()).toBeEnabled();
});

it("shows a held thinking level the model no longer lists as held, not as Default", async () => {
  useWorkbenchStore.setState({
    selectedHarnessId: "access-test",
    models: [
      {
        id: "default",
        name: "Default",
        isDefault: true,
        effortLevels: ["low"],
      },
    ],
  });
  useChatEffortDraft.setState({
    draft: {
      chatId: "chat-draft",
      bindingId: "fixture",
      modelId: "default",
      effort: "high",
    },
  });
  renderControls({
    sessionHarnessId: null,
    selectedModelId: "default",
    accessTarget: { bindingId: "fixture", draftChatId: "chat-draft" },
  });
  // The start refuses that level, so the composer must not show Default.
  await findEffort("High");
  await openModelPopover();
  expect(await rowLevel()).toBe("High");
  useChatEffortDraft.setState({ draft: null });
});

it("keeps advertised model groups and exact IDs when changing session models", async () => {
  const onSetSessionConfigOption = vi.fn();
  renderControls({
    onSetSessionConfigOption,
    sessionConfig: decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "model",
          name: "Model",
          category: "model",
          type: "select",
          currentValue: "claude-sonnet-4-5-20250929",
          options: [
            {
              group: "default",
              name: "Recommended by harness",
              options: [
                {
                  value: "claude-sonnet-4-5-20250929",
                  name: "Claude Sonnet 4 5 20250929",
                },
              ],
            },
            {
              group: "other",
              name: "Other choices",
              options: [{ value: "private-id", name: "Private model" }],
            },
          ],
        },
      ],
    }),
  });
  expect(
    screen.getByRole("button", { name: "Harness and model" }),
  ).toHaveTextContent("Claude Sonnet 4.5");
  fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
  const group = await screen.findByRole("group", { name: "Other choices" });
  fireEvent.click(within(group).getByRole("option", { name: "Private model" }));
  expect(onSetSessionConfigOption).toHaveBeenCalledExactlyOnceWith("model", {
    value: "private-id",
  });
});

it("takes a model pick mid-turn only where the harness reports it, noting it waits for the turn", async () => {
  const onSetSessionConfigOption = vi.fn().mockResolvedValue(undefined);
  const sessionConfig = decodeSessionConfig({
    sageAgentSessionId: "session-1",
    runtimeEpoch: "1",
    configRevision: "1",
    modes: null,
    configOptions: [
      {
        id: "model",
        name: "Model",
        category: "model",
        type: "select",
        currentValue: "model-a",
        options: [
          { value: "model-a", name: "Model A" },
          { value: "model-b", name: "Model B" },
        ],
      },
    ],
  });
  const props = { sessionConfig, onSetSessionConfigOption, turnBusy: true };
  const view = renderControls(props);
  const pill = () => screen.getByRole("button", { name: "Harness and model" });
  expect(pill()).toBeDisabled();

  view.rerenderControls({ ...props, modelChangeDuringTurn: true });
  expect(pill()).toBeEnabled();
  fireEvent.click(pill());
  fireEvent.click(await screen.findByRole("option", { name: "Model B" }));
  expect(onSetSessionConfigOption).toHaveBeenCalledExactlyOnceWith("model", {
    value: "model-b",
  });
  expect(pill()).toHaveTextContent("Model A");
  expect(screen.getByText("Applies after this turn")).toHaveAttribute(
    "role",
    "status",
  );

  view.rerenderControls({
    ...props,
    modelChangeDuringTurn: true,
    turnBusy: false,
  });
  expect(screen.queryByText("Applies after this turn")).toBeNull();
});

function confirmedModelConfig() {
  return decodeSessionConfig({
    sageAgentSessionId: "session-1",
    runtimeEpoch: "1",
    configRevision: "1",
    modes: null,
    configOptions: [
      {
        id: "model",
        name: "Model",
        type: "select",
        currentValue: "session-model",
        options: [{ value: "session-model", name: "Confirmed session model" }],
      },
      {
        id: "effort",
        name: "Effort",
        type: "select",
        currentValue: "high",
        options: [{ value: "high", name: "High" }],
      },
    ],
  });
}

it("keeps the send binding's access modes when switching between Access and Add", async () => {
  useWorkbenchStore.setState({
    harnesses: [
      ...useWorkbenchStore.getState().harnesses,
      makeHarness({
        id: "other",
        name: "Other",
        bindingId: "other-binding",
        accessModes: [
          {
            id: "ask",
            label: "Ask each time",
            description: "Review requests.",
            fallback: true,
          },
        ],
      }),
    ],
  });
  const onAttachFiles = vi.fn();
  renderControls({
    selectedHarnessId: "other",
    accessTarget: { bindingId: "fixture" },
    addActions: { onAttachFiles },
  });
  const access = screen.getByRole("button", { name: "Access options" });
  const add = screen.getByRole("button", { name: "Composer options" });
  fireEvent.click(access);
  expect(
    await screen.findByRole("menuitemradio", { name: "Workspace edits" }),
  ).toBeInTheDocument();
  expect(
    screen.queryByRole("menuitemradio", { name: "Ask each time" }),
  ).toBeNull();
  fireEvent.click(add);
  expect(screen.queryByRole("menu", { name: "Access mode" })).toBeNull();
  expect(screen.getAllByRole("menu")).toHaveLength(1);
  fireEvent.click(screen.getByRole("menuitem", { name: "Attach" }));
  expect(onAttachFiles).toHaveBeenCalledOnce();
  expect(add).toHaveFocus();
  fireEvent.click(add);
  fireEvent.click(access);
  expect(
    screen.queryByRole("menu", { name: "Composer options menu" }),
  ).toBeNull();
  const menu = await screen.findByRole("menu", { name: "Access mode" });
  expect(screen.getAllByRole("menu")).toHaveLength(1);
  expect(
    await screen.findByRole("menuitemradio", { name: "Workspace edits" }),
  ).toBeInTheDocument();
  fireEvent.keyDown(menu, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(access).toHaveFocus();
});

it("keeps Thinking effort selectable and displays switching notice when switching harness mid-chat", async () => {
  const baseHarness = useWorkbenchStore.getState().harnesses[0]!;
  useWorkbenchStore.setState({
    selectedHarnessId: "claude-switch",
    models: [
      {
        id: "opus-5.5",
        name: "Opus 5.5",
        isDefault: true,
        effortLevels: ["low", "medium", "high", "max"],
      },
    ],
    harnesses: [
      {
        ...baseHarness,
        transport: "acp",
        installState: "available",
        id: "agy-active",
        name: "Antigravity",
        bindingId: "antigravity-acp",
      },
      {
        ...baseHarness,
        transport: "acp",
        installState: "available",
        id: "claude-switch",
        name: "Claude Code",
        bindingId: "claude-code-sdk",
      },
    ],
  });
  renderControls({
    sessionHarnessId: "agy-active",
    sessionModelId: "gemini-4-neon",
    selectedHarnessId: "claude-switch",
    selectedModelId: "opus-5.5",
    accessTarget: {
      bindingId: "claude-code-sdk",
      draftChatId: "chat-existing",
    },
  });
  const dialog = await openModelPopover();
  expect(
    within(dialog).getByText(
      "Switching to Claude Code · carries prior context",
    ),
  ).toBeInTheDocument();
  const group = within(dialog).getByRole("radiogroup", {
    name: "Thinking effort",
  });
  expect(
    within(group).getByRole("radio", { name: "High" }),
  ).toBeInTheDocument();
  expect(within(group).getByRole("radio", { name: "Max" })).toBeInTheDocument();
  await pickEffort("Max");
  expect(within(group).getByRole("radio", { name: "Max" })).toHaveAttribute(
    "aria-checked",
    "true",
  );
});
