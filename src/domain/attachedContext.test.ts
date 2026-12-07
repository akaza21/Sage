import { describe, expect, it } from "vitest";

import type { AgentDiffRef } from "./agentDiff";
import {
  attachedContextKey,
  diffLineCommentContext,
  MAX_ATTACHED_CONTEXT_NOTE_BYTES,
  MAX_ATTACHED_CONTEXTS_PER_TURN,
  parseDiffLineCommentContext,
  validateAttachedContexts,
  parseBrowserPageContext,
  parseImageAttachedContext,
} from "./attachedContext";
import {
  MAX_ARTIFACT_COMMENT_BYTES,
  parseArtifactAnnotationContext,
} from "./artifactAnnotationContext";

const ref = {
  projectId: "project-a",
  chatId: "chat-a",
  sessionId: "session-a",
  runtimeEpoch: "1",
  turnId: "turn-a",
  itemId: "item-a",
  diffOrdinal: 0,
  snapshotRevision: "1",
  rootId: "root-a",
  relativePath: "src/app.ts",
  contentDigest: "a".repeat(64),
} as AgentDiffRef;

describe("attached browser page context", () => {
  it("admits a bounded page snapshot as untrusted context and rejects forged display controls", () => {
    const page = {
      kind: "browserPage" as const,
      tabId: "browser-1",
      url: "https://example.com/article",
      title: "Example article",
      text: "A short article",
    };
    expect(parseBrowserPageContext(page)).toEqual(page);
    expect(validateAttachedContexts([page])).toEqual([page]);
    expect(
      parseBrowserPageContext({ ...page, title: "forged\n- item" }),
    ).toBeNull();
    expect(
      parseBrowserPageContext({ ...page, text: "a".repeat(4097) }),
    ).toBeNull();
    expect(
      parseBrowserPageContext({ ...page, url: "file:///secret" }),
    ).toBeNull();
  });
});

describe("attached image reference", () => {
  const image = {
    kind: "image" as const,
    artifactId: "a77c3f00-487c-40b5-87ac-236de6843bd1",
    mediaType: "image/png" as const,
    width: 1200,
    height: 800,
    byteLength: 1_024_000,
    sha256: "a".repeat(64),
    label: "Page screenshot",
  };

  it("admits only a bounded opaque image reference, never image bytes or a path", () => {
    expect(parseImageAttachedContext(image)).toEqual(image);
    expect(validateAttachedContexts([image])).toEqual([image]);
    expect(
      parseImageAttachedContext({ ...image, path: "C:\\secret.png" }),
    ).toBeNull();
    expect(
      parseImageAttachedContext({
        ...image,
        dataUrl: "data:image/png;base64,AAAA",
      }),
    ).toBeNull();
    expect(parseImageAttachedContext({ ...image, width: 2049 })).toBeNull();
    expect(
      parseImageAttachedContext({ ...image, byteLength: 4 * 1024 * 1024 + 1 }),
    ).toBeNull();
  });
});

describe("attached diff context", () => {
  it("reuses and validates immutable AgentDiffRef identity", () => {
    expect(diffLineCommentContext(ref, "new", 27, 31, " Keep this ")).toEqual({
      kind: "diffLineComment",
      diffRef: ref,
      side: "new",
      startLine: "27",
      endLine: "31",
      note: "Keep this",
    });
    expect(
      parseDiffLineCommentContext({
        kind: "diffLineComment",
        diffRef: { ...ref, relativePath: "C:\\secret.txt" },
        side: "new",
        startLine: "27",
        endLine: "31",
        note: "No",
      }),
    ).toBeNull();
  });

  it("enforces the list and note UTF-8 byte caps", () => {
    const context = diffLineCommentContext(ref, "old", 1, 1, "note");
    expect(
      validateAttachedContexts(
        Array.from({ length: MAX_ATTACHED_CONTEXTS_PER_TURN }, () => context),
      ),
    ).toHaveLength(MAX_ATTACHED_CONTEXTS_PER_TURN);
    expect(() =>
      validateAttachedContexts(
        Array.from(
          { length: MAX_ATTACHED_CONTEXTS_PER_TURN + 1 },
          () => context,
        ),
      ),
    ).toThrow(/entries exceed/);
    for (const unsafe of [
      { note: "first\n- forged" },
      { note: "hidden‮note" },
      { diffRef: { ...ref, relativePath: "src/ok\n- forged.ts" } },
    ]) {
      expect(parseDiffLineCommentContext({ ...context, ...unsafe })).toBeNull();
    }
    expect(
      parseDiffLineCommentContext({
        ...context,
        note: "é".repeat(MAX_ATTACHED_CONTEXT_NOTE_BYTES / 2 + 1),
      }),
    ).toBeNull();
  });

  it("rejects raw controls, line separators, and every bidi control before trimming", () => {
    const context = diffLineCommentContext(ref, "new", 1, 1, "note");
    const codes = [
      ...Array.from({ length: 32 }, (_, index) => index),
      ...Array.from({ length: 33 }, (_, index) => index + 0x7f),
      0x061c,
      0x200e,
      0x200f,
      0x2028,
      0x2029,
      ...Array.from({ length: 5 }, (_, index) => index + 0x202a),
      ...Array.from({ length: 4 }, (_, index) => index + 0x2066),
    ];
    for (const code of codes) {
      const character = String.fromCodePoint(code);
      for (const text of [
        `${character}note`,
        `no${character}te`,
        `note${character}`,
      ]) {
        expect(
          parseDiffLineCommentContext({ ...context, note: text }),
        ).toBeNull();
        expect(
          parseDiffLineCommentContext({
            ...context,
            diffRef: { ...ref, relativePath: text },
          }),
        ).toBeNull();
      }
    }
  });

  it("keys diff line comment contexts deterministically by content", () => {
    const context = diffLineCommentContext(ref, "new", 3, 3, "note");
    expect(attachedContextKey(context)).toBe(
      attachedContextKey({ ...context }),
    );
    expect(attachedContextKey(context)).not.toBe(
      attachedContextKey({ ...context, note: "other" }),
    );
  });
});

describe("attached artifact annotation context", () => {
  const validAnnotation = {
    kind: "artifactAnnotation" as const,
    artifactId: "plan-1",
    annotationId: "note-1",
    title: "Architecture Plan",
    version: "2",
    quote: "Keep Rust and SQLite as durable truth.",
    anchor: "heading:design#offset:42",
    comment: "Add rollback criteria here.",
  };

  it("admits valid artifact annotations and rejects forged or out-of-range fields", () => {
    expect(parseArtifactAnnotationContext(validAnnotation)).toEqual(
      validAnnotation,
    );
    expect(validateAttachedContexts([validAnnotation])).toEqual([
      validAnnotation,
    ]);
    expect(
      parseArtifactAnnotationContext({ ...validAnnotation, version: "0" }),
    ).toBeNull();
    expect(
      parseArtifactAnnotationContext({ ...validAnnotation, version: "21" }),
    ).toBeNull();
    expect(
      parseArtifactAnnotationContext({ ...validAnnotation, comment: "   " }),
    ).toBeNull();
    expect(
      parseArtifactAnnotationContext({
        ...validAnnotation,
        comment: "a".repeat(MAX_ARTIFACT_COMMENT_BYTES + 1),
      }),
    ).toBeNull();
    expect(
      parseArtifactAnnotationContext({
        ...validAnnotation,
        title: "bad\u202etitle",
      }),
    ).toBeNull();
    expect(
      parseArtifactAnnotationContext({
        ...validAnnotation,
        extra: "forged",
      }),
    ).toBeNull();
  });
});
