import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createRef } from "react";

const nativeInvokeMock = await vi.hoisted(async () =>
  (await import("../../../test/__tests__/tauri")).createNativeInvokeMock(
    async (..._args: unknown[]) => undefined,
  ),
);
const nativeEvents = await vi.hoisted(async () =>
  (await import("../../../test/__tests__/tauri")).createNativeEventMock(),
);
const native = {
  invoke: nativeInvokeMock.invokeNative,
  listen: nativeEvents.listen,
  emit: null as null | ((payload: unknown) => void),
};
vi.mock("../../../ports/nativeInvoke", () => ({
  isTauriRuntime: nativeInvokeMock.isTauriRuntime,
  invokeNative: nativeInvokeMock.invokeNative,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: nativeEvents.listen,
}));

import { useComposerDictation } from "./composerChrome";
import { useVoiceStatusStore } from "../voice/voiceStatusStore";

beforeEach(() => {
  useVoiceStatusStore.setState({
    loaded: true,
    supported: true,
    ready: true,
    downloading: false,
    downloadProgress: null,
    snapshot: null,
    clipboardNotice: null,
  });
  native.invoke.mockReset();
  native.invoke.mockResolvedValue(undefined);
  native.listen.mockImplementation(async (name, callback) => {
    if (name === "voice-input") {
      native.emit = (payload: unknown) => callback({ payload });
    }
    return () => {
      if (name === "voice-input") native.emit = null;
    };
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  native.emit = null;
});

describe("offline Parakeet composer dictation", () => {
  it("opens unready popover instead of starting when model is not downloaded", async () => {
    useVoiceStatusStore.setState({ ready: false });
    const ref = createRef<HTMLTextAreaElement>();
    const { result } = renderHook(() =>
      useComposerDictation("", vi.fn(), "chat-a", false, ref),
    );
    await act(async () => result.current.start());
    expect(result.current.unreadyOpen).toBe(true);
    expect(result.current.listening).toBe(false);
    expect(native.invoke).not.toHaveBeenCalledWith(
      "start_voice_input",
      expect.anything(),
    );
  });

  it("inserts partial then final speech at the caret without duplicating interim words", async () => {
    const input = document.createElement("textarea");
    document.body.appendChild(input);
    input.value = "before after";
    input.focus();
    input.setSelectionRange(7, 7);
    const ref = createRef<HTMLTextAreaElement>();
    Object.defineProperty(ref, "current", { value: input });
    let text = "before after";
    const change = vi.fn((value: string) => {
      text = value;
      input.value = value;
    });
    const { result } = renderHook(() =>
      useComposerDictation(text, change, "chat-a", false, ref),
    );
    await act(async () => result.current.start());
    const id = (native.invoke.mock.calls[0]?.[1] as { id: string }).id;
    expect(native.invoke).toHaveBeenCalledWith("start_voice_input", { id });
    act(() =>
      native.emit?.({ id, kind: "partial", utteranceId: 1, text: "hello" }),
    );
    expect(text).toBe("before hello after");
    act(() =>
      native.emit?.({ id, kind: "final", utteranceId: 1, text: "hello world" }),
    );
    expect(text).toBe("before hello world after");
    await waitFor(() => expect(input.selectionStart).toBe(18));
    act(() => result.current.stop());
    expect(native.invoke).toHaveBeenCalledWith("stop_voice_input", {
      id,
      cancel: false,
    });
    input.remove();
  });

  it("supports live mid-recording inline edits via Case C Freeze-and-Split without overwriting user text", async () => {
    const input = document.createElement("textarea");
    document.body.appendChild(input);
    input.value = "";
    input.focus();
    const ref = createRef<HTMLTextAreaElement>();
    Object.defineProperty(ref, "current", { value: input });
    let text = "";
    const change = vi.fn((value: string) => {
      text = value;
      input.value = value;
    });
    const { result } = renderHook(() =>
      useComposerDictation(text, change, "chat-a", false, ref),
    );
    await act(async () => result.current.start());
    const id = (native.invoke.mock.calls[0]?.[1] as { id: string }).id;

    act(() =>
      native.emit?.({
        id,
        kind: "partial",
        utteranceId: 1,
        text: "fix the auth bug",
      }),
    );
    expect(text).toBe("fix the auth bug");

    // User edits inline right inside the active partial span
    input.value = "fix the OAuth bug";
    input.setSelectionRange(13, 13);
    act(() => {
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(native.invoke).toHaveBeenCalledWith("seal_voice_utterance", { id });

    // Late utteranceId=1 update is ignored; utteranceId=2 inserts at caret
    act(() =>
      native.emit?.({
        id,
        kind: "final",
        utteranceId: 1,
        text: "fix the auth bug now",
      }),
    );
    expect(input.value).toBe("fix the OAuth bug");

    act(() =>
      native.emit?.({ id, kind: "final", utteranceId: 2, text: "token" }),
    );
    expect(text).toBe("fix the OAuth token bug");
    input.remove();
  });

  it("copies overflow transcript to the system clipboard when byte cap is reached", async () => {
    const input = document.createElement("textarea");
    document.body.appendChild(input);
    input.value = "a".repeat(16_380);
    input.setSelectionRange(16_380, 16_380);
    const ref = createRef<HTMLTextAreaElement>();
    Object.defineProperty(ref, "current", { value: input });
    let text = input.value;
    const { result } = renderHook(() =>
      useComposerDictation(
        text,
        (next) => {
          text = next;
          input.value = next;
        },
        "chat-a",
        false,
        ref,
      ),
    );
    await act(async () => result.current.start());
    const id = (native.invoke.mock.calls[0]?.[1] as { id: string }).id;
    act(() =>
      native.emit?.({
        id,
        kind: "final",
        utteranceId: 1,
        text: "overflow words saved safely",
      }),
    );
    await waitFor(() =>
      expect(native.invoke).toHaveBeenCalledWith(
        "write_voice_clipboard_fallback",
        expect.objectContaining({ text: expect.stringContaining("overflow") }),
      ),
    );
    input.remove();
  });

  it("surfaces a native microphone failure without inserting text", async () => {
    const ref = createRef<HTMLTextAreaElement>();
    const change = vi.fn();
    const { result } = renderHook(() =>
      useComposerDictation("Draft", change, "chat-a", false, ref),
    );
    await act(async () => result.current.start());
    const id = (native.invoke.mock.calls[0]?.[1] as { id: string }).id;
    act(() =>
      native.emit?.({
        id,
        kind: "error",
        message: "No microphone found. Connect a microphone and try again.",
      }),
    );
    expect(result.current.error).toMatch(/microphone/i);
    expect(result.current.listening).toBe(false);
    expect(change).not.toHaveBeenCalled();
  });
});
