import { describe, expect, it } from "vitest";
import {
  applySelectionMove,
  applySpeech,
  applyUserEdit,
  createReconcilerState,
  fullSessionTranscript,
  setComposing,
} from "./dictationReconciler";

const OPTS = { maxBytes: 16_384, singleLine: false };

describe("dictationReconciler", () => {
  it("streams partials and finals into the caret without losing surrounding text", () => {
    let s = createReconcilerState("Hello world", 5, 5);
    let r = applySpeech(
      s,
      { utteranceId: 1, text: "beautiful", isFinal: false },
      OPTS,
    );
    s = r.state;
    expect(s.text).toBe("Hello beautiful world");
    expect(s.activeSpan).not.toBeNull();

    r = applySpeech(
      s,
      { utteranceId: 1, text: "wonderful new", isFinal: true },
      OPTS,
    );
    s = r.state;
    expect(s.text).toBe("Hello wonderful new world");
    expect(s.activeSpan).toBeNull();
    expect(fullSessionTranscript(s)).toBe("wonderful new");
  });

  it("Case A: preserves user edits strictly before an active partial span without stealing caret", () => {
    let s = createReconcilerState("draft: ", 7, 7);
    s = applySpeech(
      s,
      { utteranceId: 1, text: "fixing bug", isFinal: false },
      OPTS,
    ).state;
    expect(s.text).toBe("draft: fixing bug");

    // User moves caret to the start and types "[P0] "
    s = applySelectionMove(s, 0, 0);
    const edit = applyUserEdit(s, "[P0] draft: fixing bug", 5, 5);
    expect(edit.sealedUtteranceId).toBeNull();
    s = edit.state;

    // Next partial updates ONLY the dictated span and keeps the user's caret at offset 5
    const r = applySpeech(
      s,
      { utteranceId: 1, text: "fixing login bug", isFinal: true },
      OPTS,
    );
    expect(r.state.text).toBe("[P0] draft: fixing login bug");
    expect(r.state.selectionStart).toBe(5);
    expect(r.state.selectionEnd).toBe(5);
  });

  it("Case B: preserves user edits strictly after an active partial span", () => {
    let s = createReconcilerState("start  end", 6, 6);
    s = applySpeech(
      s,
      { utteranceId: 1, text: "middle", isFinal: false },
      OPTS,
    ).state;
    expect(s.text).toBe("start middle end");

    // User edits after the active span ("end" -> "end!")
    const edit = applyUserEdit(s, "start middle end!", 17, 17);
    expect(edit.sealedUtteranceId).toBeNull();
    s = edit.state;

    const r = applySpeech(
      s,
      { utteranceId: 1, text: "middle part", isFinal: true },
      OPTS,
    );
    expect(r.state.text).toBe("start middle part end!");
    // Caret rides cleanly with the shifted suffix
    expect(r.state.selectionStart).toBe(22);
    expect(r.state.selectionEnd).toBe(22);
  });

  it("Case C (Freeze-and-Split): editing inside an active partial seals it and starts a fresh utterance at caret", () => {
    let s = createReconcilerState("", 0, 0);
    s = applySpeech(
      s,
      { utteranceId: 1, text: "fix the auth bug", isFinal: false },
      OPTS,
    ).state;
    expect(s.text).toBe("fix the auth bug");

    // User backspaces "auth" and replaces with "OAuth" right inside the partial span
    const edit = applyUserEdit(s, "fix the OAuth bug", 13, 13);
    expect(edit.sealedUtteranceId).toBe(1);
    s = edit.state;
    expect(s.activeSpan).toBeNull();

    // Late partial/final for sealed utteranceId=1 MUST be ignored (never overwrites user edit!)
    const late = applySpeech(
      s,
      { utteranceId: 1, text: "fix the auth bug now", isFinal: true },
      OPTS,
    );
    expect(late.changed).toBe(false);
    expect(late.state.text).toBe("fix the OAuth bug");

    // Subsequent speech under utteranceId=2 streams cleanly at the user's caret (13)
    const fresh = applySpeech(
      late.state,
      { utteranceId: 2, text: "token", isFinal: true },
      OPTS,
    );
    expect(fresh.state.text).toBe("fix the OAuth token bug");
  });

  it("defers incoming speech during IME composition and replays on compositionEnd", () => {
    let s = createReconcilerState("hi ", 3, 3);
    s = setComposing(s, true, OPTS).state;
    const during = applySpeech(
      s,
      { utteranceId: 1, text: "there", isFinal: true },
      OPTS,
    );
    expect(during.changed).toBe(false);
    expect(during.state.text).toBe("hi ");

    const after = setComposing(during.state, false, OPTS);
    expect(after.changed).toBe(true);
    expect(after.state.text).toBe("hi there");
  });

  it("sanitizes newlines for single-line inputs", () => {
    const s = createReconcilerState("", 0, 0);
    const r = applySpeech(
      s,
      { utteranceId: 1, text: "first line\nsecond line", isFinal: true },
      { maxBytes: 4096, singleLine: true },
    );
    expect(r.state.text).toBe("first line second line");
  });

  it("splits cleanly at UTF-8 byte cap and returns overflow text for clipboard fallback", () => {
    const s = createReconcilerState("hello", 5, 5);
    const r = applySpeech(
      s,
      {
        utteranceId: 1,
        text: "world extra words that overflow",
        isFinal: true,
      },
      { maxBytes: 12, singleLine: false },
    );
    // "hello" (5) + " " (1) + "world" (5) = 11 bytes <= 12
    expect(r.state.text).toBe("hello world");
    expect(r.overflowText).toBe("extra words that overflow");
  });
});
