import {
  act,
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
import { preloadSearchablePicker } from "../../../ui/searchablePickerLoad";

import { resetHarnessModelCache } from "../../harness/state/harnessModelCache";
import { useChatAccessStore } from "../state/sessionAccessActions";
import { useSessionAccessModeStore } from "../../../shared/state/sessionAccessModeStore";
import { useWorkbenchStore } from "../../../app/store";
import { decodeSessionConfig } from "../../../domain/acp/acpSessionConfig";
import { DEFAULT_SESSION_ACCESS_MODE } from "../../../domain/sessionAccessMode";
import {
  getWorkbenchPorts,
  resetWorkbenchPortsForTests,
} from "../../../ports/workbenchRuntime";
import { ChatHarnessControls } from "./ChatHarnessControls";
import { harness as makeHarness } from "../../../test/__tests__/factories";

beforeAll(() => preloadSearchablePicker());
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

// The thinking level shows on the unified button and is changed inline in its popover.
const modelButton = () =>
  screen.getByRole("button", { name: "Harness and model" });
const shownEffort = () =>
  modelButton().querySelector(".composer__model-effort")?.textContent ?? null;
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
          makeHarness({
            id: "access-test",
            name,
            description: "",
            bindingId: "fixture",
          }),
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
