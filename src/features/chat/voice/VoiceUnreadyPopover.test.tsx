import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerTurnControl } from "../ComposerTurnControl";
import { useComposerDictation } from "../composerChrome";
import { DictationMicButton } from "./DictationMicButton";
import { useFieldDictation } from "./useFieldDictation";
import { useVoiceStatusStore } from "./voiceStatusStore";

const tauriInvoke = vi.fn(async () => undefined);

beforeEach(() => {
  tauriInvoke.mockReset();
  tauriInvoke.mockResolvedValue(undefined);
  Object.defineProperty(window, "__TAURI_INTERNALS__", {
    configurable: true,
    value: { invoke: tauriInvoke },
  });
  useVoiceStatusStore.setState({
    loaded: true,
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
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  vi.restoreAllMocks();
});

function ClippedComposerHarness() {
  const input = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState("");
  const dictation = useComposerDictation(text, setText, "chat-1", false, input);
  return (
    <div className="chat-dock surface surface--dock" data-testid="chat-dock">
      <form className="composer" data-testid="composer-form">
        <textarea
          ref={input}
          aria-label="Message agent"
          value={text}
          onChange={(event) => setText(event.target.value)}
        />
        <div className="composer__toolbar">
          <ComposerTurnControl
            dictation={dictation}
            activeTurn={false}
            hasContent={false}
            sendDisabled={true}
          />
        </div>
      </form>
    </div>
  );
}

function FieldMicHarness({ scope }: { scope: string }) {
  const input = useRef<HTMLInputElement>(null);
  const [text, setText] = useState("");
  const dictation = useFieldDictation({
    text,
    onTextChange: setText,
    scope,
    suspended: false,
    inputRef: input,
    singleLine: true,
  });
  return (
    <>
      <input
        ref={input}
        aria-label="Comment"
        value={text}
        onChange={(event) => setText(event.target.value)}
      />
      <DictationMicButton dictation={dictation} />
    </>
  );
}

describe("VoiceUnreadyPopover portaling and dismissal", () => {
  it("portals outside the clipped composer subtree to document.body and links trigger ARIA", async () => {
    render(<ClippedComposerHarness />);
    const dock = screen.getByTestId("chat-dock");
    const form = screen.getByTestId("composer-form");
    const trigger = screen.getByRole("button", {
      name: "Offline voice model required",
    });
    expect(trigger).toBeEnabled();
    expect(trigger).not.toHaveAttribute("aria-disabled");
    expect(trigger).toHaveAttribute("aria-haspopup", "dialog");

    fireEvent.click(trigger);

    const dialog = await screen.findByRole("dialog", {
      name: "Offline voice model required",
    });
    expect(dialog).toBeVisible();
    expect(dialog).toHaveClass(
      "menu-popover",
      "composer__popover",
      "voice-unready-popover",
    );
    expect(dialog.parentElement).toBe(document.body);
    expect(dock).not.toContainElement(dialog);
    expect(form).not.toContainElement(dialog);
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    expect(trigger).toHaveAttribute("aria-controls", dialog.id);
  });

  it("closes on Escape and restores focus to the mic trigger", async () => {
    render(<ClippedComposerHarness />);
    const trigger = screen.getByRole("button", {
      name: "Offline voice model required",
    });
    expect(trigger).toBeEnabled();
    expect(trigger).not.toHaveAttribute("aria-disabled");
    expect(trigger).toHaveAttribute("aria-haspopup", "dialog");

    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", {
      name: "Offline voice model required",
    });

    fireEvent.keyDown(dialog, { key: "Escape" });

    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "Offline voice model required" }),
      ).toBeNull(),
    );
    expect(trigger).not.toHaveAttribute("aria-expanded");
    expect(document.activeElement).toBe(trigger);
  });

  it("closes on outside pointerdown and toggles closed when clicking the mic trigger again", async () => {
    render(<ClippedComposerHarness />);
    const trigger = screen.getByRole("button", {
      name: "Offline voice model required",
    });
    expect(trigger).toBeEnabled();
    expect(trigger).not.toHaveAttribute("aria-disabled");
    expect(trigger).toHaveAttribute("aria-haspopup", "dialog");

    fireEvent.click(trigger);
    await screen.findByRole("dialog", { name: "Offline voice model required" });

    fireEvent.pointerDown(document.body);
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "Offline voice model required" }),
      ).toBeNull(),
    );

    fireEvent.click(trigger);
    await screen.findByRole("dialog", { name: "Offline voice model required" });

    fireEvent.click(trigger);
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "Offline voice model required" }),
      ).toBeNull(),
    );
  });

  it("portals to document.body from an annotation role=dialog, and into a native <dialog> top-layer", async () => {
    const { unmount } = render(
      <div
        className="browser-annotate"
        role="dialog"
        aria-label="Comment on button"
        data-testid="annotate-box"
      >
        <FieldMicHarness scope="browser-annotate" />
      </div>,
    );

    const annotateBox = screen.getByTestId("annotate-box");
    fireEvent.click(
      screen.getByRole("button", { name: "Offline voice model required" }),
    );
    const annotatePopover = await screen.findByRole("dialog", {
      name: "Offline voice model required",
    });
    expect(annotatePopover.parentElement).toBe(document.body);
    expect(annotateBox).not.toContainElement(annotatePopover);
    unmount();

    render(
      <dialog open data-testid="native-modal">
        <FieldMicHarness scope="handoff-dialog" />
      </dialog>,
    );
    const modal = screen.getByTestId("native-modal");
    fireEvent.click(
      screen.getByRole("button", { name: "Offline voice model required" }),
    );
    const modalPopover = await screen.findByRole("dialog", {
      name: "Offline voice model required",
    });
    expect(modalPopover.parentElement).toBe(modal);
  });
});
