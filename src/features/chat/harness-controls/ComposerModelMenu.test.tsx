import { useState } from "react";
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../../../app/store";
import type { AcpSessionConfig } from "../../../domain/acp/acpSessionConfig";
import type { HarnessDefinition } from "../../../domain/harness";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { useAgentSettingsState } from "../../../shared/state/agentSettingsState";
import { ChatHarnessControls } from "./ChatHarnessControls";
import { harness } from "../../../test/__tests__/factories";

const initialStore = useWorkbenchStore.getState();

const claude: HarnessDefinition = harness({
  id: "claude",
  name: "Claude Code",
  description: "",
  brand: "claude",
  bindingId: "claude-binding",
});

const codex: HarnessDefinition = harness({
  id: "codex",
  name: "Codex",
  description: "",
  brand: "codex",
  bindingId: "codex-binding",
});

const unavailableHarness: HarnessDefinition = harness({
  id: "broken",
  name: "Broken Harness",
  description: "",
  installState: "unavailable",
  bindingId: null,
  unavailableReason: null,
});

const missingHarness: HarnessDefinition = harness({
  id: "opencode",
  name: "OpenCode",
  description: "",
  installState: "notInstalled",
  bindingId: null,
});

const modelsByHarness: Record<string, typeof initialStore.models> = {
  claude: [
    {
      id: "claude-opus-4-6",
      name: "Claude Opus 4.6",
      isDefault: true,
      effortLevels: ["low", "medium", "high", "max"],
    },
    {
      id: "claude-haiku-4-5",
      name: "Claude Haiku 4.5",
    },
  ],
  codex: [
    {
      id: "gpt-5.4",
      name: "GPT-5.4",
      isDefault: true,
      effortLevels: ["low", "medium", "high"],
    },
    {
      id: "gpt-5.3-codex",
      name: "GPT-5.3 Codex",
    },
  ],
};

afterEach(() => {
  useAgentSettingsState.getState().close();
  useWorkbenchStore.setState(initialStore, true);
});

