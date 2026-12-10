import { describe, expect, it } from "vitest";
import { safeTurn } from "./acpDesktopResponseTurns";
import { safeToolPresentation } from "./acpDesktopResponsePayloads";
import { safeProjectionDelta } from "./acpDesktopProjection";

function baseItem(overrides: Record<string, unknown> = {}) {
  return {
    id: "item-1",
    projectId: "proj-1",
    chatId: "chat-1",
    sessionId: "sess-1",
    turnId: "turn-1",
    runtimeEpoch: "1",
    ordinal: 0,
    origin: "primary",
    activityId: null,
    lifecycle: "completed",
    revision: "1",
    createdAt: 100,
    updatedAt: 100,
    terminalAt: 100,
    kind: "text",
    toolState: null,
    payload: { role: "assistant", text: "ok" },
    ...overrides,
  };
}

function baseTurn(overrides: Record<string, unknown> = {}) {
  return {
    id: "turn-1",
    sessionId: "sess-1",
    runtimeEpoch: "1",
    ordinal: 0,
    state: "completed",
    deliveryState: "correlated",
    revision: "1",
    createdAt: 100,
    updatedAt: 100,
    terminalAt: 100,
    items: [baseItem()],
    activities: [],
    ...overrides,
  };
}

describe("PR 8 item-level soft-fail and soft optional decoders", () => {
  it("degrades a single oversized toolCall outputSummary to unsupported without wiping the turn", () => {
    const goodItem = baseItem({
      id: "item-good",
      ordinal: 0,
      payload: { role: "assistant", text: "Sibling message stays intact" },
    });
    const oversizedTool = baseItem({
      id: "item-huge",
      ordinal: 1,
      kind: "toolCall",
      toolState: "completed",
      payload: {
        presentation: {
          kind: "execute",
          label: "cargo test",
          summary: null,
          cwd: null,
          exitCode: 0,
          outputTail: "tail",
          outputTruncated: true,
          resources: [],
          activity: "ordinary",
        },
        inputSummary: "cargo test",
        outputSummary: "x".repeat(70_000),
      },
    });

    const decoded = safeTurn(baseTurn({ items: [goodItem, oversizedTool] }));
    expect(decoded).not.toBeNull();
    expect(decoded?.items).toHaveLength(2);
    expect(decoded?.items[0]).toMatchObject({
      id: "item-good",
      kind: "text",
      payload: { text: "Sibling message stays intact" },
    });
    expect(decoded?.items[1]).toMatchObject({
      id: "item-huge",
      kind: "unsupported",
      toolState: null,
      payload: {
        category: "toolCall",
        truncated: true,
      },
    });
  });

  it("keeps control-plane permissionRequest strictly fail-closed on malformed payloads", () => {
    const badPermission = baseItem({
      id: "perm-bad",
      kind: "permissionRequest",
      toolState: "waitingForApproval",
      payload: { requestId: "", label: 42 },
    });
    expect(safeTurn(baseTurn({ items: [badPermission] }))).toBeNull();

    const unsafeImage = baseItem({
      id: "img-svg",
      kind: "image",
      payload: {
        mediaType: "image/svg+xml",
        dataUrl: "data:image/svg+xml,<svg/>",
      },
    });
    expect(safeTurn(baseTurn({ items: [unsafeImage] }))).toBeNull();
  });

  it("maps an unknown future terminalReason.kind to other instead of returning null", () => {
    const decoded = safeTurn(
      baseTurn({
        state: "failed",
        terminalReason: {
          kind: "futureStorageReason",
          message: "History cap reached",
          remediation: "Start a new chat.",
        },
      }),
    );
    expect(decoded?.terminalReason).toEqual({
      kind: "other",
      message: "History cap reached",
      remediation: "Start a new chat.",
    });
  });

  it("decodes head+tail and spill fields softly on Execute presentations", () => {
    const baseExec = {
      kind: "execute",
      label: "cargo test",
      summary: null,
      cwd: null,
      exitCode: 0,
      outputTail: "tail\n",
      outputTruncated: true,
      resources: [],
      activity: "ordinary",
    };
    const valid = safeToolPresentation({
      ...baseExec,
      outputHead: "head\n",
      outputTotalBytes: 5_000_000,
      outputOmittedBytes: 4_934_464,
      outputOmittedLines: 61_204,
      outputSpill: {
        digest: "a".repeat(64),
        totalBytes: 5_000_000,
        lines: 61_404,
      },
    });
    expect(valid).toMatchObject({
      kind: "execute",
      outputHead: "head\n",
      outputTotalBytes: 5_000_000,
      outputOmittedBytes: 4_934_464,
      outputOmittedLines: 61_204,
      outputSpill: {
        digest: "a".repeat(64),
        totalBytes: 5_000_000,
        lines: 61_404,
      },
    });

    // Invalid optional fields drop to undefined without failing the Execute tool.
    const soft = safeToolPresentation({
      ...baseExec,
      outputHead: "h".repeat(10_000),
      outputTotalBytes: -5,
      outputOmittedBytes: "bad",
      outputOmittedLines: 1.5,
      outputSpill: { digest: "not-hex", totalBytes: 10, lines: 1 },
    });
    expect(soft).not.toBeNull();
    expect(
      soft && soft.kind === "execute" ? soft.outputHead : "fail",
    ).toBeUndefined();
    expect(
      soft && soft.kind === "execute" ? soft.outputTotalBytes : "fail",
    ).toBeUndefined();
    expect(
      soft && soft.kind === "execute" ? soft.outputOmittedBytes : "fail",
    ).toBeUndefined();
    expect(
      soft && soft.kind === "execute" ? soft.outputOmittedLines : "fail",
    ).toBeUndefined();
    expect(
      soft && soft.kind === "execute" ? soft.outputSpill : "fail",
    ).toBeUndefined();
  });

  it("degrades a single oversized item inside safeProjectionDelta instead of dropping the delta", () => {
    const delta = safeProjectionDelta({
      projectId: "proj-1",
      chatId: "chat-1",
      sessionId: "sess-1",
      projectionRevision: "5",
      turnId: "turn-1",
      items: [
        baseItem({
          id: "delta-huge",
          kind: "text",
          payload: { role: "assistant", text: "z".repeat(270_000) },
        }),
      ],
    });
    expect(delta).not.toBeNull();
    expect(delta?.items[0]).toMatchObject({
      id: "delta-huge",
      kind: "unsupported",
      payload: { category: "text", truncated: true },
    });
  });
});
