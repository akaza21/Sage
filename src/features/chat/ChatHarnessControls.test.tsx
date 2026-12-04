import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { readFile } from "node:fs/promises";
import {
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import { preloadSearchablePicker } from "../../ui/searchablePickerLoad";

import {
  cachedHarnessModels,
  harnessModelIdentity,
  rememberHarnessModels,
  resetHarnessModelCache,
} from "../../app/harnessModelCache";
import { useChatEffortDraft } from "../../app/chatEffortDraft";
import { useChatAccessStore } from "../../app/sessionAccessActions";
import { useSessionAccessModeStore } from "../../app/sessionAccessModeStore";
import { useWorkbenchStore } from "../../app/store";
import { decodeSessionConfig } from "../../domain/acpSessionConfig";
import { DEFAULT_SESSION_ACCESS_MODE } from "../../domain/sessionAccessMode";
import {
  getWorkbenchPorts,
  resetWorkbenchPortsForTests,
} from "../../ports/workbenchRuntime";
import { PickerOption } from "../../ui/PickerOption";
import { acpHarnessDesktop } from "../../services/acpHarnessDesktop";
import { desktop } from "../../services/desktop";
import { ChatHarnessControls } from "./ChatHarnessControls";

beforeAll(() => preloadSearchablePicker());
const chatAccess = vi.hoisted(() => ({
  get: vi.fn(() => Promise.resolve(null)),
  set: vi.fn(),
  prepare: vi.fn(),
  grant: vi.fn(),
}));
vi.mock("../../ports/chatAccessChanges", () => ({
  chatAccessChanges: () => chatAccess,
}));
const liveSession = decodeSessionConfig({
  sageAgentSessionId: "session-1",
  runtimeEpoch: "1",
  configRevision: "1",
  modes: null,
  configOptions: [],
});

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
  vi.restoreAllMocks();
  toolbarStyle.textContent ||= await readFile(
    "src/styles/chat-container-controls.css",
    "utf8",
  );
  document.head.append(toolbarStyle);
  resetWorkbenchPortsForTests();
  useWorkbenchStore.setState({
    harnesses: [
      {
        id: "access-test",
        name: "Native policy fixture",
        description: "",
        installState: "available",
        source: "builtIn",
        transport: "acp",
        bindingId: "fixture",
        accountModelDiscovery: false,
        accessModes: nativeAccessModes,
      },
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
  cleanup();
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

async function openOptions() {
  const options = screen.queryByRole("button", { name: "Composer options" });
  if (options && !options.hasAttribute("disabled")) {
    fireEvent.click(options);
    await screen.findByRole("menu", { name: "Composer options menu" });
  }
}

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

const listedCodex = {
  id: "codex",
  name: "Codex",
  description: "",
  installState: "available" as const,
  source: "builtIn" as const,
  accountModelDiscovery: true,
  transport: "acp" as const,
  bindingId: "codex-app-server",
  version: "0.167.1",
};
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
  act(() => useWorkbenchStore.getState().requestHarnessSignIn());
  await act(() => useWorkbenchStore.getState().confirmHarnessSignIn());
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

describe("last confirmed model label", () => {
  it("returns focus to the composer when the last open options action disappears", async () => {
    const composer = document.createElement("textarea");
    document.body.append(composer);
    try {
      const config = confirmedModelConfig()!;
      config.configOptions = [];
      config.modes = {
        currentModeId: "default",
        availableModes: [
          { id: "default", name: "Default" },
          { id: "plan", name: "Plan" },
        ],
      };
      const props = {
        sessionConfig: config,
        focused: true,
        onModeRemoved: () => composer.focus(),
      };
      const view = renderControls(props);
      fireEvent.click(screen.getByRole("button", { name: "Composer options" }));
      const plan = await screen.findByRole("menuitemradio", {
        name: "Plan mode",
      });
      plan.focus();
      view.rerenderControls({
        ...props,
        sessionConfig: {
          ...config,
          removed: true,
          configOptions: [],
          modes: null,
        },
      });
      expect(screen.queryByRole("menu")).toBeNull();
      expect(
        screen.queryByRole("button", { name: "Composer options" }),
      ).toBeDisabled();
      expect(composer).toHaveFocus();
    } finally {
      composer.remove();
    }
  });
  it.each([1, 2])(
    "keeps advertised effort editable after a completed turn with %i models and late catalog loading",
    async (count) => {
      const config = confirmedModelConfig()!;
      const model = config.configOptions[0];
      if (model.type !== "select") throw new Error("Expected model choices");
      model.options = Array.from({ length: count }, (_, index) => ({
        value: index ? "other" : "session-model",
        name: index ? "Other model" : "Confirmed session model",
      }));
      const props = { sessionConfig: config, canPrompt: false };
      const view = renderControls({ ...props, turnBusy: true });
      expect(shownEffort()).toBe("High");
      expect(modelButton()).toBeDisabled();
      act(() =>
        useWorkbenchStore.setState({
          models: Array.from({ length: count }, (_, index) => ({
            id: index ? "other" : "session-model",
            name: "Catalog model",
          })),
        }),
      );
      view.rerenderControls({ ...props, turnBusy: false });
      const dialog = await openModelPopover();
      expect(
        within(await effortRow()).getByRole("radio", { name: "High" }),
      ).toBeEnabled();
      fireEvent.keyDown(dialog, { key: "Escape" });
      expect(modelButton()).toHaveFocus();
    },
  );
  it("shows Pi's wire-confirmed model and effort after interrupt without inventing a reset default", async () => {
    const onSetSessionConfigOption = vi.fn();
    const view = renderControls({ onSetSessionConfigOption });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent(/^Native policy fixture$/);
    expect(shownEffort()).toBeNull();
    const sessionConfig = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "pi.model",
          name: "Model",
          category: "model",
          type: "select",
          currentValue: "openai:fixture-model",
          options: [
            { value: "openai:fixture-model", name: "Synthetic replay" },
            {
              value: "openai:fixture-model-two",
              name: "Synthetic alternative",
            },
          ],
        },
        {
          id: "pi.thinking",
          name: "Thinking",
          category: "effort",
          type: "select",
          currentValue: "medium",
          options: ["off", "low", "medium", "high"].map((value) => ({
            value,
            name: value,
          })),
        },
      ],
    });
    view.rerenderControls({
      sessionConfig,
      turnBusy: true,
      onSetSessionConfigOption,
    });
    expect(modelButton()).toHaveTextContent(/^Synthetic replay·Medium$/);
    expect(modelButton()).toBeDisabled();
    view.rerenderControls({
      sessionConfig,
      turnBusy: false,
      onSetSessionConfigOption,
    });
    await openModelPopover();
    expect(await rowLevel()).toBe("Medium");
    expect(onSetSessionConfigOption).not.toHaveBeenCalled();
  });

  it("omits Pi effort when its binding publishes model-only config after unusable or absent levels", async () => {
    const sessionConfig = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "pi.model",
          name: "Model",
          category: "model",
          type: "select",
          currentValue: "openai:fixture-model",
          options: [
            { value: "openai:fixture-model", name: "Synthetic replay" },
          ],
        },
      ],
    });
    const view = renderControls({ sessionConfig, turnBusy: true });
    view.rerenderControls({ sessionConfig, turnBusy: false });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent(/^Synthetic replay$/);
    expect(shownEffort()).toBeNull();
    await openModelPopover();
    expect(noEffortRow()).toBeNull();
  });
  it.each(["Codex", "Claude Code", "Pi", "OpenCode", "Oh My Pi"])(
    "keeps %s confirmed idle identity, picker subtitle, effort after interrupt and advertised reset",
    async (name) => {
      useWorkbenchStore.setState({
        harnesses: [
          {
            id: "access-test",
            name,
            description: "",
            installState: "available",
            source: "builtIn",
            transport: "acp",
            bindingId: "fixture",
            accountModelDiscovery: false,
          },
        ],
      });
      const config = confirmedModelConfig()!;
      config.configOptions[1] = {
        id: "thinking",
        category: "effort",
        name: "Thinking",
        type: "select",
        currentValue: "high",
        defaultValue: "low",
        options: [
          { value: "low", name: "Low" },
          { value: "high", name: "High" },
        ],
      };
      const view = renderControls({ sessionConfig: config });
      expect(modelButton()).toHaveTextContent(/^Confirmed session model·High$/);
      fireEvent.click(modelButton());
      const tab = await screen.findByRole("tab", { name });
      expect(tab).toHaveAttribute("aria-selected", "true");
      fireEvent.keyDown(tab, { key: "Escape" });
      view.rerenderControls({ sessionConfig: config, turnBusy: true });
      expect(shownEffort()).toBe("High");
      expect(modelButton()).toBeDisabled();
      view.rerenderControls({ sessionConfig: config, turnBusy: false });
      await openModelPopover();
      expect(
        within(await effortRow()).getByRole("radio", { name: "Low" }),
      ).toBeVisible();
    },
  );

  it("shows effort once, on the model chip", async () => {
    renderControls({ sessionConfig: confirmedModelConfig() });
    expect(modelButton()).toHaveTextContent(/^Confirmed session model·High$/);
    expect(screen.getAllByText("High", { exact: true })).toHaveLength(1);
    expect(shownEffort()).toBe("High");
  });

  it("keeps the project reachable through Add and effort in the model popover when the toolbar cannot fit them", async () => {
    useWorkbenchStore.setState({
      project: { id: "a", name: "A", roots: [] },
      projects: [{ id: "a", name: "A", rootCount: 0, lastOpenedAt: 1 }],
    });
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(
      function (this: Element) {
        return DOMRect.fromRect({
          width: this.classList.contains("composer__controls") ? 0 : 28,
        });
      },
    );
    const host = document.createElement("form");
    host.className = "composer";
    document.body.append(host);
    const view = render(
      <ChatHarnessControls
        availableBinding
        canPrompt
        modelLabelScope="chat"
        sessionHarnessId="access-test"
        sessionModelId={null}
        selectedHarnessId="access-test"
        selectedModelId={null}
        projectName="A"
        turnBusy={false}
        sessionConfig={confirmedModelConfig()}
        modePending={false}
        modeError={null}
        focused
        onSetSessionMode={noop}
        onSetSessionConfigOption={noop}
        onSelectHarness={noop}
        onSelectModel={() => {}}
        onModeRemoved={() => {}}
      />,
      { container: host },
    );
    fireEvent.click(screen.getByRole("button", { name: "Composer options" }));
    const project = await screen.findByRole("menuitem", {
      name: "Work in a project",
    });
    expect(screen.queryByRole("button", { name: "Project: A" })).toBeNull();
    fireEvent.click(project);
    const projects = screen.getByRole("combobox", {
      name: "Work in a project",
    });
    const candidate = screen.getByRole("option", { name: /^A$/ });
    fireEvent.pointerDown(candidate);
    expect(projects).toBeVisible();
    fireEvent.keyDown(projects, { key: "Escape" });
    expect(project).toHaveFocus();
    expect(
      screen.queryByRole("menuitem", { name: "Thinking level" }),
    ).toBeNull();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(
      screen.getByRole("button", { name: "Composer options" }),
    ).toHaveFocus();
    const dialog = await openModelPopover();
    expect(await rowLevel()).toBe("High");
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(modelButton()).toHaveFocus();
    view.unmount();
    host.remove();
  });

  it("shows a chosen draft catalog model on the trigger before confirmation", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "access-test",
      models: [{ id: "draft", name: "Draft model" }],
    });
    renderControls({ sessionHarnessId: null, selectedModelId: "draft" });
    expect(modelButton()).toHaveTextContent(/^Draft model$/);
  });

  it.each([null, "previous-harness"])(
    "shows a chosen catalog model apart from session %s",
    (sessionHarnessId) => {
      useWorkbenchStore.setState({
        selectedHarnessId: "access-test",
        models: [{ id: "chosen", name: "Chosen model" }],
      });
      renderControls({
        sessionHarnessId,
        selectedModelId: "chosen",
      });
      expect(modelButton()).toHaveTextContent(/^Chosen model$/);
    },
  );

  it("does not offer inert effort actions when prompting is unavailable", async () => {
    renderControls({ sessionConfig: confirmedModelConfig(), canPrompt: false });
    expect(
      screen.queryByRole("button", { name: "Composer options" }),
    ).toBeDisabled();
  });

  it("shows only the selected harness's confirmed model and effort on the unified trigger", async () => {
    renderControls({ sessionConfig: confirmedModelConfig() });
    expect(modelButton()).toHaveTextContent(/^Confirmed session model·High$/);
    fireEvent.click(modelButton());
    expect(
      await screen.findByRole("tab", { name: "Native policy fixture" }),
    ).toHaveAttribute("aria-selected", "true");
  });

  it.each([false, true])(
    "prefers explicit effort over thought_level regardless of order (%s)",
    async (reverse) => {
      const onSetSessionConfigOption = vi.fn().mockResolvedValue(undefined);
      const options = [
        {
          id: "legacy",
          category: "thought_level",
          name: "Thinking",
          type: "select",
          currentValue: "low",
          options: [
            { value: "low", name: "Legacy low" },
            { value: "high", name: "Legacy high" },
          ],
        },
        {
          id: "explicit",
          category: "effort",
          name: "Effort",
          type: "select",
          currentValue: "medium",
          options: [
            { value: "medium", name: "Medium" },
            { value: "max", name: "Maximum" },
          ],
        },
      ];
      renderControls({
        sessionConfig: decodeSessionConfig({
          sageAgentSessionId: "session-1",
          runtimeEpoch: "1",
          configRevision: "1",
          modes: null,
          configOptions: reverse ? [...options].reverse() : options,
        }),
        onSetSessionConfigOption,
      });
      await openModelPopover();
      expect(await rowLevel()).toBe("Medium");
      await pickEffort("Max");
      expect(onSetSessionConfigOption).toHaveBeenCalledExactlyOnceWith(
        "explicit",
        { value: "max" },
      );
    },
  );
  it.each([true, false])(
    "uses generic thought_level without rewriting its category (present: %s)",
    async (categorized) => {
      const config = confirmedModelConfig()!;
      if (categorized) config.configOptions[1].category = "thought_level";
      else config.configOptions[1].id = "thought_level";
      renderControls({ sessionConfig: config });
      await openModelPopover();
      expect(await rowLevel()).toBe("High");
      expect(config.configOptions[1].category).toBe(
        categorized ? "thought_level" : undefined,
      );
    },
  );
  it("shows confirmed effort after catalog failure without inventing effort choices", async () => {
    useWorkbenchStore.setState({ selectedHarnessId: "codex", models: [] });
    const sessionConfig = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [],
      confirmedModel: { id: "actual" },
      confirmedEffort: "high",
    });
    renderControls({
      selectedHarnessId: "codex",
      sessionHarnessId: "codex",
      sessionConfig,
    });
    const trigger = modelButton();
    expect(trigger).toHaveTextContent(/^actual·High$/);
    expect(trigger).toHaveAccessibleDescription("actual · High");
    expect(trigger).toBeEnabled();
    await openModelPopover();
    expect(noEffortRow()).toBeNull();
  });

  it("waits for the harness model identity after a catalog request", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "requested", name: "Requested model" },
        { id: "actual", name: "Actual model" },
      ],
    });
    const selection = {
      selectedHarnessId: "codex",
      sessionHarnessId: "codex",
      selectedModelId: "requested",
      sessionModelId: "requested",
    };
    const view = renderControls(selection);
    const trigger = modelButton();
    expect(trigger).toHaveTextContent(/^Select harness$/);
    fireEvent.click(trigger);
    expect(
      await screen.findByRole("option", { name: "Requested model" }),
    ).toBeVisible();
    fireEvent.click(screen.getByRole("option", { name: "Requested model" }));
    expect(trigger).toHaveTextContent(/^Select harness$/);
    view.rerenderControls({
      ...selection,
      sessionConfig: decodeSessionConfig({
        sageAgentSessionId: "session-1",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: null,
        configOptions: [],
        confirmedModel: { id: "actual" },
      }),
    });
    expect(trigger).toHaveTextContent(/^Actual model$/);
    view.rerenderControls({ ...selection, selectedModelId: "actual" });
    expect(trigger).toHaveTextContent(/^Actual model$/);
  });

  it("retains the matching catalog name while id-only session identity survives catalog removal", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "actual", name: "Actual model" },
        { id: "alternative", name: "Alternative model" },
      ],
    });
    renderControls({
      selectedHarnessId: "codex",
      sessionHarnessId: "codex",
      sessionConfig: decodeSessionConfig({
        sageAgentSessionId: "session-1",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: null,
        configOptions: [],
        confirmedModel: { id: "actual" },
      }),
    });
    const trigger = screen.getByRole("button", { name: "Harness and model" });
    expect(trigger).toHaveTextContent(/^Actual model$/);
    act(() => useWorkbenchStore.setState({ models: [] }));
    expect(trigger).toHaveTextContent(/^Actual model$/);
    expect(trigger).toBeEnabled();
    fireEvent.click(trigger);
    expect(
      await screen.findByRole("option", { name: "Actual model" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(screen.getAllByRole("option")).toHaveLength(1);
  });

  it("uses the confirmed model identifier when its advertised display name is empty", async () => {
    const sessionConfig = confirmedModelConfig();
    if (!sessionConfig) throw new Error("Config did not decode");
    sessionConfig.configOptions[0] = {
      id: "model",
      name: "Model",
      type: "select",
      currentValue: "session-model",
      options: [
        { value: "session-model", name: "" },
        { value: "other", name: "Other model" },
      ],
    };
    renderControls({ sessionConfig });
    const trigger = modelButton();
    expect(trigger).toHaveTextContent(/^session-model·High$/);
    expect(trigger).toHaveAccessibleDescription(
      "Native policy fixture. session-model · High",
    );
    fireEvent.click(trigger);
    expect(
      await screen.findByRole("option", { name: "session-model" }),
    ).toHaveAttribute("aria-selected", "true");
  });

  it("announces the full confirmed model and effort from the model control", async () => {
    renderControls({ sessionConfig: confirmedModelConfig() });
    const trigger = modelButton();
    expect(trigger).toHaveAccessibleDescription(
      "Native policy fixture. Confirmed session model · High",
    );
    expect(trigger).toHaveAttribute(
      "data-tooltip",
      "Native policy fixture. Confirmed session model · High",
    );
  });

  it("does not replace an unknown selection with the first or default catalog model", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "first", name: "First model", isDefault: true },
        { id: "second", name: "Second model" },
      ],
    });
    renderControls({ selectedHarnessId: "codex", selectedModelId: "unknown" });
    expect(modelButton()).toHaveTextContent(/^Select harness$/);
    fireEvent.click(modelButton());
    await screen.findByRole("listbox", { name: "Select model" });
    expect(
      screen
        .getAllByRole("option")
        .filter((option) => option.getAttribute("aria-selected") === "true"),
    ).toHaveLength(0);
  });

  it("retains only emitted identity across config removal and rejects stale owner metadata", async () => {
    useWorkbenchStore.setState({ selectedHarnessId: "codex", models: [] });
    const selection = { selectedHarnessId: "codex", sessionHarnessId: "codex" };
    const config = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [],
      confirmedModel: { id: "actual" },
    });
    if (!config) throw new Error("Config did not decode");
    const view = renderControls({ ...selection, sessionConfig: config });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent(/^actual$/);
    view.rerenderControls({
      ...selection,
      sessionConfig: {
        ...config,
        confirmedModel: { id: "actual", name: "Actual model" },
      },
    });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent(/^Actual model$/);
    view.rerenderControls({ ...selection, sessionConfig: null });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent(/^Actual model$/);
    view.rerenderControls({
      ...selection,
      selectedHarnessId: "other",
      sessionConfig: config,
    });
    expect(modelButton()).toHaveTextContent(/^Select harness$/);
  });

  it("lists a sole confirmed model as selected without a catalog beside its editable effort", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "access-test",
      models: [],
    });
    const sessionConfig = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      confirmedModel: { id: "gpt-6-astra", name: "GPT-6 Astra" },
      configOptions: [
        {
          id: "effort",
          name: "Effort",
          category: "effort",
          type: "select",
          currentValue: "high",
          options: [
            { value: "low", name: "Low" },
            { value: "high", name: "High" },
          ],
        },
      ],
    });
    const onSelectModel = vi.fn();
    const onSetSessionConfigOption = vi.fn();
    renderControls({ sessionConfig, onSelectModel, onSetSessionConfigOption });
    const trigger = modelButton();
    expect(trigger).toHaveTextContent(/^GPT-6 Astra·High$/);
    expect(trigger).toBeEnabled();
    fireEvent.click(trigger);
    const listbox = await screen.findByRole("listbox", {
      name: "Select model",
    });
    const option = within(listbox).getByRole("option");
    expect(option).toHaveAccessibleName("GPT-6 Astra");
    expect(option).toHaveAttribute("aria-selected", "true");
    expect(
      within(await effortRow()).getByRole("radio", { name: "High" }),
    ).toBeEnabled();
    fireEvent.click(option);
    expect(screen.queryByRole("listbox", { name: "Select model" })).toBeNull();
    expect(trigger).toHaveFocus();
    expect(trigger).toHaveTextContent(/^GPT-6 Astra·High$/);
    expect(onSelectModel).not.toHaveBeenCalled();
    expect(onSetSessionConfigOption).not.toHaveBeenCalled();
  });

  it("requests a substituted confirmed model when the user explicitly chooses it", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "access-test",
      models: [
        { id: "requested", name: "Requested model" },
        { id: "actual", name: "Actual model" },
      ],
    });
    const onSelectModel = vi.fn();
    renderControls({
      selectedModelId: "requested",
      sessionModelId: "requested",
      onSelectModel,
      sessionConfig: decodeSessionConfig({
        sageAgentSessionId: "session-1",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: null,
        configOptions: [],
        confirmedModel: { id: "actual" },
      }),
    });
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    const actual = await screen.findByRole("option", { name: "Actual model" });
    expect(actual).toHaveAttribute("aria-selected", "true");
    fireEvent.click(actual);
    expect(onSelectModel).toHaveBeenCalledExactlyOnceWith("actual");
  });

  it("only closes the menu when a substituted sole model is chosen without a catalog", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "access-test",
      models: [],
    });
    const onSelectModel = vi.fn();
    const onSetSessionConfigOption = vi.fn();
    renderControls({
      selectedModelId: "requested",
      sessionModelId: "requested",
      onSelectModel,
      onSetSessionConfigOption,
      sessionConfig: decodeSessionConfig({
        sageAgentSessionId: "session-1",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: null,
        confirmedModel: { id: "actual", name: "Actual model" },
        configOptions: [
          {
            id: "effort",
            name: "Effort",
            category: "effort",
            type: "select",
            currentValue: "high",
            options: [{ value: "high", name: "High" }],
          },
        ],
      }),
    });
    const trigger = screen.getByRole("button", { name: "Harness and model" });
    fireEvent.click(trigger);
    const option = await screen.findByRole("option", { name: "Actual model" });
    expect(option).toHaveAttribute("aria-selected", "true");
    fireEvent.click(option);
    expect(screen.queryByRole("listbox", { name: "Select model" })).toBeNull();
    expect(onSelectModel).not.toHaveBeenCalled();
    expect(onSetSessionConfigOption).not.toHaveBeenCalled();
    expect(trigger).toBeEnabled();
    expect(trigger).toHaveTextContent(/^Actual model·High$/);
    await openModelPopover();
    expect(
      within(await effortRow()).getByRole("radio", { name: "High" }),
    ).toBeEnabled();
  });
  it.each(["before a first turn", "after choosing another catalog model"])(
    "keeps effort out of the model popover until the selected model's session advertises levels, %s",
    async (order) => {
      useWorkbenchStore.setState({
        selectedHarnessId: "access-test",
        models: [
          { id: "old", name: "Old model" },
          { id: "new", name: "New model" },
        ],
      });
      const firstTurn = order === "before a first turn";
      const view = renderControls({
        selectedModelId: "new",
        sessionHarnessId: firstTurn ? null : "access-test",
        sessionModelId: firstTurn ? null : "old",
        sessionConfig: firstTurn ? null : confirmedModelConfig(),
      });
      expect(shownEffort()).toBeNull();
      await openModelPopover();
      expect(noEffortRow()).toBeNull();
      view.rerenderControls({
        selectedModelId: "new",
        sessionHarnessId: "access-test",
        sessionModelId: "new",
        sessionConfig: confirmedModelConfig(),
      });
      expect(shownEffort()).toBe("High");
      expect(await rowLevel()).toBe("High");
    },
  );

  const selection = {
    selectedHarnessId: "harness-a",
    sessionHarnessId: "harness-a",
    selectedModelId: "launch-model",
    sessionModelId: "launch-model",
    modelLabelScope: "project/chat/session-1",
  };

  it.each(["null", "removed"] as const)(
    "keeps a session-selected label after Stop and %s config without restoring options",
    async (removal) => {
      useWorkbenchStore.setState({
        selectedHarnessId: "harness-a",
        models: [],
      });
      const sessionConfig = confirmedModelConfig();
      if (!sessionConfig) throw new Error("Config did not decode");
      const view = renderControls({
        ...selection,
        turnBusy: true,
        sessionConfig,
      });
      expect(
        screen.getByRole("button", { name: "Harness and model" }),
      ).toHaveTextContent("Confirmed session model");
      expect(shownEffort()).toBe("High");
      expect(modelButton()).toBeDisabled();
      view.rerenderControls({
        ...selection,
        sessionHarnessId: null,
        turnBusy: false,
        sessionConfig:
          removal === "null"
            ? null
            : { ...sessionConfig, removed: true, configOptions: [] },
      });
      const chip = modelButton();
      expect(chip).toHaveTextContent("Confirmed session model");
      fireEvent.click(chip);
      await screen.findByRole("dialog", { name: "Harness and model" });
      expect(
        screen.queryByRole("listbox", { name: "Select model" }),
      ).toBeNull();
      expect(noEffortRow()).toBeNull();
    },
  );

  it.each([
    { modelLabelScope: "project/other-chat/session-1" },
    { modelLabelScope: "project/chat/session-2" },
    { modelLabelScope: "other-project/chat/session-1" },
    { selectedHarnessId: "harness-b", sessionHarnessId: "harness-b" },
    { selectedModelId: "other-selection" },
    { sessionModelId: "other-session-selection" },
  ])(
    "invalidates a confirmed label on ownership or selection change %j",
    (change) => {
      useWorkbenchStore.setState({
        selectedHarnessId: "harness-a",
        models: [],
      });
      const view = renderControls({
        ...selection,
        sessionConfig: confirmedModelConfig(),
      });
      expect(modelButton()).toHaveTextContent("Confirmed session model");
      view.rerenderControls({ ...selection, ...change, sessionConfig: null });
      expect(modelButton()).toHaveTextContent(/^Select harness$/);
      view.rerenderControls({ ...selection, sessionConfig: null });
      expect(modelButton()).toHaveTextContent(/^Select harness$/);
    },
  );

  it("prefers current config and the confirmed model's catalog name over cached or launch labels", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "harness-a",
      models: [{ id: "launch-model", name: "Launch model" }],
    });
    const sessionConfig = confirmedModelConfig();
    if (!sessionConfig) throw new Error("Config did not decode");
    const view = renderControls({ ...selection, sessionConfig });
    view.rerenderControls({ ...selection, sessionConfig: null });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent("Confirmed session model");
    useWorkbenchStore.setState({
      models: [{ id: "session-model", name: "Updated catalog label" }],
    });
    view.rerenderControls({ ...selection, sessionConfig: null });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent("Updated catalog label");
    view.rerenderControls({
      ...selection,
      sessionConfig: {
        ...sessionConfig,
        configOptions: [
          {
            ...sessionConfig.configOptions[0],
            type: "select",
            currentValue: "new-model",
            options: [{ value: "new-model", name: "New confirmed model" }],
          },
        ],
      },
    });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent("New confirmed model");
  });

  it("invalidates the label when the authoritative Project changes with the same Chat/session scope", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "harness-a",
      models: [],
      project: { id: "project-one", name: "One", roots: [] },
    });
    const view = renderControls({
      ...selection,
      sessionConfig: confirmedModelConfig(),
    });
    useWorkbenchStore.setState({
      project: { id: "project-two", name: "Two", roots: [] },
    });
    view.rerenderControls({ ...selection, sessionConfig: null });
    expect(modelButton()).toHaveTextContent(/^Select harness$/);
  });

  it("keeps two side-by-side pane labels isolated when one config expires or changes owner", async () => {
    useWorkbenchStore.setState({ selectedHarnessId: "harness-a", models: [] });
    const config = confirmedModelConfig();
    if (!config) throw new Error("Config did not decode");
    const first = renderControls({ ...selection, sessionConfig: config });
    const second = renderControls({
      ...selection,
      modelLabelScope: "project/chat-two/session-two",
      sessionConfig: {
        ...config,
        sageAgentSessionId: "session-two",
        configOptions: [
          {
            id: "model",
            name: "Model",
            type: "select",
            currentValue: "other-model",
            options: [{ value: "other-model", name: "Other pane model" }],
          },
        ],
      },
    });
    first.rerenderControls({ ...selection, sessionConfig: null });
    expect(
      screen
        .getAllByRole("button", { name: "Harness and model" })
        .map((chip) => chip.textContent),
    ).toEqual(["Confirmed session model", "Other pane model"]);
    second.rerenderControls({
      ...selection,
      modelLabelScope: "project/chat-three/session-three",
      sessionConfig: null,
    });
    expect(
      screen
        .getAllByRole("button", { name: "Harness and model" })
        .map((chip) => chip.textContent),
    ).toEqual(["Confirmed session model", "Select harness"]);
  });
});