describe("Unified Harness + Model + Effort picker", () => {
  it("renders one unified pill, switches harness inside the popover to derive models, filters models, and toggles draft effort pills", async () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Alpha", roots: [] },
      projectTransitioning: false,
      harnesses: [claude, codex, unavailableHarness, missingHarness],
      selectedHarnessId: "claude",
      models: modelsByHarness.claude,
      harnessDiscoveryPhase: "ready",
    });

    const onEffortChange = vi.fn();
    function DraftFixture() {
      const [harnessId, setHarnessId] = useState("claude");
      const [modelId, setModelId] = useState<string | null>("claude-opus-4-6");
      const [effort, setEffort] = useState<string | null>("high");
      return (
        <ChatHarnessControls
          availableBinding
          canPrompt
          modelLabelScope="project-a/draft"
          draftPickers={{
            access: null,
            effort,
            onAccessChange: () => {},
            onEffortChange: (next) => {
              setEffort(next);
              onEffortChange(next);
            },
          }}
          sessionHarnessId={null}
          sessionModelId={null}
          selectedHarnessId={harnessId}
          selectedModelId={modelId}
          projectName={null}
          turnBusy={false}
          sessionConfig={null}
          modePending={false}
          modeError={null}
          focused={false}
          onSetSessionMode={async () => {}}
          onSetSessionConfigOption={async () => {}}
          onSelectHarness={async (nextHarness) => {
            setHarnessId(nextHarness);
            const nextModels = modelsByHarness[nextHarness] ?? [];
            useWorkbenchStore.setState({
              selectedHarnessId: nextHarness,
              models: nextModels,
            });
            setModelId(nextModels[0]?.id ?? null);
          }}
          onSelectModel={setModelId}
          onModeRemoved={() => {}}
        />
      );
    }

    render(<DraftFixture />);

    expect(screen.queryByRole("button", { name: "Harness" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Model" })).toBeNull();
    const trigger = screen.getByRole("button", { name: "Harness and model" });
    expect(trigger).toHaveTextContent("Claude Opus 4.6");
    await waitFor(() => expect(trigger).toHaveTextContent("High"));

    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    const tablist = within(dialog).getByRole("tablist", { name: "Harness" });
    const claudeTab = within(tablist).getByRole("tab", { name: "Claude Code" });
    const codexTab = within(tablist).getByRole("tab", { name: "Codex" });
    expect(claudeTab).toHaveAttribute("aria-selected", "true");
    expect(codexTab).toHaveAttribute("aria-selected", "false");

    // Keyboard arrow navigation in the harness strip
    claudeTab.focus();
    fireEvent.keyDown(tablist, { key: "ArrowRight" });
    expect(codexTab).toHaveFocus();

    // Footer summarizes unavailable & not-installed harnesses
    expect(
      within(dialog).getByText("1 harness unavailable · 1 not installed"),
    ).toBeVisible();

    // Filter models within Claude
    const filter = within(dialog).getByRole("textbox", {
      name: "Filter models",
    });
    fireEvent.change(filter, { target: { value: "haiku" } });
    expect(
      within(dialog).getByRole("option", { name: "Claude Haiku 4.5" }),
    ).toBeVisible();
    expect(
      within(dialog).queryByRole("option", { name: "Claude Opus 4.6" }),
    ).toBeNull();

    // Switching harness inside popover keeps popover open, clears filter, and derives Codex models
    fireEvent.click(codexTab);
    await waitFor(() =>
      expect(
        within(dialog).getByRole("option", { name: "GPT-5.4" }),
      ).toBeVisible(),
    );
    expect(filter).toHaveValue("");
    expect(
      within(dialog).getByRole("option", { name: "GPT-5.3 Codex" }),
    ).toBeVisible();

    // Inline thinking effort pills are shown for GPT-5.4 and update live
    const effortGroup = within(dialog).getByRole("radiogroup", {
      name: "Thinking effort",
    });
    const medPill = within(effortGroup).getByRole("radio", { name: "Medium" });
    fireEvent.click(medPill);
    expect(onEffortChange).toHaveBeenCalledWith("medium");
    expect(medPill).toHaveAttribute("aria-checked", "true");
    expect(trigger).toHaveTextContent("Medium");

    // Picking a model without effort levels closes the popover; reopening hides effort section
    fireEvent.click(
      within(dialog).getByRole("option", { name: "GPT-5.3 Codex" }),
    );
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(trigger).toHaveTextContent("GPT-5.3 Codex");

    fireEvent.click(trigger);
    const reopened = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    expect(
      within(reopened).queryByRole("radiogroup", { name: "Thinking effort" }),
    ).toBeNull();
  });

  it("supports Refresh harnesses, Manage harnesses, and mid-turn model switching with locked harness tabs", async () => {
    const refreshSpy = vi
      .spyOn(getWorkbenchPorts().agent, "refreshHarnesses")
      .mockResolvedValue({
        harnesses: [claude, codex],
        selectedHarnessId: "claude",
      } as never);
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Alpha", roots: [] },
      projectTransitioning: false,
      harnesses: [claude, codex, missingHarness],
      selectedHarnessId: "claude",
      models: modelsByHarness.claude,
      harnessDiscoveryPhase: "ready",
    });

    const sessionConfig: AcpSessionConfig = {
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
          currentValue: "claude-opus-4-6",
          options: [
            { value: "claude-opus-4-6", name: "Claude Opus 4.6" },
            { value: "claude-haiku-4-5", name: "Claude Haiku 4.5" },
          ],
        },
        {
          id: "effort",
          name: "Thinking effort",
          category: "thought_level",
          type: "select",
          currentValue: "high",
          options: [
            { value: "low", name: "Low" },
            { value: "high", name: "High" },
          ],
        },
      ],
    };
    const onSetSessionConfigOption = vi.fn().mockResolvedValue(undefined);
    const onSelectHarness = vi.fn().mockResolvedValue(undefined);

    const { rerender } = render(
      <ChatHarnessControls
        availableBinding
        canPrompt
        modelLabelScope="project-a/chat-a/session-1"
        sessionHarnessId="claude"
        sessionModelId="claude-opus-4-6"
        selectedHarnessId="claude"
        selectedModelId="claude-opus-4-6"
        projectName={null}
        turnBusy={false}
        modelChangeDuringTurn
        sessionConfig={sessionConfig}
        modePending={false}
        modeError={null}
        focused={false}
        onSetSessionMode={async () => {}}
        onSetSessionConfigOption={onSetSessionConfigOption}
        onSelectHarness={onSelectHarness}
        onSelectModel={() => {}}
        onModeRemoved={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    fireEvent.click(
      within(dialog).getByRole("button", { name: "Refresh harnesses" }),
    );
    await waitFor(() => expect(refreshSpy).toHaveBeenCalledTimes(1));

    fireEvent.click(
      within(dialog).getByRole("button", { name: "Manage harnesses" }),
    );
    expect(useAgentSettingsState.getState().page).toBe("Harnesses");
    expect(screen.queryByRole("dialog")).toBeNull();

    // Mid-turn with modelChangeDuringTurn: harness tabs are disabled, models & effort work
    rerender(
      <ChatHarnessControls
        availableBinding
        canPrompt
        modelLabelScope="project-a/chat-a/session-1"
        sessionHarnessId="claude"
        sessionModelId="claude-opus-4-6"
        selectedHarnessId="claude"
        selectedModelId="claude-opus-4-6"
        projectName={null}
        turnBusy
        modelChangeDuringTurn
        sessionConfig={sessionConfig}
        modePending={false}
        modeError={null}
        focused={false}
        onSetSessionMode={async () => {}}
        onSetSessionConfigOption={onSetSessionConfigOption}
        onSelectHarness={onSelectHarness}
        onSelectModel={() => {}}
        onModeRemoved={() => {}}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    const midTurnDialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    expect(
      within(midTurnDialog).getByRole("tab", { name: "Codex" }),
    ).toBeDisabled();
    fireEvent.click(within(midTurnDialog).getByRole("radio", { name: "Low" }));
    expect(onSetSessionConfigOption).toHaveBeenCalledWith("effort", {
      value: "low",
    });
    fireEvent.click(
      within(midTurnDialog).getByRole("option", { name: "Claude Haiku 4.5" }),
    );
    expect(onSetSessionConfigOption).toHaveBeenCalledWith("model", {
      value: "claude-haiku-4-5",
    });
    expect(screen.getByRole("status")).toHaveTextContent(
      "Applies after this turn",
    );
  });

  it("sorts visible harness tabs alphabetically and persists starred models without selecting", async () => {
    const piHarness: HarnessDefinition = {
      ...codex,
      id: "pi",
      name: "Pi",
      bindingId: "pi-rpc",
      brand: "pi",
    };
    const openCodeHarness: HarnessDefinition = {
      ...codex,
      id: "opencode",
      name: "OpenCode",
      bindingId: "opencode-acp",
      brand: "opencode",
    };
    const { visibleTabHarnesses } = await import("./ComposerModelMenu");
    const tabs = visibleTabHarnesses(
      [piHarness, codex, openCodeHarness, claude],
      null,
    );
    expect(tabs.map((h) => h.name)).toEqual([
      "Claude Code",
      "Codex",
      "OpenCode",
      "Pi",
    ]);

    const onSelectModel = vi.fn().mockResolvedValue(undefined);
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Alpha", roots: [] },
      harnesses: [piHarness, codex, openCodeHarness, claude],
      selectedHarnessId: "claude",
      models: modelsByHarness.claude,
      harnessDiscoveryPhase: "ready",
    });

    render(
      <ChatHarnessControls
        availableBinding
        canPrompt
        modelLabelScope="project-a/chat-a"
        selectedHarnessId="claude"
        selectedModelId="claude-opus-4-6"
        projectName={null}
        turnBusy={false}
        modelChangeDuringTurn={false}
        sessionConfig={null}
        modePending={false}
        modeError={null}
        focused={false}
        onSetSessionMode={async () => {}}
        onSetSessionConfigOption={async () => {}}
        onSelectHarness={async () => {}}
        onSelectModel={onSelectModel}
        onModeRemoved={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    expect(
      within(dialog)
        .getAllByRole("tab")
        .map((tab) => tab.textContent?.trim()),
    ).toEqual(["Starred", "Claude Code", "Codex", "OpenCode", "Pi"]);

    fireEvent.click(
      within(dialog).getByRole("button", { name: "Star Claude Haiku 4.5" }),
    );
    expect(onSelectModel).not.toHaveBeenCalled();
    expect(
      screen.getByRole("dialog", { name: "Harness and model" }),
    ).toBeVisible();
    const starredGroup = within(dialog).getByRole("group", { name: "Starred" });
    expect(
      within(starredGroup).getByRole("option", { name: "Claude Haiku 4.5" }),
    ).toBeVisible();

    fireEvent.click(within(dialog).getByRole("tab", { name: "Starred" }));
    expect(
      within(dialog).getByRole("option", { name: /Claude Haiku 4\.5/ }),
    ).toBeVisible();
  });

  it("shows accurate empty-models status copy for uninstalled, unavailable, and unconfigured harnesses without Pi chat copy", async () => {
    const piMissing: HarnessDefinition = harness({
      id: "pi",
      name: "Pi",
      description: "",
      bindingId: null,
      brand: "pi",
      installState: "notInstalled",
      accountModelDiscovery: true,
    });
    const piUnconfigured: HarnessDefinition = harness({
      id: "pi",
      name: "Pi",
      description: "",
      bindingId: "pi-rpc",
      brand: "pi",
      accountModelDiscovery: true,
    });

    const onSelectHarness = vi.fn().mockImplementation(async (harnessId) => {
      useWorkbenchStore.setState({ selectedHarnessId: harnessId, models: [] });
    });

    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Alpha", roots: [] },
      harnesses: [piMissing, unavailableHarness, codex],
      selectedHarnessId: "pi",
      models: [],
      harnessDiscoveryPhase: "ready",
    });

    const { rerender } = render(
      <ChatHarnessControls
        availableBinding={false}
        canPrompt={false}
        modelLabelScope="project-a/chat-a"
        selectedHarnessId="pi"
        selectedModelId={null}
        projectName={null}
        turnBusy={false}
        modelChangeDuringTurn={false}
        sessionConfig={null}
        modePending={false}
        modeError={null}
        focused={false}
        onSetSessionMode={async () => {}}
        onSetSessionConfigOption={async () => {}}
        onSelectHarness={onSelectHarness}
        onSelectModel={async () => {}}
        onModeRemoved={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Harness and model" }));
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    expect(within(dialog).getByText("Pi isn't installed")).toBeVisible();
    expect(within(dialog).queryByText(/Start a Pi chat/)).toBeNull();

    useWorkbenchStore.setState({
      harnesses: [piUnconfigured, unavailableHarness, codex],
    });
    rerender(
      <ChatHarnessControls
        availableBinding
        canPrompt={false}
        modelLabelScope="project-a/chat-a"
        selectedHarnessId="pi"
        selectedModelId={null}
        projectName={null}
        turnBusy={false}
        modelChangeDuringTurn={false}
        sessionConfig={null}
        modePending={false}
        modeError={null}
        focused={false}
        onSetSessionMode={async () => {}}
        onSetSessionConfigOption={async () => {}}
        onSelectHarness={onSelectHarness}
        onSelectModel={async () => {}}
        onModeRemoved={() => {}}
      />,
    );
    expect(
      within(dialog).getByText(
        "No configured provider models available for Pi",
      ),
    ).toBeVisible();
    expect(within(dialog).queryByText(/Start a Pi chat/)).toBeNull();

    useWorkbenchStore.setState({
      harnesses: [unavailableHarness, codex],
      selectedHarnessId: "broken",
    });
    rerender(
      <ChatHarnessControls
        availableBinding={false}
        canPrompt={false}
        modelLabelScope="project-a/chat-a"
        selectedHarnessId="broken"
        selectedModelId={null}
        projectName={null}
        turnBusy={false}
        modelChangeDuringTurn={false}
        sessionConfig={null}
        modePending={false}
        modeError={null}
        focused={false}
        onSetSessionMode={async () => {}}
        onSetSessionConfigOption={async () => {}}
        onSelectHarness={onSelectHarness}
        onSelectModel={async () => {}}
        onModeRemoved={() => {}}
      />,
    );
    expect(within(dialog).queryByText(/Start a Pi chat/)).toBeNull();
    expect(
      within(dialog).getByText("Broken Harness can't start yet."),
    ).toBeVisible();
  });

  it("displays Extra instead of raw Xhigh for xhigh thinking effort in a live chat", async () => {
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Alpha", roots: [] },
      projectTransitioning: false,
      harnesses: [claude],
      selectedHarnessId: "claude",
      models: modelsByHarness.claude,
      harnessDiscoveryPhase: "ready",
    });
    const sessionConfig: AcpSessionConfig = {
      sageAgentSessionId: "session-1",
      runtimeEpoch: "1",
      configRevision: "1",
      modes: null,
      confirmedModel: { id: "claude-opus-4-6", name: "Claude Opus 4.6" },
      configOptions: [
        {
          id: "effort",
          name: "Thinking effort",
          category: "thought_level",
          type: "select",
          currentValue: "xhigh",
          options: [
            { value: "low", name: "low" },
            { value: "medium", name: "medium" },
            { value: "high", name: "high" },
            { value: "xhigh", name: "xhigh" },
            { value: "max", name: "max" },
          ],
        },
      ],
    };
    render(
      <ChatHarnessControls
        availableBinding
        canPrompt
        modelLabelScope="project-a/chat-live"
        sessionHarnessId="claude"
        sessionModelId="claude-opus-4-6"
        selectedHarnessId="claude"
        selectedModelId="claude-opus-4-6"
        projectName="Alpha"
        turnBusy={false}
        sessionConfig={sessionConfig}
        modePending={false}
        modeError={null}
        focused={false}
        onSetSessionMode={async () => {}}
        onSetSessionConfigOption={async () => {}}
        onSelectHarness={async () => {}}
        onSelectModel={async () => {}}
        onModeRemoved={() => {}}
      />,
    );
    const trigger = screen.getByRole("button", { name: "Harness and model" });
    expect(trigger).toHaveTextContent("Extra");
    expect(trigger).not.toHaveTextContent("Xhigh");
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", {
      name: "Harness and model",
    });
    const extraPill = within(dialog).getByRole("radio", { name: "Extra" });
    expect(extraPill).toHaveAttribute("aria-checked", "true");
    expect(within(dialog).queryByRole("radio", { name: "Xhigh" })).toBeNull();
  });
});
