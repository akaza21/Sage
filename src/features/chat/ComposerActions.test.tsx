import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import type { ComponentProps } from "react";
import { useWorkbenchStore } from "../../app/store";
import { decodeSessionConfig } from "../../domain/acpSessionConfig";
import { ChatHarnessControls } from "./ChatHarnessControls";
import { preloadSearchablePicker } from "../../ui/searchablePickerLoad";

beforeAll(() => preloadSearchablePicker());

const initial = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(initial, true);
});

async function renderActions(
  modes = true,
  overrides: Partial<ComponentProps<typeof ChatHarnessControls>> = {},
) {
  const setMode = vi.fn().mockResolvedValue(undefined);
  const controls = (
    <ChatHarnessControls
      availableBinding
      canPrompt
      modelLabelScope="chat-a"
      sessionHarnessId="fixture"
      sessionModelId={null}
      selectedHarnessId="fixture"
      selectedModelId={null}
      projectName={null}
      turnBusy={false}
      modePending={false}
      modeError={null}
      focused
      sessionConfig={decodeSessionConfig({
        sageAgentSessionId: "session-a",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: modes
          ? {
              currentModeId: "build",
              availableModes: [
                { id: "build", name: "Build" },
                { id: "plan-wire", name: "Plan" },
              ],
            }
          : null,
        configOptions: [],
      })}
      onSetSessionMode={setMode}
      onSetSessionConfigOption={vi.fn()}
      onSelectHarness={vi.fn()}
      onSelectModel={vi.fn()}
      onModeRemoved={vi.fn()}
      {...overrides}
    />
  );
  const view = render(controls);
  const trigger = screen.queryByRole("button", { name: "Composer options" })!;
  if (trigger && !trigger.hasAttribute("disabled")) {
    fireEvent.click(trigger);
    await screen.findByRole("menu", { name: "Composer options menu" });
  }
  return {
    ...view,
    trigger,
    setMode,
    rerenderActions: (
      next: Partial<ComponentProps<typeof ChatHarnessControls>>,
    ) => view.rerender(<ChatHarnessControls {...controls.props} {...next} />),
  };
}

it("renders Auto-compact with the shared label and description structure", async () => {
  await renderActions(false, {
    sessionConfig: decodeSessionConfig({
      sageAgentSessionId: "session-a",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "compact",
          name: "Auto-compact",
          description: "Automatically compact context when it fills",
          type: "boolean",
          currentValue: true,
        },
      ],
    }),
    addActions: { onCompact: () => {} },
  });
  const toggle = screen.getByRole("menuitemcheckbox", {
    name: "Session auto-compact",
  });
  const sibling = screen.getByRole("menuitem", {
    name: "Compact context",
  });
  const description = within(toggle).getByText(
    "Automatically compact context when it fills",
  );
  const siblingDescription = within(sibling).getByText(
    "Summarize earlier turns to free context",
  );
  expect(toggle.className).toBe(sibling.className);
  expect(description.tagName).toBe(siblingDescription.tagName);
  expect(description.className).toBe(siblingDescription.className);
  expect(description.getAttribute("role")).toBe(
    siblingDescription.getAttribute("role"),
  );
  expect(description.parentElement).toBe(toggle);
  expect(toggle).toHaveAccessibleDescription(description.textContent!);
  expect(toggle).toHaveAttribute("aria-checked", "true");
});

it("lists every advertised mode, including one whose id is default", async () => {
  const setMode = vi.fn().mockResolvedValue(undefined);
  await renderActions(true, {
    sessionConfig: decodeSessionConfig({
      sageAgentSessionId: "session-a",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: {
        currentModeId: "default",
        availableModes: [
          { id: "default", name: "Default" },
          { id: "plan", name: "Plan" },
        ],
      },
      configOptions: [],
    }),
    onSetSessionMode: setMode,
  });
  const menu = screen.getByRole("menu", { name: "Composer options menu" });
  expect(
    within(menu).getByRole("group", { name: "Model and access" }),
  ).toBeVisible();
  expect(
    within(menu)
      .getAllByRole("menuitemradio")
      .map((item) => item.getAttribute("aria-label")),
  ).toEqual(["Default", "Plan mode"]);
  expect(
    within(menu).getByRole("menuitemradio", { name: "Default" }),
  ).toHaveAttribute("aria-checked", "true");
  const plan = within(menu).getByRole("menuitemradio", { name: "Plan mode" });
  expect(plan).toHaveAttribute("aria-checked", "false");
  expect(plan).toHaveAccessibleDescription("Turn plan mode on");
  fireEvent.click(plan);
  expect(setMode).toHaveBeenCalledExactlyOnceWith("plan");
});

