import { Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { afterEach, describe, expect, it, vi } from "vitest";

import { settleLazyModules } from "../../../test/settleLazyModules";
import { DEFAULT_EDITOR_APPEARANCE } from "../../../domain/editorAppearance";
import { createCodeMirrorEditorRuntime } from "./CodeMirrorEditorRuntime";

const EDITING = {
  matchBrackets: true,
  autoClosingBrackets: true,
  folding: true,
  occurrencesHighlight: true,
  multiCursorModifier: "alt" as const,
};

afterEach(() => {
  document.body.replaceChildren();
});

function buildLargeTypeScriptDoc(lines: number): string {
  const out: string[] = [];
  for (let i = 0; i < lines; i += 4) {
    out.push(`export function handler_${i}(input: number): number {`);
    out.push(`  const doubled = input * 2;`);
    out.push(`  return doubled + ${i};`);
    out.push(`}`);
  }
  return out.slice(0, lines).join("\n") + "\n";
}

describe("CodeMirrorEditorRuntime 6,000-line scroll performance (PF-6)", () => {
  it("bounds scroll updates to visibleRanges with zero whole-doc stringify and stays well under 200ms over 150 steps", async () => {
    const parent = document.createElement("div");
    parent.style.height = "600px";
    document.body.append(parent);
    const content = buildLargeTypeScriptDoc(6_000);
    const runtime = createCodeMirrorEditorRuntime({
      parent,
      ariaLabel: "Edit large.ts",
      path: "large.ts",
      content,
      disabled: false,
      maxContentLength: 50 * 1024 * 1024,
      appearance: { ...DEFAULT_EDITOR_APPEARANCE, indentGuides: true },
      editing: EDITING,
      onChange: vi.fn(),
    });
    await settleLazyModules();
    const view = runtime.view;
    expect(view.state.doc.lines).toBeGreaterThanOrEqual(6_000);
    expect(view.dom.querySelector(".cm-foldGutter")).not.toBeNull();

    // Simulate 150 wheel scroll steps across the 6,000-line document.
    const toStringSpy = vi.spyOn(Text.prototype, "toString");
    const rectSpy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect");
    const start = performance.now();
    for (let step = 0; step < 150; step += 1) {
      view.scrollDOM.scrollTop = step * 800;
      view.scrollDOM.dispatchEvent(new Event("scroll"));
    }
    const elapsedMs = performance.now() - start;

    expect(toStringSpy).not.toHaveBeenCalled();
    // Scroll events must not force synchronous getBoundingClientRect loops per step.
    expect(rectSpy.mock.calls.length).toBeLessThan(150);
    expect(elapsedMs).toBeLessThan(200);
    // Indent guides only decorate the visible slice, not all 6,000 lines.
    expect(view.dom.querySelectorAll(".cm-indent-guide").length).toBeLessThan(
      500,
    );
    runtime.destroy();
  });

  it("batches cached tab scroll restoration via EditorView.requestMeasure", () => {
    const parent = document.createElement("div");
    document.body.append(parent);
    const onChange = vi.fn();
    const runtime = createCodeMirrorEditorRuntime({
      parent,
      ariaLabel: "Edit a.ts",
      stateKey: "tab:a",
      documentIdentity: "tab:a\0r1\0fp1",
      path: "a.ts",
      content: "alpha\n",
      disabled: false,
      maxContentLength: 1024,
      onChange,
    });
    const measureSpy = vi.spyOn(runtime.view, "requestMeasure");
    runtime.view.scrollDOM.scrollTop = 240;
    runtime.update({
      ariaLabel: "Edit b.ts",
      stateKey: "tab:b",
      documentIdentity: "tab:b\0r1\0fp2",
      path: "b.ts",
      content: "beta\n",
      disabled: false,
      maxContentLength: 1024,
      onChange,
    });
    measureSpy.mockClear();
    runtime.update({
      ariaLabel: "Edit a.ts",
      stateKey: "tab:a",
      documentIdentity: "tab:a\0r1\0fp1",
      path: "a.ts",
      content: "alpha\n",
      disabled: false,
      maxContentLength: 1024,
      onChange,
    });
    expect(measureSpy).toHaveBeenCalledWith(
      expect.objectContaining({ write: expect.any(Function) }),
    );
    expect(EditorView.findFromDOM(runtime.view.contentDOM)).toBe(runtime.view);
    runtime.destroy();
  });

  it("restores selection and scroll across tab switches for files exceeding the 32 MiB full-state cache cap", () => {
    const parent = document.createElement("div");
    document.body.append(parent);
    const onChange = vi.fn();
    // 9M chars with string base -> (9M + 9M) * 2 = ~36 MiB UTF-16 estimate > 32 MiB cap.
    const oversizedContent = "0123456789abcdef\n".repeat(560_000);
    const runtime = createCodeMirrorEditorRuntime({
      parent,
      ariaLabel: "Edit huge.log",
      stateKey: "tab:huge",
      documentIdentity: "tab:huge\0r1\0fp1",
      path: "huge.log",
      content: oversizedContent,
      disabled: false,
      maxContentLength: 50 * 1024 * 1024,
      onChange,
    });
    const originalState = runtime.view.state;
    runtime.setSelection(12_345, 12_380);
    runtime.view.scrollDOM.scrollTop = 18_500;
    runtime.view.scrollDOM.scrollLeft = 44;

    runtime.update({
      ariaLabel: "Edit small.ts",
      stateKey: "tab:small",
      documentIdentity: "tab:small\0r1\0fp2",
      path: "small.ts",
      content: "export const ok = true;\n",
      disabled: false,
      maxContentLength: 50 * 1024 * 1024,
      onChange,
    });

    const measureSpy = vi.spyOn(runtime.view, "requestMeasure");
    runtime.update({
      ariaLabel: "Edit huge.log",
      stateKey: "tab:huge",
      documentIdentity: "tab:huge\0r1\0fp1",
      path: "huge.log",
      content: oversizedContent,
      disabled: false,
      maxContentLength: 50 * 1024 * 1024,
      onChange,
    });

    // Oversized full EditorState was NOT retained, yet selection & scroll are restored.
    expect(runtime.view.state).not.toBe(originalState);
    expect(runtime.selection()).toEqual({ start: 12_345, end: 12_380 });
    expect(runtime.view.scrollDOM.scrollTop).toBe(18_500);
    expect(runtime.view.scrollDOM.scrollLeft).toBe(44);
    expect(measureSpy).toHaveBeenCalledWith(
      expect.objectContaining({ write: expect.any(Function) }),
    );
    runtime.destroy();
  });
});
