import { useMemo } from "react";
import { useAgentArtifactFollowStore } from "../../../../shared/state/agentArtifactFollowStore";
import type { SafeResourceLocation, AcpItem } from "../../../../domain/acp";
import {
  extractAdmittedBrowseUrl,
  type HarnessBrowseUrl,
} from "../../../../domain/harnessBrowseUrl";
import { harnessBrowseOwner } from "../../../../shared/state/harnessBrowseOwner";
import { ChatFileChip } from "./FileChip";
import { chatFileChipBasename } from "./FileChip";
import { ChatCodeBlock } from "../turns/ChatCodeBlock";
import { readableErrorText } from "../turns/statusSemantics";
import type { AgentArtifactOpenIntent } from "../../../../domain/agentArtifact";
import type { ResourceRef } from "../../../../domain/resource";

function ToolResult({
  item,
  output = item.payload.outputSummary,
  plain = false,
}: Pick<ToolItemProps, "item"> & { output?: string | null; plain?: boolean }) {
  const language = useMemo(() => {
    if (!output || plain || item.toolState === "failed") return "plaintext";
    if (!/^[[{]/.test(output.trim())) return "plaintext";
    try {
      return JSON.parse(output) ? "json" : "plaintext";
    } catch {
      // Not JSON (or clipped); shown as plain text.
      return "plaintext";
    }
  }, [item.toolState, output, plain]);
  if (!output) return null;
  if (item.toolState === "failed")
    return (
      <div className="acp-tool-error" role="alert">
        {readableErrorText(output) ?? output}
      </div>
    );
  return (
    <div className="acp-tool-result">
      <ChatCodeBlock
        language={language}
        source={output}
        wrapInitially={plain}
      />
    </div>
  );
}
function ResourceLocations({
  locations,
  target,
  onOpenResource,
}: {
  locations: readonly SafeResourceLocation[];
  target: OpenResourceTarget;
  onOpenResource?: ToolItemProps["onOpenResource"];
}) {
  if (locations.length === 0) return null;
  return (
    <ul className="acp-resource-list" aria-label="Referenced resources">
      {locations.map((location, index) => (
        <li key={`${location.kind}:${index}`}>
          {location.kind === "resource" ? (
            chatFileChipBasename(location.resource.relativePath) ? (
              onOpenResource ? (
                <button
                  type="button"
                  className="acp-resource-action"
                  aria-label={`Open ${target} ${location.resource.relativePath}`}
                  data-resource-root-id={location.resource.rootId}
                  data-resource-relative-path={location.resource.relativePath}
                  onClick={() => onOpenResource(location.resource, target)}
                >
                  <ChatFileChip path={location.resource.relativePath} />
                </button>
              ) : (
                <ChatFileChip path={location.resource.relativePath} />
              )
            ) : (
              <span className="acp-resource-unavailable">unavailable</span>
            )
          ) : (
            <span className="acp-resource-unavailable">
              {location.reason === "missing"
                ? "File location unavailable"
                : `${location.label} · unavailable`}
            </span>
          )}
        </li>
      ))}
    </ul>
  );
}

const COMPACT_SUMMARY_CHARS = 160;

function distinctText(
  candidate: string | null | undefined,
  first?: string | null,
  second?: string | null,
): string | null {
  const trimmed = candidate?.trim();
  return trimmed && trimmed !== first?.trim() && trimmed !== second?.trim()
    ? trimmed
    : null;
}

function compactDetailTail(
  item: ToolItemProps["item"],
  first: string | null | undefined,
  second: string | null | undefined,
  allowInput: boolean,
  emptyText?: string | null,
) {
  if (item.toolState === "failed") return <ToolResult item={item} />;
  const { inputSummary, outputSummary } = item.payload;
  const text =
    distinctText(outputSummary, first, second) ??
    emptyText ??
    (allowInput ? distinctText(inputSummary, first, second) : null);
  if (!text) return null;
  if (!text.includes("\n") && text.length <= COMPACT_SUMMARY_CHARS) {
    return <p>{text}</p>;
  }
  return (
    <pre aria-label="Tool output" tabIndex={0}>
      {text}
    </pre>
  );
}

function openBrowseUrl(item: ToolItemProps["item"], browse: HarnessBrowseUrl) {
  const owner = harnessBrowseOwner();
  if (
    !owner ||
    owner.projectId !== item.projectId ||
    owner.chatId !== item.chatId ||
    owner.sessionId !== item.sessionId ||
    owner.runtimeEpoch !== item.runtimeEpoch
  ) {
    return;
  }
  void import("./dispatchBrowse").then(
    ({ CURATED_BROWSE_TOOL_NAME, invokeBrowseTool }) => {
      if (
        invokeBrowseTool(CURATED_BROWSE_TOOL_NAME, { owner, url: browse.href })
      ) {
        useAgentArtifactFollowStore.getState().pin(owner, { kind: "preview" });
      }
    },
  );
}

export function ToolItemDetails({
  item,
  compact = false,
  allowBrowse,
  onOpenResource,
}: Pick<ToolItemProps, "item" | "compact" | "allowBrowse" | "onOpenResource">) {
  const presentation = item.payload.presentation;
  switch (presentation.kind) {
    case "execute":
    case "read":
    case "edit":
    case "delete":
    case "move":
    case "imageView":
    case "search": {
      const rawQuery =
        presentation.kind === "search"
          ? distinctText(presentation.querySummary, presentation.label)
          : null;
      const distinctQuery =
        rawQuery &&
        compact &&
        presentation.label.trim().endsWith(` ${rawQuery}`)
          ? null
          : rawQuery;
      const resources = presentation.resources ?? [];
      const matches =
        presentation.kind === "search" ? presentation.matchCount : null;
      const emptyMatch =
        matches !== null && !distinctQuery && !resources.length
          ? matches
            ? `${matches} ${matches === 1 ? "match" : "matches"}`
            : "No matches found"
          : null;
      return (
        <>
          {distinctQuery ? <p>{distinctQuery}</p> : null}
          <ResourceLocations
            locations={resources}
            target="file"
            onOpenResource={onOpenResource}
          />
          {(presentation.kind === "search" ||
            presentation.kind === "imageView") &&
            (compact
              ? compactDetailTail(
                  item,
                  presentation.label,
                  distinctQuery,
                  !distinctQuery && !resources.length,
                  emptyMatch,
                )
              : item.toolState === "failed" && <ToolResult item={item} />)}
        </>
      );
    }
    case "webSearch":
      return (
        <ToolResult
          item={item}
          plain
          output={
            item.payload.outputSummary ||
            (item.toolState === "failed" ? null : item.payload.inputSummary)
          }
        />
      );
    case "mcp":
      return <ToolResult item={item} />;
    case "subagent":
      return <p>Harness-owned activity</p>;
    case "fetch":
    case "think":
    case "switchMode":
    case "other": {
      const fetch = presentation.kind === "fetch";
      const summary = distinctText(
        presentation.kind === "switchMode"
          ? presentation.modeLabel
          : presentation.summary,
        presentation.label,
      );
      const rawKind =
        presentation.kind === "other"
          ? distinctText(presentation.rawKind, presentation.label)
          : null;
      const browse =
        fetch && allowBrowse !== false
          ? [
              presentation.url,
              presentation.summary,
              item.payload.inputSummary,
              item.payload.outputSummary,
            ].reduce<HarnessBrowseUrl | null>(
              (found, text) => found ?? extractAdmittedBrowseUrl(text ?? ""),
              null,
            )
          : null;
      return (
        <>
          {rawKind ? (
            <span className="acp-tool-card__raw-kind">{rawKind}</span>
          ) : null}
          {summary ? <p>{summary}</p> : null}
          {browse ? (
            <button
              type="button"
              className="acp-resource-action"
              onClick={() => openBrowseUrl(item, browse)}
            >
              Open in Sage browser
            </button>
          ) : null}
          {compact &&
            compactDetailTail(
              item,
              presentation.label,
              summary,
              !summary && !browse,
              fetch && !summary && !browse
                ? distinctText(presentation.url, presentation.label)
                : null,
            )}
        </>
      );
    }
  }
}

type ToolProjectionItem = Extract<AcpItem, { kind: "toolCall" }>;

export type OpenResourceTarget = AgentArtifactOpenIntent["target"];

export interface ToolItemProps {
  item: ToolProjectionItem;
  compact?: boolean;
  allowBrowse?: boolean;
  onOpenResource?: (resource: ResourceRef, target: OpenResourceTarget) => void;
}