it("selects an advertised session mode directly in the Add menu", async () => {
  const { trigger, setMode } = await renderActions();
  const menu = screen.getByRole("menu", { name: "Composer options menu" });
  expect(within(menu).queryByRole("combobox")).toBeNull();
  expect(within(menu).queryByRole("menuitemcheckbox")).toBeNull();
  const build = within(menu).getByRole("menuitemradio", { name: "Build" });
  const plan = within(menu).getByRole("menuitemradio", { name: "Plan mode" });
  expect(build).toHaveAttribute("aria-checked", "true");
  expect(build).not.toHaveAttribute("aria-description");
  expect(plan).toHaveAccessibleDescription("Turn plan mode on");
  expect(build).toHaveFocus();
  fireEvent.keyDown(menu, { key: "End" });
  expect(plan).toHaveFocus();
  fireEvent.keyDown(menu, { key: "Home" });
  expect(build).toHaveFocus();
  fireEvent.keyDown(menu, { key: "ArrowDown" });
  expect(plan).toHaveFocus();
  fireEvent.click(plan);
  expect(setMode).toHaveBeenCalledExactlyOnceWith("plan-wire");
  expect(screen.queryByRole("menu")).toBeNull();
  expect(trigger).toHaveFocus();
});

it("describes Plan mode as on when selected", async () => {
  await renderActions(true, {
    sessionConfig: decodeSessionConfig({
      sageAgentSessionId: "session-a",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: {
        currentModeId: "plan",
        availableModes: [{ id: "plan", name: "Plan" }],
      },
      configOptions: [],
    }),
  });
  expect(
    screen.getByRole("menuitemradio", { name: "Plan mode" }),
  ).toHaveAccessibleDescription("Plan mode is on");
});

it("sends nothing when the current mode is chosen again", async () => {
  const setMode = vi.fn().mockResolvedValue(undefined);
  const { trigger } = await renderActions(true, {
    sessionConfig: decodeSessionConfig({
      sageAgentSessionId: "session-a",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: {
        currentModeId: "plan",
        availableModes: [
          { id: "default", name: "Default" },
          { id: "plan", name: "Plan" },
        ],
      },
      configOptions: [],
    }),
    onSetSessionMode: setMode,
  });
  const plan = screen.getByRole("menuitemradio", { name: "Plan mode" });
  expect(plan).toHaveAttribute("aria-checked", "true");
  fireEvent.click(plan);
  expect(setMode).not.toHaveBeenCalled();
  expect(screen.queryByRole("menu")).toBeNull();
  fireEvent.click(trigger);
  fireEvent.click(screen.getByRole("menuitemradio", { name: "Default" }));
  expect(setMode).toHaveBeenCalledExactlyOnceWith("default");
});

it("leaves a non-Plan mode only by choosing another advertised mode", async () => {
  const setMode = vi.fn().mockResolvedValue(undefined);
  const { trigger } = await renderActions(true, {
    sessionConfig: decodeSessionConfig({
      sageAgentSessionId: "session-a",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: {
        currentModeId: "ask",
        availableModes: [
          { id: "manual", name: "Manual" },
          { id: "ask", name: "Ask" },
        ],
      },
      configOptions: [],
    }),
    onSetSessionMode: setMode,
  });
  fireEvent.click(screen.getByRole("menuitemradio", { name: "Ask" }));
  expect(setMode).not.toHaveBeenCalled();
  fireEvent.click(trigger);
  fireEvent.click(screen.getByRole("menuitemradio", { name: "Manual" }));
  expect(setMode).toHaveBeenCalledExactlyOnceWith("manual");
});

