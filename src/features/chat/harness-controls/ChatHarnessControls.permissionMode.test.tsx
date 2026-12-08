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

import {
  harnessModelIdentity,
  rememberHarnessModels,
  resetHarnessModelCache,
} from "../../harness/state/harnessModelCache";
import { useChatAccessStore } from "../state/sessionAccessActions";
import { useSessionAccessModeStore } from "../../../shared/state/sessionAccessModeStore";
import { useWorkbenchStore } from "../../../app/store";
import { decodeSessionConfig } from "../../../domain/acp/acpSessionConfig";
import { DEFAULT_SESSION_ACCESS_MODE } from "../../../domain/sessionAccessMode";
import {
  getWorkbenchPorts,
  resetWorkbenchPortsForTests,
} from "../../../ports/workbenchRuntime";
import { PickerOption } from "../../../ui/PickerOption";
import { ChatHarnessControls } from "./ChatHarnessControls";
import {
  harness as makeHarness,
  chatTab,
} from "../../../test/__tests__/factories";

beforeAll(async () => {
  await preloadSearchablePicker();
  await Promise.all([
    import("../commands/ComposerSectionMenu"),
    import("../home/ProjectScopeChip"),
  ]);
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
const effortRow = () =>
  screen.findByRole("radiogroup", { name: "Thinking effort" });
const noEffortRow = () =>
  screen.queryByRole("radiogroup", { name: "Thinking effort" });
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
    const tabs = [chatTab("chat-alpha")];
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
    const project = await screen.findByRole("menuitem", {
      name: "Work in a project",
    });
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
    const project = await screen.findByRole("menuitem", {
      name: "Work in a project",
    });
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
        makeHarness({
          id: "claude",
          name: "Claude Code",
          description: "",
          bindingId: "claude-agent-acp",
        }),
        makeHarness({ id: "codex", name: "Codex", description: "" }),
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
        makeHarness({
          id: "claude-code",
          brand: "claude",
          name: "Claude Code",
          description: "",
          bindingId: "claude-agent-acp",
        }),
        makeHarness({
          id: "pi",
          brand: "pi",
          name: "Pi",
          description: "",
          bindingId: "pi-acp",
        }),
        makeHarness({
          id: "pi-helper",
          name: "Pi helper",
          description: "",
          source: "custom",
          bindingId: "pi-helper-acp",
        }),
        makeHarness({
          id: "codex",
          brand: "codex",
          name: "Codex",
          description: "",
        }),
        makeHarness({
          id: "opencode",
          brand: "opencode",
          name: "OpenCode",
          description: "",
          bindingId: "opencode-acp",
        }),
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
    const claude = makeHarness({
      id: "claude-code",
      brand: "claude" as const,
      name: "Claude Code",
      description: "",
      bindingId: "claude-agent-acp",
    });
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
      harnesses: [makeHarness({ id: "codex", name: "Codex", description: "" })],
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
        makeHarness({ id: "codex", name: "Codex", description: "Codex" }),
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
      harnesses: [makeHarness({ id: "codex", name: "Codex", description: "" })],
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
