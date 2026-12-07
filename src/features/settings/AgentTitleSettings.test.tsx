import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../../app/store";

const nativeInvokeMock = await vi.hoisted(async () =>
  (await import("../../test/__tests__/tauri")).createNativeInvokeMock(),
);
const invokeEdge = nativeInvokeMock.invokeNative;

vi.mock("../../ports/nativeInvoke", () => ({
  isTauriRuntime: nativeInvokeMock.isTauriRuntime,
  invokeNative: nativeInvokeMock.invokeNative,
}));

import AgentTitleSettings from "./AgentTitleSettings";

afterEach(() => {
  invokeEdge.mockReset();
});

it("loads and saves thread title toggle and per-harness model override", async () => {
  const previous = useWorkbenchStore.getState();
  let stored = { enabled: true, modelOverrides: {} as Record<string, string> };
  invokeEdge.mockImplementation(async (command: string, args?: unknown) => {
    if (command === "get_title_preferences") return stored;
    if (command === "set_title_preferences") {
      stored = (args as { preferences: typeof stored }).preferences;
      return stored;
    }
    throw new Error(`unexpected ${command}`);
  });
  useWorkbenchStore.setState({
    harnesses: [
      {
        id: "claude-code",
        name: "Claude Code",
        bindingId: "claude-code-sdk",
      } as never,
    ],
    selectedHarnessId: "claude-code",
    models: [
      { id: "claude-sonnet-4-6", name: "Sonnet 4.6" } as never,
      { id: "claude-opus-4-6", name: "Opus 4.6" } as never,
    ],
  });
  try {
    render(<AgentTitleSettings />);
    expect(
      screen.getByText(/as soon as a new chat starts/i),
    ).toBeInTheDocument();
    const toggle = await screen.findByRole("switch", {
      name: "Auto-generate thread titles",
    });
    const select = screen.getByRole("combobox", {
      name: "Title generation model",
    });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).toBeChecked();
    expect(select).toHaveValue("");

    fireEvent.change(select, { target: { value: "haiku" } });
    await waitFor(() =>
      expect(invokeEdge).toHaveBeenCalledWith("set_title_preferences", {
        preferences: {
          enabled: true,
          modelOverrides: { "claude-code": "haiku" },
        },
      }),
    );
    expect(select).toHaveValue("haiku");

    fireEvent.click(toggle);
    await waitFor(() =>
      expect(invokeEdge).toHaveBeenCalledWith("set_title_preferences", {
        preferences: {
          enabled: false,
          modelOverrides: { "claude-code": "haiku" },
        },
      }),
    );
    expect(select).toBeDisabled();
  } finally {
    useWorkbenchStore.setState(previous, true);
  }
});
