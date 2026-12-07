import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ComposerTurnControl } from "./ComposerTurnControl";
import { useComposerDictation } from "./composerChrome";
import { useVoiceStatusStore } from "../voice/voiceStatusStore";
import type * as NativeInvoke from "../../../ports/nativeInvoke";

const nativeEvents = await vi.hoisted(async () =>
  (await import("../../../test/__tests__/tauri")).createNativeEventMock(),
);
const native = vi.hoisted(() => ({
  id: "",
  starts: 0,
  enabled: true,
  emit(payload: unknown) {
    nativeEvents.emit("voice-input", payload);
  },
}));
const nativeInvokeMock = await vi.hoisted(async () =>
  (await import("../../../test/__tests__/tauri")).createNativeInvokeMock(
    async (command: string, args?: { id?: string }) => {
      if (command === "start_voice_input" && args?.id) {
        native.id = args.id;
        native.starts += 1;
      }
      return undefined;
    },
  ),
);
vi.mock("../../../ports/nativeInvoke", async (importOriginal) => {
  const actual = await importOriginal<typeof NativeInvoke>();
  return {
    ...actual,
    isTauriRuntime: () => native.enabled && nativeInvokeMock.isTauriRuntime(),
    invokeNative: nativeInvokeMock.invokeNative,
  };
});
vi.mock("@tauri-apps/api/event", () => ({
  listen: nativeEvents.listen,
}));

beforeEach(() => {
  native.enabled = true;
  native.id = "";
  native.starts = 0;
  nativeEvents.reset();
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
  vi.unstubAllGlobals();
});

it("keeps mic muted/unready until the offline Parakeet model is downloaded and opens setup popover on click", async () => {
  useVoiceStatusStore.setState({ ready: false });
  function Composer() {
    const input = useRef<HTMLTextAreaElement>(null);
    const [text, setText] = useState("");
    const dictation = useComposerDictation(text, setText, "chat", false, input);
    return (
      <ComposerTurnControl
        dictation={dictation}
        activeTurn={false}
        hasContent={false}
        sendDisabled={true}
      />
    );
  }
  render(<Composer />);
  const control = screen.getByRole("button", {
    name: "Offline voice model required",
  });
  expect(control).toHaveAttribute("data-voice-ready", "false");
  expect(control).not.toHaveAttribute("aria-disabled");
  expect(control).not.toBeDisabled();
  fireEvent.click(control);
  expect(
    await screen.findByRole("dialog", { name: "Offline voice model required" }),
  ).toBeVisible();
  expect(native.starts).toBe(0);
});

it("keeps a native partial speech draft when stopped and sends it only on Send", async () => {
  function Composer() {
    const input = useRef<HTMLTextAreaElement>(null);
    const [text, setText] = useState("");
    const [sent, setSent] = useState("");
    const dictation = useComposerDictation(text, setText, "chat", false, input);
    return (
      <form
        onSubmit={(event) => {
          event.preventDefault();
          setSent(text);
          setText("");
        }}
      >
        <textarea
          ref={input}
          aria-label="Prompt"
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
        <output aria-label="Sent prompt">{sent}</output>
        <ComposerTurnControl
          dictation={dictation}
          activeTurn={false}
          hasContent={Boolean(text.trim())}
          onCancelTurn={null}
          sendDisabled={!text.trim()}
        />
      </form>
    );
  }
  render(<Composer />);
  const control = screen.getByRole("button", { name: "Start dictation" });
  expect(control).toHaveAttribute("data-voice-ready", "true");
  fireEvent.click(control);
  await screen.findByRole("button", { name: "Stop dictation" });
  act(() =>
    native.emit?.({
      id: native.id,
      kind: "partial",
      utteranceId: 1,
      text: "Review the composer",
    }),
  );
  const input = screen.getByRole("textbox", { name: "Prompt" });
  expect(input).toHaveValue("Review the composer");
  expect(screen.getByRole("button", { name: "Stop dictation" })).toBe(control);
  expect(control).toHaveClass("composer__mic");
  expect(control).toHaveAttribute("aria-pressed", "true");
  fireEvent.click(control);
  expect(input).toHaveValue("Review the composer");
  expect(
    screen.getByRole("status", { name: "Sent prompt" }),
  ).toBeEmptyDOMElement();
  const send = screen.getByRole("button", { name: "Send message" });
  expect(send).not.toHaveAttribute("aria-pressed");
  fireEvent.click(send);
  expect(screen.getByRole("status", { name: "Sent prompt" })).toHaveTextContent(
    "Review the composer",
  );
  expect(input).toHaveValue("");
});

it("never restarts dictation from a Stop press that outlived the recording", async () => {
  function Composer() {
    const input = useRef<HTMLTextAreaElement>(null);
    const [text, setText] = useState("");
    const dictation = useComposerDictation(text, setText, "chat", false, input);
    return (
      <ComposerTurnControl
        dictation={dictation}
        activeTurn={false}
        hasContent={Boolean(text.trim())}
        sendDisabled={!text.trim()}
      />
    );
  }
  render(<Composer />);
  fireEvent.click(screen.getByRole("button", { name: "Start dictation" }));
  const stop = await screen.findByRole("button", { name: "Stop dictation" });
  expect(native.starts).toBe(1);
  fireEvent.pointerDown(stop);
  act(() => native.emit?.({ id: native.id, kind: "ended", reason: "stopped" }));
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "Start dictation" }),
    ).toBeVisible(),
  );
  fireEvent.click(stop);
  expect(native.starts).toBe(1);
});
