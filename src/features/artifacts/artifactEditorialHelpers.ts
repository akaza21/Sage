import type { MarkdownPreviewBlock } from "../files/markdownPreview";

export const EDITORIAL_ZOOM_STEPS = [75, 85, 100, 115, 125, 150] as const;

export interface ArtifactHeadingEntry {
  id: string;
  blockIndex: number;
  level: number;
  text: string;
}

export function extractMarkdownHeadings(
  blocks: readonly MarkdownPreviewBlock[],
): ArtifactHeadingEntry[] {
  const headings: ArtifactHeadingEntry[] = [];
  blocks.forEach((block, blockIndex) => {
    if (block.kind !== "heading") return;
    const text = block.text.trim();
    if (!text) return;
    headings.push({
      id: `artifact-heading-${blockIndex}`,
      blockIndex,
      level: block.level,
      text,
    });
  });
  return headings;
}

export function isPlaceholderLine(text: string): boolean {
  const trimmed = text.trim();
  return (
    trimmed.length >= 3 &&
    trimmed.length <= 160 &&
    /^\[[^[\]]{2,150}\]$/.test(trimmed)
  );
}

function normalizeMatchText(text: string): string {
  return text
    .replace(/^#+\s+/, "")
    .replace(/^[-*+]\s+/, "")
    .replace(/^\d+\.\s+/, "")
    .replace(/^>\s*/, "")
    .replace(/[`*_~]/g, "")
    .replace(/\s+/g, " ")
    .trim()
    .toLowerCase();
}

function blockSearchText(block: MarkdownPreviewBlock): string {
  if (block.kind === "paragraph" || block.kind === "heading") return block.text;
  if (block.kind === "code") return block.text;
  if (block.kind === "quote") {
    return block.children.map(blockSearchText).join(" ");
  }
  if (block.kind === "list") {
    return block.items
      .map((item) => item.children.map(blockSearchText).join(" "))
      .join(" ");
  }
  if (block.kind === "table") {
    return block.rows.map((row) => row.join(" ")).join(" ");
  }
  return "";
}

/** Finds the rendered block index corresponding to an active streaming or patched excerpt. */
export function resolveActiveBlockIndex(
  blocks: readonly MarkdownPreviewBlock[],
  activeBlockText: string | null | undefined,
  streaming: boolean,
): number | null {
  if (blocks.length === 0) return null;
  const target = activeBlockText ? normalizeMatchText(activeBlockText) : "";
  if (target.length >= 2) {
    const probe = target.slice(0, 72);
    for (let i = blocks.length - 1; i >= 0; i -= 1) {
      const candidate = normalizeMatchText(blockSearchText(blocks[i]));
      if (
        candidate &&
        (candidate.includes(probe) || probe.includes(candidate.slice(0, 48)))
      ) {
        return i;
      }
    }
  }
  if (streaming) {
    for (let i = blocks.length - 1; i >= 0; i -= 1) {
      if (blocks[i].kind !== "rule") return i;
    }
  }
  return null;
}

export function normalizeHarnessTone(
  harnessLabel: string | null | undefined,
): "claude" | "codex" | "pi" | "opencode" | "antigravity" | "agent" {
  const lower = (harnessLabel ?? "").trim().toLowerCase();
  if (lower.includes("claude")) return "claude";
  if (lower.includes("codex")) return "codex";
  if (lower === "pi" || lower.startsWith("pi ")) return "pi";
  if (lower.includes("opencode")) return "opencode";
  if (lower.includes("antigravity")) return "antigravity";
  return "agent";
}

export function formatEditorialDate(timestampMs: number): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return "";
  try {
    return new Intl.DateTimeFormat("en-US", {
      month: "short",
      day: "numeric",
      year: "numeric",
    }).format(new Date(timestampMs));
  } catch {
    return "";
  }
}
