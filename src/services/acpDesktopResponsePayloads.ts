import type {
  FileChangeProjection,
  SafeResourceLocation,
  ToolPresentation,
} from "../domain/acp";
import type { ResourceRef } from "../domain/workbench";
import { TOOL_PROGRESS_BYTES } from "../domain/acpProjection";
import type { FilePairMetadata } from "../domain/agentDiff";
import { utf8ByteLength } from "../domain/text";
import {
  AGENT_DIFF_SIDE_BYTES,
  MAX_AGENT_DIFFS_PER_TURN,
} from "../domain/agentDiffIdentity";
import {
  isOneOf,
  isRecord,
  safeIdentifier,
  safeInt,
  safeList,
  safeNullableIdentifier,
  safeNullableText,
  safeText,
  safeCounter,
} from "./acpDesktopGuards";

export const MAX_FILE_CHANGES = MAX_AGENT_DIFFS_PER_TURN;
export const MAX_TOOL_RESOURCES = 64;
export const MAX_SEARCH_RESOURCES = 256;

export function safeResourceRef(value: unknown): ResourceRef | null {
  if (!isRecord(value)) return null;
  const rootId = safeIdentifier(value.rootId);
  const relativePath = safeText(value.relativePath, 16_384);
  return rootId && relativePath !== null ? { rootId, relativePath } : null;
}

export function safeResourceLocation(
  value: unknown,
): SafeResourceLocation | null {
  if (!isRecord(value)) return null;
  if (value.kind === "resource") {
    const resource = safeResourceRef(value.resource);
    return resource ? { kind: "resource", resource } : null;
  }
  const label = safeText(value.label, 512);
  if (
    label === null ||
    !isOneOf(value.kind, ["unavailable"] as const) ||
    !isOneOf(value.reason, [
      "ambiguousRoot",
      "foreign",
      "missing",
      "noncanonical",
      "unsupported",
    ] as const)
  ) {
    return null;
  }
  if (value.displayResource === undefined || value.displayResource === null) {
    return { kind: "unavailable", reason: value.reason, label };
  }
  if (value.reason !== "missing") return null;
  const displayResource = safeResourceRef(value.displayResource);
  if (!displayResource) return null;
  const path = displayResource.relativePath;
  if (
    !path ||
    utf8ByteLength(path) > 512 ||
    path.startsWith("/") ||
    path.includes("\\") ||
    path.includes(":") ||
    path.split("/").some((part) => !part || part === "." || part === "..") ||
    // eslint-disable-next-line no-control-regex
    /[\0-\x1f\x7f-\x9f]/.test(path)
  ) {
    return null;
  }
  return { kind: "unavailable", reason: value.reason, label, displayResource };
}

function safeNullableBoundedNumber(value: unknown): number | null | undefined {
  return value === null ? null : (safeInt(value, 0, 1_000_000) ?? undefined);
}

function safeNullableInteger(
  value: unknown,
  minimum: number,
  maximum: number,
): number | null | undefined {
  return value === undefined || value === null
    ? null
    : (safeInt(value, minimum, maximum) ?? undefined);
}

function safeFlag(value: unknown): boolean | undefined {
  if (value === undefined) return false;
  return typeof value === "boolean" ? value : undefined;
}

const safeToolResources = (value: unknown, limit: number) =>
  safeList(value, limit, safeResourceLocation) ?? undefined;

function safeOptionalText(
  value: unknown,
  maximumBytes: number,
): string | null | undefined {
  return value === undefined ? null : safeNullableText(value, maximumBytes);
}

function safeOptionalResourceLocation(
  value: unknown,
): SafeResourceLocation | null | undefined {
  if (value === undefined || value === null) return null;
  return safeResourceLocation(value) ?? undefined;
}

export function safeFileChange(value: unknown): FileChangeProjection | null {
  if (!isRecord(value)) return null;
  const pair = safeFilePair(value);
  const resource = safeResourceLocation(value.resource);
  const originalResource =
    value.originalResource === null
      ? null
      : (safeResourceLocation(value.originalResource) ?? undefined);
  const summary = safeText(value.summary, 65_536);
  const additions = safeNullableBoundedNumber(value.additions);
  const deletions = safeNullableBoundedNumber(value.deletions);
  if (
    !resource ||
    !pair ||
    (pair.pairState === "available" && resource.kind !== "resource") ||
    originalResource === undefined ||
    summary === null ||
    additions === undefined ||
    deletions === undefined ||
    !isOneOf(value.operation, [
      "created",
      "updated",
      "deleted",
      "renamed",
      "unknown",
    ] as const)
  ) {
    return null;
  }
  return {
    ...pair,
    resource,
    operation: value.operation,
    originalResource,
    summary,
    additions,
    deletions,
  };
}

