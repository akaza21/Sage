import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, it } from "vitest";
import { useWorkbenchStore } from "../../app/store";
import type { HarnessDefinition } from "../../domain/harness";
import { settleLazyModules } from "../../test/settleLazyModules";
import { useAgentSettingsState } from "../settings/agentSettingsState";
import { AgentHarnessPanel } from "./AgentHarnessPanel";

const initialState = useWorkbenchStore.getState();
afterEach(() => {
  clearMocks();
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
});

it("hydrates durable SQLite quota rings and multi-provider spend with window toggle", async () => {
  const future = Date.now() + 2 * 60 * 60_000;
  let savedDailyCap: number | null = null;
  mockIPC((command, args) => {
    if (command === "get_acp_provider_usage") {
      return {
        quotas: [
          {
            harnessId: "claude-binding",
            plan: "Max",
            limitReached: false,
            updatedAtMs: Date.now(),
            windows: [
              {
                windowMinutes: 300,
                usedPercent: 42,
                resetsAtMs: future,
                updatedAtMs: Date.now(),
              },
              {
                windowMinutes: 10_080,
                usedPercent: 88,
                resetsAtMs: future + 86_400_000,
                updatedAtMs: Date.now(),
              },
            ],
          },
        ],
        providers: [
          {
            providerId: "anthropic",
            label: "Anthropic",
            harnesses: ["pi"],
            day: {
              inputTokens: 1_200,
              outputTokens: 300,
              cacheReadTokens: 0,
              cacheWriteTokens: 0,
              totalTokens: 1_500,
              costUsd: 1.25,
              turnCount: 2,
            },
            week: {
              inputTokens: 8_000,
              outputTokens: 2_000,
              cacheReadTokens: 0,
              cacheWriteTokens: 0,
              totalTokens: 10_000,
              costUsd: 6.5,
              turnCount: 9,
            },
            dailyUsdCap: savedDailyCap,
            weeklyUsdCap: null,
            lastRecordedAtMs: Date.now(),
          },
        ],
        updatedAtMs: Date.now(),
      };
    }
    if (command === "set_acp_provider_spend_budget") {
      const req = (args as { request: { dailyUsdCap: number | null } }).request;
      savedDailyCap = req.dailyUsdCap;
      return {
        quotas: [],
        providers: [
          {
            providerId: "anthropic",
            label: "Anthropic",
            harnesses: ["pi"],
            day: {
              inputTokens: 1_200,
              outputTokens: 300,
              cacheReadTokens: 0,
              cacheWriteTokens: 0,
              totalTokens: 1_500,
              costUsd: 1.25,
              turnCount: 2,
            },
            week: {
              inputTokens: 8_000,
              outputTokens: 2_000,
              cacheReadTokens: 0,
              cacheWriteTokens: 0,
              totalTokens: 10_000,
              costUsd: 6.5,
              turnCount: 9,
            },
            dailyUsdCap: savedDailyCap,
            weeklyUsdCap: null,
            lastRecordedAtMs: Date.now(),
          },
        ],
        updatedAtMs: Date.now(),
      };
    }
    return undefined;
  });

  useWorkbenchStore.setState({
    harnesses: [harness("claude", "Claude Code")],
    selectedHarnessId: "claude",
  });
  render(<AgentHarnessPanel />);
  await settleLazyModules();

  expect(await screen.findByText("42%")).toBeVisible();
  expect(screen.getByText(/58% left/)).toBeVisible();
  expect(screen.getByText("Anthropic")).toBeVisible();

  fireEvent.click(screen.getByRole("button", { name: "Weekly" }));
  expect(await screen.findByText("88%")).toBeVisible();
  expect(screen.getByText(/12% left/)).toBeVisible();

  fireEvent.click(screen.getByRole("button", { name: "5h / Today" }));
  fireEvent.click(screen.getByRole("button", { name: "Set cap" }));
  fireEvent.change(
    screen.getByRole("spinbutton", { name: "Anthropic USD cap" }),
    {
      target: { value: "5" },
    },
  );
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(savedDailyCap).toBe(5));
});
