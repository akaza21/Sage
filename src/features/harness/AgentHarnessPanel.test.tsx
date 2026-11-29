import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { useWorkbenchStore } from "../../app/store";
import type { HarnessDefinition } from "../../domain/harness";
import { useAgentSettingsState } from "../settings/agentSettingsState";
import { AgentHarnessPanel } from "./AgentHarnessPanel";

const initialState = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  useAgentSettingsState.getState().close();
  useWorkbenchStore.setState(initialState, true);
});

const harness = (
  id: string,
  name: string,
  installState: HarnessDefinition["installState"] = "available",
) =>
  ({
    id,
    name,
    description: "",
    source: "builtIn",
    accountModelDiscovery: false,
    transport: "acp",
    installState,
    bindingId: installState === "available" ? `${id}-binding` : null,
  }) as HarnessDefinition;

it("selects an available harness for the open new-chat draft", async () => {
  useWorkbenchStore.setState({
    project: { id: "local", name: "Local", roots: [] },
    harnesses: [harness("codex", "Codex"), harness("claude", "Claude Code")],
    selectedHarnessId: "codex",
    agentCenter: "draft",
    newChatDraft: {
      id: {},
      projectId: "local",
      targetProjectId: null,
      text: "",
      harnessId: "codex",
      modelId: null,
      access: null,
      effort: null,
      fileToken: "token",
      submission: { status: "released" },
      error: null,
    },
    // The native model listing is outside this panel.
    loadHarnessModelsForProjection: async () => undefined,
  });
  render(<AgentHarnessPanel />);
  expect(
    screen.getByRole("button", { name: "Codex — available" }),
  ).toHaveAttribute("aria-current", "true");

  fireEvent.click(
    screen.getByRole("button", { name: "Claude Code — available" }),
  );

  await waitFor(() =>
    expect(useWorkbenchStore.getState().newChatDraft?.harnessId).toBe("claude"),
  );
  expect(
    screen.getByRole("button", { name: "Claude Code — available" }),
  ).toHaveAttribute("aria-current", "true");
  expect(useAgentSettingsState.getState().page).toBeNull();
});

it("opens Settings › Harnesses for a harness row when no draft is open", () => {
  useWorkbenchStore.setState({
    harnesses: [harness("claude", "Claude Code")],
    selectedHarnessId: "claude",
    agentCenter: "chat",
  });
  render(<AgentHarnessPanel />);
  fireEvent.click(
    screen.getByRole("button", { name: "Claude Code — available" }),
  );
  expect(useAgentSettingsState.getState().page).toBe("Harnesses");
  expect(useWorkbenchStore.getState().selectedHarnessId).toBe("claude");
  expect(screen.queryByRole("region", { name: "Provider usage" })).toBeNull();
});
