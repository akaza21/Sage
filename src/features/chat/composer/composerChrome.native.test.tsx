import { act, render, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createRef } from "react";
import { DictationMicButton } from "../voice/DictationMicButton";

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
  emitLevel: null as null | ((payload: unknown) => void),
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
    } else if (name === "voice-level") {
      native.emitLevel = (payload: unknown) => callback({ payload });
    }
    return () => {
      if (name === "voice-input") native.emit = null;
      if (name === "voice-level") native.emitLevel = null;
    };
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  native.emit = null;
  native.emitLevel = null;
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

  it("discard() cancels native dictation immediately and ignores late trailing speech chunks", async () => {
    const input = document.createElement("textarea");
    document.body.appendChild(input);
    const ref = createRef<HTMLTextAreaElement>();
    Object.defineProperty(ref, "current", { value: input });
    let text = "";
    const change = vi.fn((next: string) => {
      text = next;
      input.value = next;
    });
    const { result } = renderHook(() =>
      useComposerDictation(text, change, "chat-a", false, ref),
    );
    await act(async () => result.current.start());
    const id = (native.invoke.mock.calls[0]?.[1] as { id: string }).id;
    act(() =>
      native.emit?.({ id, kind: "partial", utteranceId: 1, text: "send now" }),
    );
    expect(result.current.activeSpan).toEqual({ start: 0, end: 8 });
    expect(change).toHaveBeenCalledTimes(1);

    // Submit discards dictation and clears the input; late trailing chunks must be dropped.
    change.mockClear();
    const staleEmit = native.emit;
    act(() => result.current.discard());
    expect(native.invoke).toHaveBeenCalledWith("stop_voice_input", {
      id,
      cancel: true,
    });
    expect(result.current.listening).toBe(false);
    expect(result.current.activeSpan).toBeNull();
    act(() => {
      staleEmit?.({
        id,
        kind: "partial",
        utteranceId: 1,
        text: "late partial",
      });
      staleEmit?.({ id, kind: "final", utteranceId: 1, text: "late final" });
    });
    expect(change).not.toHaveBeenCalled();
    input.remove();
  });

  it("tracks activeSpan, renders equalizer bars & interim mirror, and drives --voice-level in rAF with zero React re-renders", async () => {
    const input = document.createElement("textarea");
    document.body.appendChild(input);
    const ref = createRef<HTMLTextAreaElement>();
    Object.defineProperty(ref, "current", { value: input });
    let text = "Hello ";
    input.value = text;
    input.setSelectionRange(6, 6);
    let renderCount = 0;
    const { result, rerender } = renderHook(() => {
      renderCount += 1;
      return useComposerDictation(
        text,
        (next) => {
          text = next;
          input.value = next;
        },
        "chat-a",
        false,
        ref,
      );
    });
    await act(async () => result.current.start());
    const id = (native.invoke.mock.calls[0]?.[1] as { id: string }).id;
    const mic = render(<DictationMicButton dictation={result.current} />);
    const button = mic.getByRole("button", { name: "Stop dictation" });
    expect(button.querySelectorAll(".composer__mic-bars > span")).toHaveLength(
      3,
    );

    const rendersBeforeLevels = renderCount;
    act(() => {
      native.emitLevel?.({ rms: 0.25 });
      native.emitLevel?.({ rms: 0.4 });
    });
    await act(
      () =>
        new Promise<void>((resolve) => requestAnimationFrame(() => resolve())),
    );
    expect(renderCount).toBe(rendersBeforeLevels);
    expect(
      Number(button.style.getPropertyValue("--voice-level")),
    ).toBeGreaterThan(0);

    act(() =>
      native.emit?.({ id, kind: "partial", utteranceId: 1, text: "world" }),
    );
    rerender();
    expect(result.current.activeSpan).toEqual({ start: 6, end: 11 });
    const Mirror = result.current.Mirror!;
    const mirror = render(
      <Mirror inputRef={ref} text={text} span={result.current.activeSpan!} />,
    );
    expect(
      mirror.container.querySelector(".composer__dictation-interim")
        ?.textContent,
    ).toBe("world");

    act(() =>
      native.emit?.({ id, kind: "final", utteranceId: 1, text: "world!" }),
    );
    expect(result.current.activeSpan).toBeNull();
    act(() => result.current.stop());
    expect(button.style.getPropertyValue("--voice-level")).toBe("");
    mirror.unmount();
    mic.unmount();
    input.remove();
  });
});