function safeFilePair(value: Record<string, unknown>): FilePairMetadata | null {
  // Only an entirely absent field set is a legacy summary. A partial new
  // snapshot declaration must never be silently downgraded into an action.
  if (
    value.pairState === undefined &&
    ["snapshotRevision", "oldBytes", "newBytes", "contentDigest"].every(
      (key) => value[key] === undefined,
    )
  )
    return {};
  if (
    value.pairState === "unavailable" ||
    value.pairState === "summaryTruncated"
  ) {
    return value.snapshotRevision === "0" &&
      value.oldBytes === null &&
      value.newBytes === null &&
      value.contentDigest === null
      ? {
          pairState: value.pairState,
          snapshotRevision: "0",
          oldBytes: null,
          newBytes: null,
          contentDigest: null,
        }
      : null;
  }
  const snapshotRevision = safeCounter(value.snapshotRevision, false);
  const oldBytes = safeInt(value.oldBytes, 0, AGENT_DIFF_SIDE_BYTES);
  const newBytes = safeInt(value.newBytes, 0, AGENT_DIFF_SIDE_BYTES);
  if (
    value.pairState !== "available" ||
    !snapshotRevision ||
    oldBytes === null ||
    newBytes === null ||
    typeof value.contentDigest !== "string" ||
    !/^[0-9a-f]{64}$/.test(value.contentDigest)
  )
    return null;
  return {
    pairState: "available",
    snapshotRevision,
    oldBytes,
    newBytes,
    contentDigest: value.contentDigest,
  };
}

export function safeToolPresentation(value: unknown): ToolPresentation | null {
  if (!isRecord(value)) return null;
  const label = safeText(value.label, 512);
  if (label === null) return null;
  const { kind } = value;
  const toolRes = (k: keyof typeof value = "resources") =>
    safeToolResources(value[k], MAX_TOOL_RESOURCES);
  const optSummary = () => safeOptionalText(value.summary, 16_384);
  const ok = <T extends Record<string, unknown>>(
    fields: T,
    valid = true,
  ): ToolPresentation | null =>
    valid && Object.values(fields).every((v) => v !== undefined)
      ? ({ kind, label, ...fields } as ToolPresentation)
      : null;
  switch (kind) {
    case "webSearch":
      return { kind, label };
    case "read":
    case "edit":
    case "delete":
    case "imageView":
      return ok({ resources: toolRes() });
    case "move":
      return ok({
        resources: toolRes(),
        originalResources: toolRes("originalResources"),
      });
    case "search": {
      const querySummary = safeText(value.querySummary, 16_384);
      return ok(
        {
          querySummary,
          resources: safeToolResources(value.resources, MAX_SEARCH_RESOURCES),
          matchCount: safeNullableInteger(value.matchCount, 0, 4_294_967_295),
          truncated: safeFlag(value.truncated),
        },
        querySummary !== null,
      );
    }
    case "execute": {
      const act = value.activity;
      return ok({
        summary: optSummary(),
        cwd: safeOptionalResourceLocation(value.cwd),
        exitCode: safeNullableInteger(
          value.exitCode,
          -2_147_483_648,
          2_147_483_647,
        ),
        outputTail: safeOptionalText(value.outputTail, 16_384),
        outputTruncated: safeFlag(value.outputTruncated),
        resources: toolRes(),
        activity:
          act === undefined
            ? "ordinary"
            : isOneOf(act, ["ordinary", "declaredTest"] as const)
              ? act
              : undefined,
      });
    }
    case "fetch":
      return ok({
        url: safeOptionalText(value.url, 4_096),
        summary: optSummary(),
      });
    case "think":
      return ok({ summary: optSummary() });
    case "switchMode":
      return ok({
        modeId: safeOptionalText(value.modeId, 512),
        modeLabel: safeOptionalText(value.modeLabel, 512),
      });
    case "mcp": {
      const serverLabel = safeText(value.serverLabel, 512);
      const toolLabel = safeText(value.toolLabel, 512);
      const progress =
        value.progress === undefined
          ? null
          : typeof value.progress === "string" && value.progress !== ""
            ? (safeText(value.progress, TOOL_PROGRESS_BYTES) ?? undefined)
            : undefined;
      return ok(
        {
          serverLabel,
          toolLabel,
          argumentsSummary: safeOptionalText(value.argumentsSummary, 16_384),
          resultSummary: safeOptionalText(value.resultSummary, 16_384),
          ...(progress === null ? {} : { progress }),
        },
        serverLabel !== null && toolLabel !== null && progress !== undefined,
      );
    }
    case "subagent": {
      const activityId = safeNullableIdentifier(value.activityId);
      const tl = value.taskLifecycle;
      return ok(
        {
          ...(tl === undefined ? {} : { taskLifecycle: tl }),
          activityId,
        },
        tl === undefined || typeof tl === "boolean",
      );
    }
    case "other":
      return ok({
        rawKind: safeOptionalText(value.rawKind, 128),
        summary: optSummary(),
      });
    default: {
      const rawKind =
        typeof value.kind === "string"
          ? (safeText(value.kind, 128) ?? null)
          : safeOptionalText(value.rawKind, 128);
      return {
        kind: "other",
        label,
        rawKind: rawKind ?? null,
        summary: optSummary() ?? null,
      };
    }
  }
}
