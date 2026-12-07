import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChatArtifactsStore } from "../../shared/state/chatArtifactsStore";
import AgentArtifactSettings from "./AgentArtifactSettings";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../../test/__tests__/tauri";

const invokeEdge = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeEdge,
}));

beforeEach(() => {
  installTauriInternals();
  useChatArtifactsStore.setState({
    artifactsByChat: {},
    autoOpenArtifacts: true,
    preferencesLoaded: false,
  });
});

afterEach(() => {
  clearTauriInternals();
});

describe("AgentArtifactSettings", () => {
  it("loads and persists the auto-open artifacts toggle through native IPC", async () => {
    invokeEdge.mockImplementation(async (command: string, args?: unknown) => {
      if (command === "get_artifact_preferences") {
        return { autoOpenArtifacts: true };
      }
      if (command === "set_artifact_preferences") {
        const payload = args as { preferences: { autoOpenArtifacts: boolean } };
        return payload.preferences;
      }
      throw new Error(`Unexpected IPC command: ${command}`);
    });

    render(<AgentArtifactSettings />);
    const toggle = screen.getByRole<HTMLInputElement>("switch", {
      name: "Auto-open artifacts in right pane",
    });
    await waitFor(() => expect(toggle.disabled).toBe(false));
    expect(toggle.checked).toBe(true);

    fireEvent.click(toggle);
    await waitFor(() => expect(toggle.checked).toBe(false));
    expect(invokeEdge).toHaveBeenCalledWith("set_artifact_preferences", {
      preferences: { autoOpenArtifacts: false },
    });
    expect(useChatArtifactsStore.getState().autoOpenArtifacts).toBe(false);
  });

  it("shows a status fallback when not running in Tauri", () => {
    clearTauriInternals();
    render(<AgentArtifactSettings />);
    expect(
      screen.getByText(/Artifact settings are available in the desktop app/i),
    ).toBeVisible();
  });
});
