import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, expect, it } from "vitest";
import { useWorkbenchStore } from "../../../app/store";
import type { HarnessDefinition } from "../../../domain/harness";
import { useAgentSettingsState } from "../../../shared/state/agentSettingsState";
import { resetHarnessSignInForTest } from "../../harness/harnessSignIn";
import { AgentIconRail } from "../../../shell/navigation/AgentIconRail";
import { ProviderUsageRings } from "./ProviderUsageRings";
import { settleLazyModules } from "../../../test/settleLazyModules";
import { clearTauriInternals } from "../../../test/__tests__/tauri";
import { harness as makeHarness } from "../../../test/__tests__/factories";

const initialState = useWorkbenchStore.getState();

afterEach(() => {
  clearMocks();
  resetHarnessSignInForTest();
  useAgentSettingsState.getState().close();
  useWorkbenchStore.setState(initialState, true);
});

const harness = (
  id: string,
  name: string,
  installState: HarnessDefinition["installState"] = "available",
) =>
  makeHarness({
    id,
    name,
    description: "",
    installState,
    bindingId: installState === "available" ? `${id}-binding` : null,
    signIn:
      id === "codex"
        ? ({
            command: "codex login",
            hint: "Sign in to Codex.",
            action: "codex",
          } as HarnessDefinition["signIn"])
        : undefined,
  }) as HarnessDefinition;