it("does not enable Add for effort alone while its trigger is visible", async () => {
  await renderActions(false, {
    sessionConfig: decodeSessionConfig({
      sageAgentSessionId: "session-a",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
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
  expect(
    screen.queryByRole("button", { name: "Composer options" }),
  ).toBeDisabled();
  expect(screen.queryByRole("menuitem", { name: "Thinking level" })).toBeNull();
});

it("keeps configuration choices on the same surface and project selection in Add", async () => {
  const setConfig = vi.fn().mockResolvedValue(undefined);
  useWorkbenchStore.setState({
    project: { id: "a", name: "A", roots: [] },
    projects: [{ id: "a", name: "A", rootCount: 0, lastOpenedAt: 1 }],
  });
  const { trigger } = await renderActions(false, {
    projectName: "A",
    onSetSessionConfigOption: setConfig,
    sessionConfig: decodeSessionConfig({
      sageAgentSessionId: "session-a",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        {
          id: "speed",
          name: "Speed",
          type: "select",
          currentValue: "fast",
          options: [
            { value: "fast", name: "Fast" },
            { value: "slow", name: "Careful" },
          ],
        },
      ],
    }),
  });
  const menu = screen.getByRole("menu", { name: "Composer options menu" });
  fireEvent.click(
    within(menu).getByRole("menuitemradio", { name: "Speed: Careful" }),
  );
  expect(setConfig).toHaveBeenCalledExactlyOnceWith("speed", { value: "slow" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(trigger).toHaveFocus();
  expect(screen.queryByRole("button", { name: "Project: A" })).toBeNull();
  fireEvent.click(trigger);
  const project = await screen.findByRole("menuitem", {
    name: "Work in a project",
  });
  expect(project).toHaveAccessibleDescription("A");
  expect(project).toHaveTextContent(
    "Work in a projectChoose project for this chat",
  );
  fireEvent.click(project);
  expect(
    await screen.findByRole("listbox", { name: "Work in a project" }),
  ).toBeInTheDocument();
});

it.each([
  ["ArrowDown", "Goal", "ArrowUp"],
  ["ArrowUp", "Attach", "ArrowDown"],
])(
  "keeps project selection closed while %s moves between Add items",
  async (key, sibling, returnKey) => {
    useWorkbenchStore.setState({
      projects: [{ id: "a", name: "A", rootCount: 0, lastOpenedAt: 1 }],
    });
    await renderActions(true, {
      projectName: "A",
      addActions: { onAttachFiles: vi.fn(), onOpenGoal: vi.fn() },
    });
    const project = await screen.findByRole("menuitem", {
      name: "Work in a project",
    });
    project.focus();
    fireEvent.keyDown(project, { key });
    expect(screen.getByRole("menuitem", { name: sibling })).toHaveFocus();
    expect(project).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("listbox")).toBeNull();

    fireEvent.keyDown(document.activeElement!, { key: returnKey });
    expect(project).toHaveFocus();
    fireEvent.keyDown(project, { key: "ArrowRight" });
    expect(
      await screen.findByRole("listbox", { name: "Work in a project" }),
    ).toBeVisible();
    expect(
      screen.getByRole("combobox", { name: "Work in a project" }),
    ).toHaveFocus();
  },
);

it.each([false, true])(
  "closes Add and restores focus after changing a boolean from %s",
  async (currentValue) => {
    const setConfig = vi.fn().mockResolvedValue(undefined);
    const { trigger } = await renderActions(false, {
      onSetSessionConfigOption: setConfig,
      sessionConfig: decodeSessionConfig({
        sageAgentSessionId: "session-a",
        runtimeEpoch: "1",
        configRevision: "1",
        modes: null,
        configOptions: [
          { id: "flag", name: "Flag", type: "boolean", currentValue },
        ],
      }),
    });
    fireEvent.click(
      screen.getByRole("menuitemcheckbox", { name: "Session flag" }),
    );
    expect(setConfig).toHaveBeenCalledExactlyOnceWith("flag", {
      type: "boolean",
      value: !currentValue,
    });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(trigger).toHaveFocus();
  },
);

it("gives Add a header and icon rows with truthful one-line Plan and Goal descriptions", async () => {
  const onOpenGoal = vi.fn();
  await renderActions(true, { addActions: { onOpenGoal } });
  const menu = screen.getByRole("menu", { name: "Composer options menu" });
  expect(within(menu).getByText("Session", { exact: true })).toBeVisible();
  expect(
    within(menu).getByText("Model and access", { exact: true }),
  ).toBeVisible();
  expect(within(menu).queryByText("Session mode")).toBeNull();
  const plan = within(menu).getByRole("menuitemradio", { name: "Plan mode" });
  expect(plan).toHaveAccessibleDescription("Turn plan mode on");
  expect(plan.querySelector('svg[aria-hidden="true"]')).not.toBeNull();
  const goal = within(menu).getByRole("menuitem", { name: "Goal" });
  expect(goal).toHaveAccessibleDescription("Set a goal to keep pursuing");
  expect(goal.querySelector('svg[aria-hidden="true"]')).not.toBeNull();
  fireEvent.click(goal);
  expect(onOpenGoal).toHaveBeenCalledOnce();
  expect(screen.queryByRole("menu")).toBeNull();
});

it.each(["mode", "config"])(
  "announces pending and failed %s changes outside Add, even after dismissal",
  async (kind) => {
    const { trigger } = await renderActions(kind === "mode", {
      modePending: true,
      modeError: "Session settings refused",
      ...(kind === "config"
        ? {
            sessionConfig: decodeSessionConfig({
              sageAgentSessionId: "session-a",
              runtimeEpoch: "1",
              configRevision: "1",
              modes: null,
              configOptions: [
                {
                  id: "flag",
                  name: "Flag",
                  type: "boolean",
                  currentValue: false,
                },
              ],
            }),
          }
        : {}),
    });
    const menu = screen.getByRole("menu", { name: "Composer options menu" });
    const status = screen.getByRole("status");
    const error = screen.getByRole("alert");
    expect(status).toHaveTextContent("Changing session settings");
    expect(error).toHaveTextContent("Session settings refused");
    expect(menu).not.toContainElement(status);
    expect(menu).not.toContainElement(error);
    fireEvent.keyDown(menu, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(status).toBeVisible();
    expect(error).toBeVisible();
    expect(trigger).toHaveFocus();
  },
);

it("keeps Add and Harness mutually exclusive and restores plus focus on Escape", async () => {
  const { trigger } = await renderActions();
  const harness = screen.getByRole("button", { name: "Harness and model" });
  fireEvent.click(harness);
  expect(
    screen.queryByRole("menu", { name: "Composer options menu" }),
  ).toBeNull();
  expect(
    await screen.findByRole("dialog", { name: "Harness and model" }),
  ).toBeInTheDocument();
  fireEvent.click(trigger);
  expect(
    screen.queryByRole("dialog", { name: "Harness and model" }),
  ).toBeNull();
  const menu = screen.getByRole("menu", { name: "Composer options menu" });
  fireEvent.keyDown(menu, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(trigger).toHaveFocus();
});

it("disables Add instead of opening an empty capability menu", async () => {
  const { trigger } = await renderActions(false);
  expect(trigger).toBeDisabled();
  expect(screen.queryByRole("menu")).toBeNull();
});

it("keeps Add open when a sibling Chat disables only project switching", async () => {
  useWorkbenchStore.setState({
    projects: [{ id: "a", name: "A", rootCount: 0, lastOpenedAt: 1 }],
    chatUiById: { peer: { sending: true } } as never,
  });
  await renderActions(true, { projectName: "A" });
  await waitFor(() =>
    expect(
      screen.getByRole("menu", { name: "Composer options menu" }),
    ).toBeVisible(),
  );
  expect(
    screen.getByRole("menuitem", { name: "Work in a project" }),
  ).toBeDisabled();
  expect(screen.getByRole("menuitemradio", { name: "Build" })).toHaveFocus();
});

it.each(["files", "goal", "config"])(
  "dismisses Add when its focused %s action is withdrawn",
  async (kind) => {
    const onModeRemoved = vi.fn();
    const config = decodeSessionConfig({
      sageAgentSessionId: "session-a",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      configOptions: [
        { id: "flag", name: "Flag", type: "boolean", currentValue: false },
      ],
    });
    const { rerenderActions } = await renderActions(false, {
      onModeRemoved,
      ...(kind === "files"
        ? { addActions: { onAttachFiles: vi.fn() } }
        : kind === "goal"
          ? { addActions: { onOpenGoal: vi.fn() } }
          : { sessionConfig: config }),
    });
    expect(document.activeElement).not.toBe(document.body);
    rerenderActions({
      addActions: {},
      sessionConfig: null,
    });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(onModeRemoved).toHaveBeenCalledOnce();
  },
);

it.each(["Claude", "Codex", "Pi", "OpenCode", "OMP"])(
  "omits unsupported Add actions for %s rather than inferring from its name",
  async (name) => {
    useWorkbenchStore.setState({
      harnesses: [
        {
          id: "fixture",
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
    const { trigger } = await renderActions(false);
    expect(trigger).toBeDisabled();
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.queryByRole("menuitemradio")).toBeNull();
    for (const action of [
      "Attach",
      "Work in a project",
      "Goal",
      "Plan mode",
      "Plugins",
    ]) {
      expect(screen.queryByText(action, { exact: true })).toBeNull();
    }
  },
);
