import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import type { OfferedAuthMethod } from "../../domain/harness";
import {
  harnessSignInEvidence,
  rememberSignInEvidence,
  signInEvidenceBlocks,
} from "../../services/acpHarnessDesktop";
import { AcpAuthMethodPicker } from "./AcpAuthMethodPicker";

const AGY_METHODS: readonly OfferedAuthMethod[] = [
  {
    id: "oauth-personal",
    name: "Google Account",
    description: "Sign in with a personal Google account.",
    kind: "agent",
  },
  {
    id: "oauth-business",
    name: "Gemini Enterprise",
    description: "Sign in with a workspace account.",
    kind: "agent",
  },
  {
    id: "agent-platform",
    name: "Vertex AI ADC",
    description: "Use Application Default Credentials.",
    kind: "agent",
  },
  {
    id: "api-key",
    name: "API Key",
    description: "Configure via environment variable.",
    kind: "envVar",
    envVar: "GEMINI_API_KEY",
  },
  {
    id: "terminal-login",
    name: "Terminal Login",
    description: "Sign in interactively in a terminal.",
    kind: "terminal",
    terminalArgs: ["--login"],
  },
];

beforeEach(() => {
  Object.defineProperty(window, "__TAURI_INTERNALS__", {
    configurable: true,
    value: {},
  });
});

afterEach(() => {
  cleanup();
  invokeMock.mockReset();
  harnessSignInEvidence.clear();
  Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
});

describe("AcpAuthMethodPicker", () => {
  it("authenticates an agent method via IPC, clears refused evidence, and notifies onAuthenticated", async () => {
    rememberSignInEvidence("antigravity-acp", 100, "refused");
    expect(signInEvidenceBlocks("antigravity-acp")).toBe(true);
    invokeMock.mockResolvedValueOnce({ status: "authenticated" });
    const onAuthenticated = vi.fn();

    render(
      <AcpAuthMethodPicker
        bindingId="antigravity-acp"
        harnessName="Antigravity"
        methods={AGY_METHODS}
        onAuthenticated={onAuthenticated}
      />,
    );

    expect(
      screen.getByText("Use Application Default Credentials."),
    ).toBeVisible();
    expect(screen.getByText("API Key (GEMINI_API_KEY)")).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "Google Account" }));

    await vi.waitFor(() => {
      expect(onAuthenticated).toHaveBeenCalledTimes(1);
    });
    expect(signInEvidenceBlocks("antigravity-acp")).toBe(false);
    expect(invokeMock).toHaveBeenCalledWith("authenticate_acp_harness", {
      request: { bindingId: "antigravity-acp", methodId: "oauth-personal" },
    });
  });

  it("launches terminal login and reports guidance without prematurely completing", async () => {
    invokeMock.mockResolvedValueOnce({ status: "terminalLaunched" });
    const onAuthenticated = vi.fn();

    render(
      <AcpAuthMethodPicker
        bindingId="antigravity-acp"
        harnessName="Antigravity"
        methods={AGY_METHODS}
        onAuthenticated={onAuthenticated}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Terminal Login" }));

    expect(await screen.findByRole("status")).toHaveTextContent(
      "Complete Terminal Login in the terminal window, then try again.",
    );
    expect(onAuthenticated).not.toHaveBeenCalled();
  });

  it("surfaces a rejected authentication failure cleanly in an alert", async () => {
    invokeMock.mockRejectedValueOnce({
      kind: "signInRequired",
      message: "Authentication was rejected or cancelled.",
    });

    render(
      <AcpAuthMethodPicker
        bindingId="antigravity-acp"
        harnessName="Antigravity"
        methods={AGY_METHODS}
        onAuthenticated={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Gemini Enterprise" }));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Authentication was rejected or cancelled.",
    );
    expect(
      screen.getByRole("button", { name: "Gemini Enterprise" }),
    ).toBeEnabled();
  });
});