it("shows only Claude Code and Codex quotas with 5h/Weekly toggle and no API spend cards", async () => {
  const future = Date.now() + 2 * 60 * 60_000;
  const calls: Array<{ command: string; refresh?: boolean }> = [];
  mockIPC((command, args) => {
    if (command === "get_acp_provider_usage") {
      calls.push({
        command,
        refresh: (args as { request?: { refresh?: boolean } } | undefined)
          ?.request?.refresh,
      });
      return {
        quotas: [
          {
            harnessId: "claude-code",
            plan: "Max",
            limitReached: false,
            updatedAtMs: Date.now(),
            windows: [
              {
                windowMinutes: 300,
                usedPercent: 32,
                resetsAtMs: future,
                updatedAtMs: Date.now(),
              },
              {
                label: null,
                windowMinutes: 10_080,
                usedPercent: 74,
                resetsAtMs: future + 86_400_000,
                updatedAtMs: Date.now(),
              },
              {
                label: "Fable",
                windowMinutes: 10_080,
                usedPercent: 9,
                resetsAtMs: future + 86_400_000,
                updatedAtMs: Date.now(),
              },
              {
                label: "Codex Spark",
                windowMinutes: 300,
                usedPercent: 12,
                resetsAtMs: future,
                updatedAtMs: Date.now(),
              },
              {
                label: "Codex Spark",
                windowMinutes: 10_080,
                usedPercent: 20,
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
            dailyUsdCap: null,
            weeklyUsdCap: null,
            lastRecordedAtMs: Date.now(),
          },
        ],
        updatedAtMs: Date.now(),
      };
    }
    if (command === "read_codex_account") {
      return { signedIn: true, accountKind: "chatgpt", plan: "pro" };
    }
    return undefined;
  });

  useWorkbenchStore.setState({
    harnesses: [
      harness("claude-code", "Claude Code"),
      harness("codex", "Codex"),
    ],
  });
  render(<ProviderUsageRings />);

  expect(await screen.findByText("5-hour limit")).toBeVisible();
  expect(screen.getByText("68% left")).toBeVisible();
  expect(screen.getByText("Weekly limit")).toBeVisible();
  expect(screen.getByText("26% left")).toBeVisible();
  expect(screen.getByText("Fable weekly limit")).toBeVisible();
  expect(screen.getByText("91% left")).toBeVisible();
  expect(screen.getByText("Codex Spark 5-hour limit")).toBeVisible();
  expect(screen.getByText("Codex Spark weekly limit")).toBeVisible();
  expect(screen.getByText("Signed in · Refresh to check usage")).toBeVisible();
  expect(screen.queryByText("Set cap")).toBeNull();
  expect(screen.queryByText("Anthropic")).toBeNull();

  expect(calls).toHaveLength(1);
  expect(calls[0]?.refresh).not.toBe(true);

  fireEvent.click(
    screen.getByRole("button", { name: "Refresh Claude Code usage" }),
  );
  expect(
    screen.getByRole("button", { name: "Refresh Codex usage" }),
  ).toBeInTheDocument();
  await waitFor(() =>
    expect(calls.some((entry) => entry.refresh === true)).toBe(true),
  );
});

it("ignores stale reads, clears errors on recovery, and never gets stuck busy outside Tauri", async () => {
  let resolveMount: ((value: unknown) => void) | undefined;
  let resolveRefresh: ((value: unknown) => void) | undefined;
  let callIndex = 0;

  mockIPC((command) => {
    if (command === "get_acp_provider_usage") {
      callIndex += 1;
      if (callIndex === 1) {
        return new Promise((resolve) => {
          resolveMount = resolve;
        });
      }
      if (callIndex === 2) {
        return new Promise((resolve) => {
          resolveRefresh = resolve;
        });
      }
      if (callIndex === 3) {
        return Promise.reject(new Error("Temporary quota probe failure"));
      }
      return {
        quotas: [
          {
            harnessId: "claude-code",
            plan: "Max",
            limitReached: false,
            updatedAtMs: Date.now(),
            windows: [
              {
                windowMinutes: 300,
                usedPercent: 10,
                resetsAtMs: null,
                updatedAtMs: Date.now(),
              },
            ],
          },
        ],
        providers: [],
        updatedAtMs: Date.now(),
      };
    }
    return undefined;
  });

  useWorkbenchStore.setState({
    harnesses: [harness("claude-code", "Claude Code")],
  });
  const { unmount } = render(<ProviderUsageRings providerId="claude-code" />);

  // Click Refresh while mount probe is still in flight.
  const refreshBtn = screen.getByRole("button", {
    name: "Refresh Claude Code usage",
  });
  await waitFor(() => expect(resolveMount).toBeDefined());
  fireEvent.click(refreshBtn);
  await waitFor(() => expect(resolveRefresh).toBeDefined());

  // Newer refresh resolves first with 25% used (75% left).
  resolveRefresh!({
    quotas: [
      {
        harnessId: "claude-code",
        plan: "Max",
        limitReached: false,
        updatedAtMs: Date.now(),
        windows: [
          {
            windowMinutes: 300,
            usedPercent: 25,
            resetsAtMs: null,
            updatedAtMs: Date.now(),
          },
        ],
      },
    ],
    providers: [],
    updatedAtMs: Date.now(),
  });
  expect(await screen.findByText("75% left")).toBeVisible();

  // Stale mount probe resolves later with 90% used — must NOT overwrite 75% left!
  resolveMount!({
    quotas: [
      {
        harnessId: "claude-code",
        plan: "Max",
        limitReached: false,
        updatedAtMs: Date.now(),
        windows: [
          {
            windowMinutes: 300,
            usedPercent: 90,
            resetsAtMs: null,
            updatedAtMs: Date.now(),
          },
        ],
      },
    ],
    providers: [],
    updatedAtMs: Date.now(),
  });
  await waitFor(() => expect(screen.getByText("75% left")).toBeVisible());

  // Third call fails -> shows error, then fourth call succeeds -> clears error.
  fireEvent.click(refreshBtn);
  expect(
    await screen.findByText("The ACP request failed safely."),
  ).toBeVisible();
  fireEvent.click(refreshBtn);
  expect(await screen.findByText("90% left")).toBeVisible();
  expect(screen.queryByText("The ACP request failed safely.")).toBeNull();
  unmount();

  // Outside Tauri runtime, clicking Refresh must NOT leave the button stuck disabled.
  clearMocks();
  clearTauriInternals();
  render(<ProviderUsageRings providerId="claude-code" />);
  const nonTauriBtn = screen.getByRole("button", {
    name: "Refresh Claude Code usage",
  });
  fireEvent.click(nonTauriBtn);
  expect(nonTauriBtn).toBeEnabled();
});

it("renders footer quota ring and active local host button on the left rail", async () => {
  mockIPC((command) => {
    if (command === "get_local_host_info") {
      return { hostName: "SAGE-WORKSTATION" };
    }
    if (command === "get_acp_provider_usage") {
      return {
        quotas: [
          {
            harnessId: "codex",
            plan: "Plus",
            limitReached: false,
            updatedAtMs: Date.now(),
            windows: [
              {
                windowMinutes: 300,
                usedPercent: 64,
                resetsAtMs: null,
                updatedAtMs: Date.now(),
              },
            ],
          },
        ],
        providers: [],
        updatedAtMs: Date.now(),
      };
    }
    return undefined;
  });

  useWorkbenchStore.setState({
    harnesses: [harness("codex", "Codex")],
  });
  render(<AgentIconRail />);

  expect(screen.queryByRole("button", { name: "Harnesses" })).toBeNull();
  const hostButton = await screen.findByRole("button", {
    name: "SAGE-WORKSTATION · Running locally",
  });
  const claudeButton = await screen.findByRole("button", {
    name: "Claude Code usage & sign-in",
  });
  const codexButton = await screen.findByRole("button", {
    name: "Codex usage & sign-in · 64% used",
  });
  const antigravityButton = await screen.findByRole("button", {
    name: "Antigravity usage & sign-in",
  });
  expect(hostButton).toBeEnabled();
  expect(claudeButton).toBeEnabled();
  expect(codexButton).toBeEnabled();
  expect(antigravityButton).toBeEnabled();

  const rail = document.querySelector<HTMLElement>(
    ".project-sidebar__icon-rail",
  )!;
  const origRect = HTMLElement.prototype.getBoundingClientRect;
  HTMLElement.prototype.getBoundingClientRect = function () {
    if (this === rail) {
      return DOMRect.fromRect({ x: 0, y: 40, width: 48, height: 728 });
    }
    if (this === codexButton) {
      return DOMRect.fromRect({ x: 7, y: 620, width: 34, height: 34 });
    }
    if (this === hostButton) {
      return DOMRect.fromRect({ x: 7, y: 660, width: 34, height: 34 });
    }
    if (this.classList.contains("menu-popover")) {
      return DOMRect.fromRect({ x: 0, y: 0, width: 344, height: 140 });
    }
    return origRect.call(this);
  };

  try {
    fireEvent.click(codexButton);
    await settleLazyModules();
    const codexMenu = await screen.findByRole("menu", {
      name: "Codex usage and sign-in",
    });
    expect(codexMenu).toBeVisible();
    expect(codexMenu.style.left).toBe("49px");
    expect(screen.getByText("Codex")).toBeVisible();
    expect(screen.queryByText("Claude Code")).toBeNull();

    fireEvent.click(hostButton);
    await settleLazyModules();
    const hostMenu = await screen.findByRole("menu", {
      name: "SAGE-WORKSTATION local host",
    });
    expect(hostMenu.style.left).toBe("49px");
    expect(
      await screen.findByText("Local · Sessions run on this machine"),
    ).toBeVisible();
    expect(screen.getByText("SAGE-WORKSTATION")).toBeVisible();
  } finally {
    HTMLElement.prototype.getBoundingClientRect = origRect;
  }
});

it("shows Antigravity quota ring, multi-bucket windows, and remaining credits in the rail popover", async () => {
  const future = Date.now() + 4 * 60 * 60_000;
  mockIPC((command) => {
    if (command === "get_local_host_info") {
      return { hostName: "SAGE-WORKSTATION" };
    }
    if (command === "get_acp_provider_usage") {
      return {
        quotas: [
          {
            harnessId: "antigravity-acp",
            plan: null,
            limitReached: false,
            remainingCredits: 42,
            updatedAtMs: Date.now(),
            windows: [
              {
                label: "Gemini Weekly",
                windowMinutes: 10_080,
                usedPercent: 30,
                resetsAtMs: future + 86_400_000,
                updatedAtMs: Date.now(),
              },
              {
                label: "Gemini 5h",
                windowMinutes: 300,
                usedPercent: 5,
                resetsAtMs: future,
                updatedAtMs: Date.now(),
              },
              {
                label: "Claude/GPT Weekly",
                windowMinutes: 10_080,
                usedPercent: 1,
                resetsAtMs: future + 86_400_000,
                updatedAtMs: Date.now(),
              },
              {
                label: "Claude/GPT 5h",
                windowMinutes: 300,
                usedPercent: 0,
                resetsAtMs: future,
                updatedAtMs: Date.now(),
              },
            ],
          },
        ],
        providers: [],
        updatedAtMs: Date.now(),
      };
    }
    return undefined;
  });

  useWorkbenchStore.setState({
    harnesses: [harness("antigravity", "Antigravity")],
  });
  render(<AgentIconRail />);

  const agyButton = await screen.findByRole("button", {
    name: "Antigravity usage & sign-in · 30% used",
  });
  expect(agyButton).toBeEnabled();

  fireEvent.click(agyButton);
  await settleLazyModules();
  expect(
    await screen.findByRole("menu", { name: "Antigravity usage and sign-in" }),
  ).toBeVisible();
  expect(await screen.findByText("42 credits")).toBeVisible();
  expect(screen.getByText("Gemini Weekly limit")).toBeVisible();
  expect(screen.getByText("70% left")).toBeVisible();
  expect(screen.getByText("Gemini 5h limit")).toBeVisible();
  expect(screen.getByText("95% left")).toBeVisible();
  expect(screen.getByText("Claude/GPT Weekly limit")).toBeVisible();
  expect(screen.getByText("Claude/GPT 5h limit")).toBeVisible();
});
