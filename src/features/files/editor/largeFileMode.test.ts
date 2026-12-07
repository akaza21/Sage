import { Text } from "@codemirror/state";
import { describe, expect, it } from "vitest";

import { createCodeMirrorEditorRuntime } from "./CodeMirrorEditorRuntime";
import { LARGE_FILE_BYTES, LARGE_FILE_LINES } from "./editorContent";
import { isLargeFileContent } from "../fileSurfaceCommandBus";

describe("largeFileMode", () => {
  it("classifies files by byte size and line count without allocating", () => {
    expect(isLargeFileContent("const x = 1;\n")).toBe(false);
    expect(isLargeFileContent("a".repeat(LARGE_FILE_BYTES))).toBe(false);
    expect(isLargeFileContent("a".repeat(LARGE_FILE_BYTES + 1))).toBe(true);

    const exactLines = "\n".repeat(LARGE_FILE_LINES - 1);
    expect(isLargeFileContent(exactLines)).toBe(false);
    expect(isLargeFileContent(`${exactLines}\n`)).toBe(true);

    const exactText = Text.of(
      Array.from({ length: LARGE_FILE_LINES }, () => "x"),
    );
    expect(isLargeFileContent(exactText)).toBe(false);
    const overText = Text.of(
      Array.from({ length: LARGE_FILE_LINES + 1 }, () => "x"),
    );
    expect(isLargeFileContent(overText)).toBe(true);
  });

  it("mounts a >2 MiB file smoothly with expensive folding/language features degraded", () => {
    const parent = document.createElement("div");
    document.body.appendChild(parent);
    const largeContent = `${"const value = 123;\n".repeat(120_000)}`;
    expect(isLargeFileContent(largeContent)).toBe(true);

    const runtime = createCodeMirrorEditorRuntime({
      parent,
      ariaLabel: "Edit big.ts",
      path: "qa-perf-scratch/big.ts",
      content: largeContent,
      disabled: false,
      maxContentLength: 50 * 1024 * 1024,
      onChange: () => undefined,
    });

    expect(runtime.view.state.doc.length).toBe(largeContent.length);
    // Folding gutter is skipped in large-file mode.
    expect(parent.querySelector(".cm-foldGutter")).toBeNull();
    // Editing still works smoothly on large files.
    runtime.view.dispatch({ changes: { from: 0, insert: "// ok\n" } });
    expect(runtime.view.state.doc.sliceString(0, 6)).toBe("// ok\n");

    runtime.destroy();
    parent.remove();
  });
});
