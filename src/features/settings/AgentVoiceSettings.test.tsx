import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type * as NativeInvoke from "../../ports/nativeInvoke";

const native = vi.hoisted(() => ({
  invoke: vi.fn(),
}));
vi.mock("../../ports/nativeInvoke", async (importOriginal) => {
  const actual = await importOriginal<typeof NativeInvoke>();
  return {
    ...actual,
    isTauriRuntime: () => true,
    invokeNative: native.invoke,
  };
});
vi.mock("@tauri-apps/api/event", () => ({
  listen: async () => () => {},
}));

import AgentVoiceSettings from "./AgentVoiceSettings";
import {
  useVoiceStatusStore,
  type VoiceStatusSnapshot,
} from "../chat/voice/voiceStatusStore";

function sampleStatus(
  overrides: Partial<VoiceStatusSnapshot> = {},
): VoiceStatusSnapshot {
  return {
    supported: true,
    modelId: "parakeet-tdt-0.6b-v3",
    modelDisplayName: "Parakeet TDT 0.6B v3 (Multilingual, INT8)",
    ready: false,
    downloading: false,
    downloadProgress: null,
    downloadBytes: 676_000_000,
    diskBytes: 685_000_000,
    installedBytes: 0,
    storageDir: "C:\\Users\\Test\\AppData\\Local\\Sage\\voice",
    preferences: {
      selectedModel: "parakeet-tdt-0.6b-v3",
      inputDeviceId: null,
      idleUnloadSecs: 300,
    },
    runtime: {
      workerRunning: false,
      modelLoaded: false,
      workerPid: null,
      idleSeconds: null,
    },
    ...overrides,
  };
}

beforeEach(() => {
  native.invoke.mockReset();
  useVoiceStatusStore.setState({
    loaded: false,
    supported: true,
    ready: false,
    downloading: false,
    downloadProgress: null,
    snapshot: null,
    clipboardNotice: null,
  });
});

afterEach(() => {
  cleanup();
});

describe("AgentVoiceSettings", () => {
  it("renders model status, lets user trigger download, and updates idle-unload preference", async () => {
    const status = sampleStatus();
    native.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "get_voice_status") return status;
      if (cmd === "list_voice_input_devices") {
        return [{ id: "mic-1", name: "USB Studio Mic", isDefault: true }];
      }
      if (cmd === "set_voice_preferences") {
        return { ...status.preferences, idleUnloadSecs: 60 };
      }
      return undefined;
    });

    render(<AgentVoiceSettings />);

    const downloadBtn = await screen.findByRole("button", {
      name: /Download model/i,
    });
    fireEvent.click(downloadBtn);
    await waitFor(() =>
      expect(native.invoke).toHaveBeenCalledWith("start_voice_model_download"),
    );

    const idleSelect = screen.getByRole("combobox", {
      name: "Unload model after idle",
    });
    expect(idleSelect).toHaveValue("300");
    fireEvent.change(idleSelect, { target: { value: "60" } });
    await waitFor(() =>
      expect(native.invoke).toHaveBeenCalledWith("set_voice_preferences", {
        preferences: {
          selectedModel: "parakeet-tdt-0.6b-v3",
          inputDeviceId: null,
          idleUnloadSecs: 60,
        },
      }),
    );
  });

  it("shows Delete model and manual Unload now when model is installed and worker is loaded", async () => {
    const status = sampleStatus({
      ready: true,
      installedBytes: 685_000_000,
      runtime: {
        workerRunning: true,
        modelLoaded: true,
        workerPid: 4242,
        idleSeconds: 12,
      },
    });
    native.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "get_voice_status") return status;
      if (cmd === "list_voice_input_devices") return [];
      return undefined;
    });

    render(<AgentVoiceSettings />);

    const unloadBtn = await screen.findByRole("button", { name: "Unload now" });
    await waitFor(() => expect(unloadBtn).toBeEnabled());
    fireEvent.click(unloadBtn);
    await waitFor(() =>
      expect(native.invoke).toHaveBeenCalledWith("unload_voice_worker"),
    );

    const deleteBtn = screen.getByRole("button", { name: "Delete model" });
    fireEvent.click(deleteBtn);
    await waitFor(() =>
      expect(native.invoke).toHaveBeenCalledWith("delete_voice_model"),
    );
  });

  it("wraps voice sections in agent-settings cards and disables selects when unsupported", async () => {
    const status = sampleStatus({ supported: false });
    useVoiceStatusStore.setState({ supported: false, snapshot: status });
    native.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "get_voice_status") return status;
      if (cmd === "list_voice_input_devices") return [];
      return undefined;
    });

    const { container } = render(<AgentVoiceSettings />);
    expect(container.querySelectorAll(".agent-settings__card")).toHaveLength(3);
    expect(
      screen.getByRole("combobox", { name: "Microphone input device" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("combobox", { name: "Unload model after idle" }),
    ).toBeDisabled();
  });
});