describe("composer permission mode picker", () => {
  it("keeps keyboard selection reachable when an open model catalog is replaced", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "old", name: "Old model" },
        { id: "alternative", name: "Alternative model" },
      ],
    });
    const onSelectModel = vi.fn();
    renderControls({ selectedHarnessId: "codex", onSelectModel });
    fireEvent.click(modelButton());
    const oldOption = await screen.findByRole("option", { name: "Old model" });
    oldOption.focus();
    expect(oldOption).toHaveFocus();
    act(() =>
      useWorkbenchStore.setState({
        models: [
          { id: "new", name: "New model" },
          { id: "alternative", name: "Alternative model" },
        ],
      }),
    );
    expect(screen.queryByRole("option", { name: "Old model" })).toBeNull();
    const next = screen.getByRole("option", { name: "New model" });
    next.focus();
    expect(next).toHaveFocus();
    fireEvent.click(next);
    expect(onSelectModel).toHaveBeenCalledExactlyOnceWith("new");
  });

  it("omits synthetic Default aliases and bounds model options at 200", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "actual-default", name: "Default" },
        ...Array.from({ length: 201 }, (_, index) => ({
          id: `model-${index + 1}`,
          name: `Advertised model ${index + 1}`,
        })),
      ],
    });
    const onSelectModel = vi.fn();
    renderControls({ selectedHarnessId: "codex", onSelectModel });
    const trigger = screen.getByRole("button", { name: "Harness and model" });
    // Each role query re-checks the visibility of all 200 options, so list
    // them once and find a named option by its label within the list.
    const option = (listbox: HTMLElement, name: string) => {
      const found = within(listbox).getByText(name).closest('[role="option"]');
      expect(found).toHaveAccessibleName(name);
      expect(found).toBeVisible();
      return found as HTMLElement;
    };
    fireEvent.click(trigger);
    const listbox = await screen.findByRole("listbox", {
      name: "Select model",
    });
    expect(within(listbox).getAllByRole("option")).toHaveLength(200);
    expect(within(listbox).queryByText("Default")).toBeNull();
    fireEvent.click(option(listbox, "Advertised model 1"));
    expect(onSelectModel).toHaveBeenCalledExactlyOnceWith("model-1");
    fireEvent.click(trigger);
    const reopened = screen.getByRole("listbox", { name: "Select model" });
    fireEvent.keyDown(option(reopened, "Advertised model 1"), { key: "End" });
    expect(option(reopened, "Advertised model 200")).toHaveFocus();
    expect(within(reopened).queryByText("Advertised model 201")).toBeNull();
    const status = screen.getByRole("status");
    expect(status).toHaveTextContent("Showing first 200 models");
    expect(reopened).not.toContainElement(status);
  });

  it("moves to the last model on End without re-rendering any model option", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: Array.from({ length: 40 }, (_, index) => ({
        id: `model-${index + 1}`,
        name: `Advertised model ${index + 1}`,
      })),
    });
    // Count renders of the production option through its memoised render
    // function, so React's own memo bail-out decides what is counted.
    const memoised = PickerOption as unknown as {
      type: (props: object) => unknown;
    };
    const renders = vi.spyOn(memoised, "type");
    try {
      renderControls({ selectedHarnessId: "codex", onSelectModel: vi.fn() });
      fireEvent.click(
        screen.getByRole("button", { name: "Harness and model" }),
      );
      const listbox = await screen.findByRole("listbox", {
        name: "Select model",
      });
      expect(renders).toHaveBeenCalledTimes(40);
      renders.mockClear();
      // Keys reach the dialog's list from the focused option itself.
      const first = within(listbox).getByRole("option", {
        name: "Advertised model 1",
      });
      fireEvent.keyDown(first, { key: "End" });
      expect(
        within(listbox).getByText("Advertised model 40").closest("button"),
      ).toHaveFocus();
      expect(renders).not.toHaveBeenCalled();
    } finally {
      renders.mockRestore();
    }
  });

  it("sends a model chosen from an open menu to the latest selection callback", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "actual", name: "Actual model" },
        { id: "alternative", name: "Alternative model" },
      ],
    });
    const stale = vi.fn();
    const latest = vi.fn();
    const view = renderControls({
      selectedHarnessId: "codex",
      onSelectModel: stale,
    });
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    await screen.findByRole("listbox", { name: "Select model" });
    view.rerenderControls({
      selectedHarnessId: "codex",
      onSelectModel: latest,
    });
    fireEvent.click(screen.getByRole("option", { name: "Alternative model" }));
    expect(stale).not.toHaveBeenCalled();
    expect(latest).toHaveBeenCalledExactlyOnceWith("alternative");
  });

  it("dismisses the model list on Tab and preserves its restored trigger focus", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "actual", name: "Actual model" },
        { id: "alternative", name: "Alternative model" },
      ],
    });
    renderControls({ selectedHarnessId: "codex", selectedModelId: "actual" });
    const trigger = modelButton();
    fireEvent.click(trigger);
    const option = await screen.findByRole("option", { name: "Actual model" });
    option.focus();
    expect(option).toHaveFocus();
    fireEvent.keyDown(option, { key: "Escape" });
    expect(screen.queryByRole("listbox", { name: "Select model" })).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it("shows an empty state when its model catalog disappears and restores models when they return", async () => {
    const models = [
      { id: "actual", name: "Actual model" },
      { id: "alternative", name: "Alternative model" },
    ];
    useWorkbenchStore.setState({ selectedHarnessId: "codex", models });
    renderControls({ selectedHarnessId: "codex", selectedModelId: "actual" });
    const trigger = modelButton();
    fireEvent.click(trigger);
    expect(
      await screen.findByRole("listbox", { name: "Select model" }),
    ).toBeVisible();
    act(() => useWorkbenchStore.setState({ models: [] }));
    expect(screen.queryByRole("listbox", { name: "Select model" })).toBeNull();
    expect(
      screen.getByText("No models available for this harness"),
    ).toBeVisible();
    act(() => useWorkbenchStore.setState({ models }));
    expect(screen.getByRole("listbox", { name: "Select model" })).toBeVisible();
  });

  it("keeps the named project icon inside its clickable target and chooses the chat project", async () => {
    const setChatProject = vi.fn().mockResolvedValue(undefined);
    const tabs = [
      {
        id: "chat-alpha",
        kind: "chat" as const,
        title: "Chat",
        position: 0,
        pinned: false,
        dirty: false,
      },
    ];
    useWorkbenchStore.setState({
      tabs,
      activeTabId: "chat-alpha",
      project: { id: "alpha", name: "Alpha", roots: [] },
      projects: [
        { id: "alpha", name: "Alpha", rootCount: 1, lastOpenedAt: 1 },
        { id: "beta", name: "Beta", rootCount: 1, lastOpenedAt: 2 },
      ],
      setChatProject,
    });
    renderControls({ projectName: "Alpha" });
    await openOptions();
    const project = screen.getByRole("menuitem", { name: "Work in a project" });
    expect(project).toHaveAttribute(
      "title",
      "Change the project for this chat",
    );
    expect(project.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
    fireEvent.click(project);
    fireEvent.click(screen.getByRole("option", { name: "Beta" }));
    expect(setChatProject).toHaveBeenCalledWith("beta", {
      projectId: "alpha",
      tabs,
      activeTabId: "chat-alpha",
      selectedRootId: null,
      selectedResource: null,
    });
  });

  it("blocks project switching while a turn is active", async () => {
    useWorkbenchStore.setState({
      project: { id: "alpha", name: "Alpha", roots: [] },
      projects: [
        { id: "alpha", name: "Alpha", rootCount: 1, lastOpenedAt: 1 },
        { id: "beta", name: "Beta", rootCount: 1, lastOpenedAt: 2 },
      ],
    });
    renderControls({ projectName: "Alpha", turnBusy: true });
    expect(screen.queryByRole("button", { name: "Project: Alpha" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Composer options" }));
    expect(
      await screen.findByRole("menuitem", { name: "Work in a project" }),
    ).toBeDisabled();
  });

  it("moves focus into the action menu and restores it on Escape", async () => {
    useWorkbenchStore.setState({
      projects: [{ id: "alpha", name: "Alpha", rootCount: 1, lastOpenedAt: 1 }],
    });
    renderControls({
      addActions: { onAttachFiles: vi.fn() },
    });
    const trigger = screen.getByRole("button", { name: "Composer options" });
    fireEvent.click(trigger);
    expect(
      screen.getByRole("menu", { name: "Composer options menu" }),
    ).toBeVisible();
    expect(document.activeElement).toBe(
      screen.getByRole("menuitem", { name: "Attach" }),
    );
    fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
    expect(
      screen.queryByRole("menu", { name: "Composer options menu" }),
    ).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it.each(["Composer options", "Access options"])(
    "opens only one surface from %s and returns Escape focus to the current opener",
    async (name) => {
      renderControls({
        projectName: "Alpha",
        addActions: { onAttachFiles: vi.fn() },
      });
      const opener = screen.getByRole("button", { name });
      const other = screen.getByRole("button", {
        name:
          name === "Composer options" ? "Access options" : "Composer options",
      });
      fireEvent.click(opener);
      expect(opener).toHaveAttribute("aria-expanded", "true");
      expect(other).toHaveAttribute("aria-expanded", "false");
      fireEvent.click(other);
      expect(opener).toHaveAttribute("aria-expanded", "false");
      expect(other).toHaveAttribute("aria-expanded", "true");
      await screen.findByRole("menu");
      expect([
        ...screen.queryAllByRole("menu"),
        ...screen.queryAllByRole("dialog"),
      ]).toHaveLength(1);
      fireEvent.keyDown(
        name === "Composer options"
          ? screen.getByRole("menu", { name: "Access mode" })
          : screen.getByRole("menu", { name: "Composer options menu" }),
        { key: "Escape" },
      );
      expect(other).toHaveFocus();
      expect(other).toHaveAttribute("aria-expanded", "false");
    },
  );

  it.each([false, true])(
    "returns action-menu Tab focus to its opener (reverse=%s)",
    (shiftKey) => {
      useWorkbenchStore.setState({
        projects: [
          { id: "alpha", name: "Alpha", rootCount: 1, lastOpenedAt: 1 },
        ],
      });
      renderControls({
        addActions: { onAttachFiles: vi.fn() },
      });
      const trigger = screen.getByRole("button", { name: "Composer options" });
      fireEvent.click(trigger);
      const control = screen.getByRole("menuitem", {
        name: "Attach",
      });
      expect(control).toHaveFocus();
      fireEvent.keyDown(control, { key: "Tab", shiftKey });
      expect(
        screen.queryByRole("menu", { name: "Composer options menu" }),
      ).toBeNull();
      expect(trigger).toHaveFocus();
    },
  );

  it("releases restored Model trigger focus on pointer down and refocuses the selected model on reopening", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "astra", name: "Astra" },
        { id: "luna", name: "Luna" },
      ],
    });
    renderControls({ selectedHarnessId: "codex", selectedModelId: "luna" });
    const trigger = modelButton();
    trigger.focus();
    fireEvent.click(trigger, { detail: 0 });
    const selected = await screen.findByRole("option", { name: "Luna" });
    selected.focus();
    expect(selected).toHaveFocus();
    fireEvent.keyDown(selected, { key: "Escape" });
    expect(trigger).toHaveFocus();
    fireEvent.pointerDown(trigger, { pointerType: "mouse" });
    expect(trigger).not.toHaveFocus();
    trigger.focus();
    fireEvent.click(trigger, { detail: 1 });
    const reopened = await screen.findByRole("option", { name: "Luna" });
    reopened.focus();
    expect(reopened).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "Home" });
    expect(screen.getByRole("option", { name: "Astra" })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(screen.getByRole("option", { name: "Luna" })).toHaveFocus();
  });

  it("dismisses the model list on outside pointer without stealing focus", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "astra", name: "Astra" },
        { id: "luna", name: "Luna" },
      ],
    });
    renderControls({ selectedHarnessId: "codex" });
    const trigger = screen.getByRole("button", { name: "Harness and model" });
    fireEvent.click(trigger);
    expect(
      await screen.findByRole("listbox", { name: "Select model" }),
    ).toBeVisible();
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("listbox", { name: "Select model" })).toBeNull();
    expect(document.activeElement).toBe(document.body);
  });

  it("offers Add for the project alone and closes its picker on a single Escape", async () => {
    useWorkbenchStore.setState({
      projects: [{ id: "alpha", name: "Alpha", rootCount: 1, lastOpenedAt: 1 }],
    });
    renderControls({ projectName: "Alpha" });
    await openOptions();
    const project = screen.getByRole("menuitem", { name: "Work in a project" });
    fireEvent.click(project);
    fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
    expect(
      screen.queryByRole("listbox", { name: "Work in a project" }),
    ).toBeNull();
    expect(project).toHaveFocus();
  });

  it("shows effective read-only access when ask is unsupported", async () => {
    useSessionAccessModeStore.setState({ modes: { fixture: "ask" } });
    renderControls();
    expect(screen.getByRole("button", { name: "Access options" })).toHaveClass(
      "composer__access-label",
    );
    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).toHaveTextContent("Read-only");
    expect(screen.queryByText("Ask each time")).toBeNull();
  });

  it("shows the model with its thinking level and access beside it", async () => {
    const sessionConfig = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "model",
          name: "Model",
          type: "select",
          currentValue: "opus",
          options: [
            { value: "opus", name: "Claude Opus 5.5" },
            { value: "sonnet", name: "Claude Sonnet" },
          ],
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
    if (!sessionConfig) throw new Error("session config did not decode");
    useSessionAccessModeStore.setState({
      modes: { fixture: "workspaceWrite" },
    });
    renderControls({ sessionConfig });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent("Claude Opus 5.5");
    expect(shownEffort()).toBe("High");
    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).toHaveTextContent("Workspace edits");
    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).not.toHaveClass("composer__access-label--full");
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    expect(
      await screen.findByRole("listbox", { name: "Select model" }),
    ).toBeVisible();
  });

  it("sets the selected session model and thinking through the model popover", async () => {
    const sessionConfig = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "model",
          name: "Model",
          type: "select",
          currentValue: "opus",
          options: [
            { value: "opus", name: "Opus" },
            { value: "sonnet", name: "Sonnet" },
          ],
        },
        {
          id: "effort",
          name: "Effort",
          type: "select",
          currentValue: "medium",
          options: [
            { value: "medium", name: "Medium" },
            { value: "high", name: "High" },
          ],
        },
      ],
    });
    if (!sessionConfig) throw new Error("session config did not decode");
    const onSetSessionConfigOption = vi.fn().mockResolvedValue(undefined);
    const onSelectModel = vi.fn();
    renderControls({
      selectedHarnessId: "claude",
      selectedModelId: "opus",
      sessionHarnessId: "claude",
      sessionModelId: "opus",
      sessionConfig,
      onSetSessionConfigOption,
      onSelectModel,
    });
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    fireEvent.click(await screen.findByRole("option", { name: /Sonnet/ }));
    expect(onSetSessionConfigOption).toHaveBeenCalledWith("model", {
      value: "sonnet",
    });
    expect(onSelectModel).not.toHaveBeenCalled();
    await openModelPopover();
    await pickEffort("High");
    expect(onSetSessionConfigOption).toHaveBeenCalledWith("effort", {
      value: "high",
    });
  });

  it("keeps access directly beside the harness and model, not nested under plus", async () => {
    renderControls();
    expect(
      screen.queryByRole("button", { name: "Composer options" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toBeVisible();
    expect(
      screen
        .getByRole("button", { name: "Harness and model" })
        .closest(".composer__control-trigger"),
    ).not.toBeNull();
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveClass("composer__control-trigger");

    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Permission mode" }),
    ).toBeNull();
    expect(
      screen
        .getByRole("button", { name: "Access options" })
        .closest('[role="dialog"]'),
    ).toBeNull();
  });

  it("gives harness and model triggers the same control treatment", async () => {
    renderControls();
    const harness = screen.getByRole("button", { name: "Harness and model" });
    const model = screen.getByRole("button", { name: "Harness and model" });
    expect(harness).toHaveClass("composer__picker-trigger");
    expect(model).toHaveClass("composer__picker-trigger");
    expect(harness.querySelector("svg")).not.toBeNull();
    expect(model.querySelector("svg")).not.toBeNull();
  });

  it("does not offer harness changes during an active turn", async () => {
    renderControls({ turnBusy: true });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toBeDisabled();
  });

  it("closes an already open menu when a turn starts", async () => {
    const { rerenderControls } = renderControls({
      addActions: { onAttachFiles: vi.fn() },
    });
    await openOptions();
    expect(
      screen.getByRole("menu", { name: "Composer options menu" }),
    ).toBeVisible();
    rerenderControls({ turnBusy: true });
    expect(
      screen.queryByRole("menu", { name: "Composer options menu" }),
    ).toBeNull();
    expect(
      screen.queryByRole("button", { name: "Composer options" }),
    ).toBeDisabled();
  });

  it("shows the selected harness even when a previous session belongs to another", async () => {
    useWorkbenchStore.setState({
      harnesses: [
        {
          id: "claude",
          name: "Claude Code",
          description: "",
          accountModelDiscovery: false,
          installState: "available",
          source: "builtIn",
          transport: "acp",
          bindingId: "claude-agent-acp",
        },
        {
          id: "codex",
          name: "Codex",
          description: "",
          accountModelDiscovery: false,
          installState: "available",
          source: "builtIn",
          transport: "acp",
          bindingId: "codex-app-server",
        },
      ],
    });
    renderControls({ selectedHarnessId: "codex", sessionHarnessId: "claude" });
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).toHaveTextContent("Codex");
  });

  it("distinguishes harness choices with their icons", async () => {
    useWorkbenchStore.setState({
      harnesses: [
        {
          id: "claude-code",
          brand: "claude",
          name: "Claude Code",
          description: "",
          installState: "available",
          source: "builtIn",
          accountModelDiscovery: false,
          transport: "acp",
          bindingId: "claude-agent-acp",
        },
        {
          id: "pi",
          brand: "pi",
          name: "Pi",
          description: "",
          installState: "available",
          source: "builtIn",
          accountModelDiscovery: false,
          transport: "acp",
          bindingId: "pi-acp",
        },
        {
          id: "pi-helper",
          name: "Pi helper",
          description: "",
          installState: "available",
          source: "custom",
          accountModelDiscovery: false,
          transport: "acp",
          bindingId: "pi-helper-acp",
        },
        {
          id: "codex",
          brand: "codex",
          name: "Codex",
          description: "",
          installState: "available",
          source: "builtIn",
          accountModelDiscovery: false,
          transport: "acp",
          bindingId: "codex-app-server",
        },
        {
          id: "opencode",
          brand: "opencode",
          name: "OpenCode",
          description: "",
          installState: "available",
          source: "builtIn",
          accountModelDiscovery: false,
          transport: "acp",
          bindingId: "opencode-acp",
        },
      ],
    });
    renderControls({ selectedHarnessId: "claude-code" });
    fireEvent.click(modelButton());
    expect(
      (await screen.findByRole("tab", { name: "Claude Code" })).querySelector(
        '[data-harness-icon="claude"]',
      ),
    ).not.toBeNull();
    expect(screen.getByText("Harness", { exact: true })).toBeVisible();
    expect(screen.getByRole("tab", { name: "Claude Code" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(
      screen
        .getByRole("tab", { name: "Codex" })
        .querySelector('[data-harness-icon="codex"]'),
    ).not.toBeNull();
    expect(
      screen
        .getByRole("tab", { name: "OpenCode" })
        .querySelector('[data-harness-icon="opencode"]'),
    ).not.toBeNull();
    expect(
      screen
        .getByRole("tab", { name: "Pi" })
        .querySelector('[data-harness-icon="pi"]'),
    ).not.toBeNull();
    expect(
      screen
        .getByRole("tab", { name: "Pi helper" })
        .querySelector('[data-harness-icon="generic"]'),
    ).not.toBeNull();
  });

  it("shows confirmed model subtitles without installation details and keeps reasons accessible", async () => {
    const claude = {
      id: "claude-code",
      brand: "claude" as const,
      name: "Claude Code",
      description: "",
      installState: "available" as const,
      source: "builtIn" as const,
      accountModelDiscovery: false,
      transport: "acp" as const,
      bindingId: "claude-agent-acp",
    };
    const codex = {
      ...claude,
      id: "codex",
      brand: "codex" as const,
      name: "Codex",
      version: "0.167.0",
      bindingId: "codex-app-server",
    };
    const opencode = {
      ...claude,
      id: "opencode",
      brand: "opencode" as const,
      name: "OpenCode",
      bindingId: "opencode-acp",
    };
    const unavailable = {
      ...claude,
      id: "missing",
      brand: null,
      name: "Missing",
      installState: "notInstalled" as const,
      bindingId: null,
    };
    rememberHarnessModels(harnessModelIdentity(codex), [
      { id: "astra", name: "Astra High", isDefault: true },
    ]);
    useWorkbenchStore.setState({
      harnesses: [unavailable, claude, codex, opencode],
      selectedHarnessId: claude.id,
      models: [{ id: "opus", name: "Opus 5" }],
    });
    const sessionConfig = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "model",
          name: "Model",
          type: "select",
          currentValue: "opus",
          options: [{ value: "opus", name: "Opus 5" }],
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
    if (!sessionConfig) throw new Error("session config did not decode");
    const onSelectHarness = vi.fn().mockResolvedValue(undefined);
    renderControls({
      selectedHarnessId: claude.id,
      selectedModelId: "opus",
      sessionHarnessId: claude.id,
      sessionModelId: "opus",
      sessionConfig,
      onSelectHarness,
    });
    const trigger = modelButton();
    expect(trigger).toHaveTextContent(/^Opus 5·High$/);
    expect(
      trigger.querySelector('use[href="/harness-claude.svg#mark"]'),
    ).not.toBeNull();
    fireEvent.click(trigger);
    const claudeTab = await screen.findByRole("tab", { name: "Claude Code" });
    const codexTab = screen.getByRole("tab", { name: "Codex" });
    expect(claudeTab).toHaveAttribute("aria-selected", "true");
    expect(codexTab).toHaveTextContent(/^Codex$/);
    expect(codexTab).not.toHaveTextContent("0.167.0");
    expect(
      codexTab.querySelector('use[href="/harness-codex.svg#mark"]'),
    ).not.toBeNull();
    expect(screen.getByRole("tab", { name: "OpenCode" })).toHaveTextContent(
      /^OpenCode$/,
    );
    // A harness this computer lacks is not a tab; the footer summarizes it with Manage harnesses.
    expect(screen.queryByRole("tab", { name: "Missing" })).toBeNull();
    expect(screen.getByText("1 not installed")).toBeVisible();
    expect(
      screen.getByRole("button", { name: "Manage harnesses" }),
    ).toBeVisible();
    claudeTab.focus();
    fireEvent.keyDown(claudeTab, { key: "ArrowRight" });
    expect(codexTab).toHaveFocus();
    fireEvent.click(codexTab);
    expect(onSelectHarness).toHaveBeenCalledWith("codex");
  });

  it("shows a unified Select model list with a selected check, filter, and keyboard typeahead", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "astra", name: "Astra", contextWindow: 1_000_000 },
        { id: "luna", name: "Luna", contextWindow: 272_000 },
      ],
    });
    const onSelectModel = vi.fn();
    renderControls({
      selectedHarnessId: "codex",
      selectedModelId: "astra",
      onSelectModel,
    });
    expect(screen.queryByText("1M context")).toBeNull();
    const trigger = modelButton();
    const dialog = await openModelPopover();
    const list = screen.getByRole("listbox", { name: "Select model" });
    expect(dialog).toContainElement(screen.getByText("1M context"));
    expect(trigger).toHaveAttribute("aria-haspopup", "dialog");
    expect(trigger).toHaveAttribute("aria-controls", dialog.id);
    expect(list).toHaveAttribute("aria-label", "Select model");
    expect(within(list).getAllByRole("option")).toHaveLength(2);
    expect(
      screen.getByRole("textbox", { name: "Filter models" }),
    ).toBeVisible();
    expect(screen.queryByRole("option", { name: "Default" })).toBeNull();
    const astra = screen.getByRole("option", { name: "Astra" });
    const luna = screen.getByRole("option", { name: "Luna" });
    expect(astra).toHaveAttribute("aria-selected", "true");
    expect(
      astra.querySelector(".searchable-picker__selected-check"),
    ).not.toBeNull();
    expect(luna).toHaveAttribute("aria-selected", "false");
    expect(astra.textContent).toBe("Astra");
    expect(luna.textContent).toBe("Luna");
    astra.focus();
    fireEvent.keyDown(astra, { key: "l" });
    expect(luna).toHaveFocus();
    fireEvent.click(luna);
    expect(onSelectModel).toHaveBeenCalledExactlyOnceWith("luna");
    expect(screen.queryByRole("listbox", { name: "Select model" })).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it("uses the same popover surface for harness and model choices", async () => {
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "astra", name: "Astra" },
        { id: "luna", name: "Luna" },
      ],
      harnesses: [
        {
          id: "codex",
          name: "Codex",
          description: "",
          installState: "available",
          source: "builtIn",
          accountModelDiscovery: false,
          transport: "acp",
          bindingId: "codex-app-server",
        },
      ],
    });
    renderControls({ selectedHarnessId: "codex" });
    fireEvent.click(modelButton());
    expect(
      (await screen.findByRole("listbox", { name: "Select model" })).closest(
        ".menu-popover",
      ),
    ).toHaveClass("composer__popover");
    expect(
      screen.getByRole("tablist", { name: "Harness" }).closest(".menu-popover"),
    ).toHaveClass("composer__popover");
  });

  it("does not show a previous harness session model after selection changes", async () => {
    const sessionConfig = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "model",
          name: "Model",
          type: "select",
          currentValue: "claude-model",
          options: [{ value: "claude-model", name: "Claude Opus" }],
        },
      ],
    });
    if (!sessionConfig) throw new Error("session config did not decode");
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "codex-model", name: "Codex 6" },
        { id: "alternative", name: "Alternative model" },
      ],
      harnesses: [
        {
          id: "codex",
          name: "Codex",
          description: "Codex",
          installState: "available",
          source: "builtIn",
          accountModelDiscovery: false,
          transport: "acp",
          bindingId: "codex-app-server",
        },
      ],
    });
    renderControls({
      selectedHarnessId: "codex",
      selectedModelId: "codex-model",
      sessionHarnessId: "claude",
      sessionConfig,
    });
    expect(modelButton()).toHaveTextContent(/^Codex 6$/);
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).not.toHaveTextContent("Claude Opus");
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    expect(
      await screen.findByRole("option", { name: /Codex 6/ }),
    ).toBeVisible();
    expect(screen.queryByRole("option", { name: /Claude Opus/ })).toBeNull();
  });

  it("does not show session model or effort after selecting another model in the same harness", async () => {
    const sessionConfig = decodeSessionConfig({
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "model",
          name: "Model",
          type: "select",
          currentValue: "old",
          options: [{ value: "old", name: "Old Model" }],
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
    if (!sessionConfig) throw new Error("session config did not decode");
    useWorkbenchStore.setState({
      selectedHarnessId: "codex",
      models: [
        { id: "new", name: "New Model" },
        { id: "alternative", name: "Alternative model" },
      ],
      harnesses: [
        {
          id: "codex",
          name: "Codex",
          description: "",
          installState: "available",
          source: "builtIn",
          accountModelDiscovery: false,
          transport: "acp",
          bindingId: "codex-app-server",
        },
      ],
    });
    renderControls({
      selectedHarnessId: "codex",
      selectedModelId: "new",
      sessionHarnessId: "codex",
      sessionModelId: "old",
      sessionConfig,
    });
    expect(modelButton()).toHaveTextContent(/^New Model$/);
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).not.toHaveTextContent("Old Model");
    expect(
      screen.getByRole("button", { name: "Harness and model" }),
    ).not.toHaveTextContent("High");
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    expect(
      await screen.findByRole("option", { name: /New Model/ }),
    ).toBeVisible();
    expect(screen.queryByText("Old Model")).toBeNull();
    expect(screen.queryByText("High")).toBeNull();
    expect(noEffortRow()).toBeNull();
  });

  it("replaces the hard-coded chip with the live persisted mode", async () => {
    renderControls();
    await openOptions();
    expect(screen.queryByText("Read-only policy")).toBeNull();
    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).toHaveTextContent("Read-only");
  });

  it("reflects a different persisted mode", async () => {
    useSessionAccessModeStore.setState({
      modes: { fixture: "workspaceWrite" },
    });
    renderControls();
    await openOptions();
    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).toHaveTextContent("Workspace edits");
  });

  it("applies a chosen mode to this chat, leaving the harness default", async () => {
    chatAccess.set.mockResolvedValue(undefined);
    const save = vi.spyOn(
      getWorkbenchPorts().settings,
      "setSessionAccessModes",
    );
    renderControls({ sessionConfig: liveSession });
    await openOptions();
    fireEvent.click(screen.getByRole("button", { name: "Access options" }));
    fireEvent.click(
      await screen.findByRole("menuitemradio", { name: "Workspace edits" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Switch access" }));
    await waitFor(() =>
      expect(chatAccess.set).toHaveBeenCalledWith(
        "session-1",
        "workspaceWrite",
      ),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Access options" }),
      ).toHaveTextContent("Workspace edits"),
    );
    expect(save).not.toHaveBeenCalled();
    expect(useSessionAccessModeStore.getState().modes["fixture"]).toBe(
      DEFAULT_SESSION_ACCESS_MODE,
    );
  });

  it("states when the chosen mode takes effect", async () => {
    renderControls({ sessionConfig: liveSession });
    await openOptions();
    fireEvent.click(screen.getByRole("button", { name: "Access options" }));
    expect(
      screen.getByText(/Applies to this chat from your next message./),
    ).toBeInTheDocument();
  });

  it("omits Ask when native policies do not admit it", async () => {
    renderControls();
    fireEvent.click(screen.getByRole("button", { name: "Access options" }));
    expect(
      screen.queryByRole("menuitemradio", { name: "Ask each time" }),
    ).toBeNull();
  });

  it("admits Ask only from the native policy capabilities", async () => {
    useWorkbenchStore.setState((state) => ({
      harnesses: state.harnesses.map((harness) => ({
        ...harness,
        accessModes: [
          {
            id: "ask",
            label: "Ask each time",
            description:
              "Review each permission request; no filesystem sandbox.",
          },
        ],
      })),
    }));
    renderControls();
    fireEvent.click(screen.getByRole("button", { name: "Access options" }));
    const ask = await screen.findByRole("menuitemradio", {
      name: "Ask each time",
    });
    expect(ask).toBeEnabled();
    expect(ask).toHaveAccessibleDescription(
      "Review each permission request; no filesystem sandbox.",
    );
    expect(
      screen.queryByRole("menuitemradio", { name: "Read-only" }),
    ).toBeNull();
  });

  it("hides the picker without an available binding", async () => {
    renderControls({ availableBinding: false });
    await openOptions();
    expect(screen.queryByRole("button", { name: "Access options" })).toBeNull();
  });

  it("is not actionable before the persisted mode has been restored", async () => {
    useSessionAccessModeStore.setState({ ready: false });
    renderControls();
    await openOptions();
    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).toBeDisabled();
  });

  it("surfaces a save failure instead of silently reverting", async () => {
    chatAccess.set.mockRejectedValue(new Error("nope"));
    renderControls({ sessionConfig: liveSession });
    await openOptions();
    fireEvent.click(screen.getByRole("button", { name: "Access options" }));
    fireEvent.click(
      await screen.findByRole("menuitemradio", { name: "Workspace edits" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Switch access" }));

    await waitFor(() =>
      expect(screen.getByRole("alert")).toHaveTextContent(
        "This chat's access could not be changed. Try again.",
      ),
    );
    expect(
      screen.getByRole("button", { name: "Access options" }),
    ).toHaveTextContent("Read-only");
  });
});

it("keeps the send binding's access modes when switching between Access and Add", async () => {
  useWorkbenchStore.setState({
    harnesses: [
      ...useWorkbenchStore.getState().harnesses,
      {
        id: "other",
        name: "Other",
        description: "ACP",
        accountModelDiscovery: false,
        source: "builtIn",
        transport: "acp",
        installState: "available",
        bindingId: "other-binding",
        accessModes: [
          {
            id: "ask",
            label: "Ask each time",
            description: "Review requests.",
            fallback: true,
          },
        ],
      },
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
