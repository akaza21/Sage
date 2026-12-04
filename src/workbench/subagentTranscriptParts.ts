import type { AcpItem, ToolPresentation } from "../domain/acp";
import type { ChildTranscript } from "../services/acpChildTranscript";

export const MAX_VISIBLE_CHILD_ITEMS = 256;

export type ChildRead = Extract<ChildTranscript, { turns: unknown }>;
export type SubagentReadValue = ChildTranscript | "error" | "loading";

export function childRows(read: ChildRead | undefined) {
  const seen = new Set<string>();
  const rows: AcpItem[] = [];
  for (const childTurn of read?.turns ?? [])
    for (const child of childTurn.items) {
      if (seen.has(child.id)) continue;
      seen.add(child.id);
      rows.push(child);
    }
  return rows;
}

const WORK_KINDS = new Set<AcpItem["kind"]>([
  "toolCall",
  "thoughtSummary",
  "plan",
  "collaboration",
]);

export function normalizeChildItem(item: AcpItem): AcpItem {
  if (item.kind !== "toolCall") return item;
  const raw = item.payload.presentation as Partial<ToolPresentation> & {
    summary?: string | null;
  };
  const kind = raw.kind;
  const lifecycle = (item as { lifecycle?: string }).lifecycle;
  const toolState =
    item.toolState ??
    (lifecycle === "completed"
      ? "completed"
      : lifecycle === "failed" || lifecycle === "cancelled"
        ? "failed"
        : "running");
  let presentation: ToolPresentation;
  if (!kind) {
    presentation = {
      kind: "other",
      rawKind: null,
      label: raw.label ?? "Tool call",
      summary: raw.summary ?? null,
    };
  } else if (
    kind === "read" ||
    kind === "edit" ||
    kind === "delete" ||
    kind === "imageView" ||
    kind === "execute" ||
    kind === "search"
  ) {
    presentation = {
      ...raw,
      kind,
      resources: raw.resources ?? [],
    } as ToolPresentation;
  } else if (kind === "move") {
    presentation = {
      ...raw,
      kind,
      resources: raw.resources ?? [],
      originalResources:
        (raw as Extract<ToolPresentation, { kind: "move" }>)
          .originalResources ?? [],
    } as ToolPresentation;
  } else {
    presentation = raw as ToolPresentation;
  }
  return {
    ...item,
    toolState,
    payload: { ...item.payload, presentation },
  };
}

export function splitTranscriptParts(
  visible: readonly AcpItem[],
  settled: boolean,
) {
  const promptItems: AcpItem[] = [];
  const rest: AcpItem[] = [];
  for (const entry of visible) {
    if (
      rest.length === 0 &&
      entry.kind === "text" &&
      entry.payload.role === "user"
    ) {
      promptItems.push(entry);
    } else {
      rest.push(entry);
    }
  }
  let finalAnswerIndex = -1;
  for (let i = rest.length - 1; i >= 0; i -= 1) {
    const c = rest[i];
    if (
      c.kind === "text" &&
      c.payload.role === "assistant" &&
      c.payload.text.trim().length > 0
    ) {
      finalAnswerIndex = i;
      break;
    }
  }
  const workEnd = finalAnswerIndex >= 0 ? finalAnswerIndex : rest.length;
  const hasCollapsibleWork =
    settled && rest.slice(0, workEnd).some((e) => WORK_KINDS.has(e.kind));
  if (!hasCollapsibleWork) {
    return {
      promptItems,
      workItems: [] as AcpItem[],
      remainderItems: rest,
    };
  }
  const workItems: AcpItem[] = [];
  const remainderItems: AcpItem[] = [];
  for (const [index, entry] of rest.entries()) {
    if (index < workEnd && WORK_KINDS.has(entry.kind)) {
      workItems.push(entry);
    } else {
      remainderItems.push(entry);
    }
  }
  return { promptItems, workItems, remainderItems };
}
