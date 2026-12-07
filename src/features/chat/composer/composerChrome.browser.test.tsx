import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createRef } from "react";
import { useComposerDictation } from "./composerChrome";
import { useVoiceStatusStore } from "../voice/voiceStatusStore";

vi.mock("../../../ports/nativeInvoke", async () => {
  const { createNativeInvokeMock } =
    await import("../../../test/__tests__/tauri");
  return createNativeInvokeMock(undefined, { runtime: false });
});

beforeEach(() => {
  useVoiceStatusStore.setState({
    loaded: true,
    supported: false,
    ready: false,
    downloading: false,
    downloadProgress: null,
    snapshot: null,
    clipboardNotice: null,
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

it("does not fall back to browser Web Speech API when running outside desktop Tauri", async () => {
  const startSpy = vi.fn();
  vi.stubGlobal(
    "SpeechRecognition",
    class {
      start = startSpy;
    },
  );
  const input = document.createElement("textarea");
  const ref = createRef<HTMLTextAreaElement>();
  Object.defineProperty(ref, "current", { value: input });
  const { result } = renderHook(() =>
    useComposerDictation("original", vi.fn(), "chat", false, ref),
  );
  expect(result.current.supported).toBe(false);
  expect(result.current.disabled).toBe(true);
  await act(async () => result.current.start());
  expect(startSpy).not.toHaveBeenCalled();
  expect(result.current.listening).toBe(false);
});
