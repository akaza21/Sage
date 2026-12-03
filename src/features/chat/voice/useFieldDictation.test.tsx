import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useFieldDictation } from "./useFieldDictation";
import { useVoiceStatusStore } from "./voiceStatusStore";

const tauriInvoke = vi.fn(async () => ({
  supported: true,
  modelId: "tiny",
  modelDisplayName: "Tiny",
  ready: true,
  downloading: false,
  downloadProgress: null,
  downloadBytes: 0,
  diskBytes: 0,
  installedBytes: 0,
  storageDir: "",
  preferences: {
    selectedModel: "tiny",
    inputDeviceId: null,
    idleUnloadSecs: null,
  },
  runtime: {
    workerRunning: false,
    modelLoaded: false,
    workerPid: null,
    idleSeconds: null,
  },
}));

beforeEach(() => {
  tauriInvoke.mockClear();
  Object.defineProperty(window, "__TAURI_INTERNALS__", {
    configurable: true,
    value: {
      invoke: tauriInvoke,
      transformCallback: () => 1,
      unregisterCallback: () => undefined,
    },
  });
  useVoiceStatusStore.setState({
    loaded: true,
    supported: true,
    ready: true,
    downloading: false,
    downloadProgress: null,
    snapshot: null,
    clipboardNotice: null,
  });
});

afterEach(() => {
  cleanup();
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  vi.restoreAllMocks();
});

function DictationProbe({
  suspended = false,
  onApi,
}: {
  suspended?: boolean;
  onApi?: (api: ReturnType<typeof useFieldDictation>) => void;
}) {
  const inputRef = useRef<HTMLInputElement>(null);
  const [text, setText] = useState("");
  const api = useFieldDictation({
    text,
    onTextChange: setText,
    scope: "probe",
    suspended,
    inputRef,
  });
  onApi?.(api);
  return (
    <div>
      <input
        ref={inputRef}
        aria-label="Probe field"
        value={text}
        onChange={(event) => setText(event.target.value)}
      />
      <span data-testid="status">{api.disabled ? "disabled" : "enabled"}</span>
    </div>
  );
}

describe("useFieldDictation lifecycle and selector guards", () => {
  it("falls back to setTimeout when requestIdleCallback is unavailable and cleans up on unmount", async () => {
    const origIdle = window.requestIdleCallback;
    const origCancelIdle = window.cancelIdleCallback;
    Object.defineProperty(window, "requestIdleCallback", {
      configurable: true,
      value: undefined,
    });
    Object.defineProperty(window, "cancelIdleCallback", {
      configurable: true,
      value: undefined,
    });

    useVoiceStatusStore.setState({ loaded: false });
    try {
      const { unmount } = render(<DictationProbe />);
      expect(screen.getByTestId("status")).toHaveTextContent("enabled");
      await waitFor(
        () => {
          expect(tauriInvoke).toHaveBeenCalledWith(
            "get_voice_status",
            expect.anything(),
            undefined,
          );
        },
        { timeout: 3500 },
      );
      unmount();
    } finally {
      Object.defineProperty(window, "requestIdleCallback", {
        configurable: true,
        value: origIdle,
      });
      Object.defineProperty(window, "cancelIdleCallback", {
        configurable: true,
        value: origCancelIdle,
      });
    }
  });

  it("does not start dictation when unmounted while start() awaits voice runtime", async () => {
    let latestApi: ReturnType<typeof useFieldDictation> | undefined;
    const { unmount } = render(
      <DictationProbe
        onApi={(api) => {
          latestApi = api;
        }}
      />,
    );
    const startPromise = latestApi!.start();
    unmount();
    await act(async () => {
      await startPromise;
    });
    expect(tauriInvoke).not.toHaveBeenCalledWith(
      "start_voice_input",
      expect.anything(),
    );
  });

  it("does not re-render when unrelated VoiceStatusStore fields like clipboardNotice change", () => {
    const onRender = vi.fn();
    function RenderCounter() {
      onRender();
      const inputRef = useRef<HTMLInputElement>(null);
      useFieldDictation({
        text: "",
        onTextChange: () => undefined,
        scope: "counter",
        suspended: true,
        inputRef,
      });
      return null;
    }

    render(<RenderCounter />);
    expect(onRender).toHaveBeenCalledTimes(1);
    act(() => {
      useVoiceStatusStore.setState({
        clipboardNotice: {
          identity: "n1",
          severity: "info",
          message: "Copied",
        },
      });
    });
    expect(onRender).toHaveBeenCalledTimes(1);
  });
});
