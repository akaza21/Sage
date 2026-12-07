import { expect, it } from "vitest";
import type { HarnessDefinition } from "../../../domain/harness";
import { harnessBlockReason } from "./harnessBlockReason";

const harness = (
  installState: HarnessDefinition["installState"],
  extra: Partial<HarnessDefinition> = {},
) =>
  ({
    id: "agent",
    name: "Agent",
    description: "",
    source: "builtIn",
    accountModelDiscovery: true,
    transport: "acp",
    installState,
    bindingId: installState === "available" ? "agent-binding" : null,
    ...extra,
  }) as HarnessDefinition;

const reason = (
  overrides: Partial<Parameters<typeof harnessBlockReason>[0]> = {},
) =>
  harnessBlockReason({
    harness: harness("available"),
    phase: "ready",
    error: null,
    failureReason: null,
    projectHasFolder: true,
    ...overrides,
  });

it("names each known reason a harness cannot take a prompt, with its ways out", () => {
  expect(reason({ harness: harness("notInstalled") })).toEqual({
    text: "Agent isn't installed.",
    actions: ["install", "switchHarness"],
  });
  expect(
    reason({
      harness: harness("unavailable", { unavailableReason: "nodeAbsent" }),
    }),
  ).toEqual({
    text: "Agent needs Node.js installed.",
    actions: ["switchHarness"],
  });
  expect(reason({ phase: "signInRequired" })).toEqual({
    text: "Agent isn't signed in.",
    actions: ["signIn", "switchHarness"],
  });
  expect(
    reason({
      phase: "error",
      error: "Agent beta requires one unchanged Project root.",
      failureReason: "capabilityUnavailable",
      projectHasFolder: false,
    }),
  ).toEqual({
    text: "Agent needs a project folder to run in.",
    actions: ["addFolder", "switchHarness"],
  });
});

it("falls back to the reported error with Retry, and says nothing when the harness can run", () => {
  expect(
    reason({
      phase: "error",
      error: "Discovery timed out.",
      failureReason: "capabilityUnavailable",
    }),
  ).toEqual({
    text: "Discovery timed out.",
    actions: ["retry", "switchHarness"],
  });
  expect(reason()).toBeNull();
  expect(reason({ harness: null })).toBeNull();
  expect(reason({ phase: "checking" })).toBeNull();
});
