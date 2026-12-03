import type { DiffLine, FileDiff } from "../../domain/workbench";

export type SplitDiffRow =
  | { kind: "header"; header: string }
  | {
      kind: "pair";
      left: DiffLine | null;
      right: DiffLine | null;
      changed: boolean;
    };

export interface AlignedSplitDiff {
  rows: readonly SplitDiffRow[];
  clipped: boolean;
}

/**
 * Pure hunk-to-side-by-side row pairing for Split diff view.
 * Pairs contiguous removed/added blocks within each hunk while preserving
 * context alignment and enforcing the same max-line cap as unified DiffHunks.
 */
export function alignSplitDiff(
  diff: FileDiff,
  maxLines = 16_000,
): AlignedSplitDiff {
  let remaining = Math.max(0, maxLines);
  let clipped = diff.truncated;
  const rows: SplitDiffRow[] = [];

  for (const hunk of diff.hunks) {
    const take = Math.min(hunk.lines.length, remaining);
    if (take < hunk.lines.length) clipped = true;
    remaining -= take;
    if (!take) continue;

    rows.push({ kind: "header", header: hunk.header });

    let index = 0;
    let lastSide: "left" | "right" = "left";
    while (index < take) {
      const current = hunk.lines[index]!;
      if (current.kind === "context") {
        rows.push({
          kind: "pair",
          left: current,
          right: current,
          changed: false,
        });
        lastSide = "right";
        index += 1;
        continue;
      }

      if (current.kind === "meta") {
        rows.push({
          kind: "pair",
          left: lastSide === "left" ? current : null,
          right: lastSide === "right" ? current : null,
          changed: false,
        });
        index += 1;
        continue;
      }

      const removed: DiffLine[] = [];
      const added: DiffLine[] = [];
      while (index < take && hunk.lines[index]!.kind === "removed") {
        removed.push(hunk.lines[index]!);
        index += 1;
      }
      while (index < take && hunk.lines[index]!.kind === "added") {
        added.push(hunk.lines[index]!);
        index += 1;
      }

      const span = Math.max(removed.length, added.length);
      for (let offset = 0; offset < span; offset += 1) {
        const left = removed[offset] ?? null;
        const right = added[offset] ?? null;
        rows.push({ kind: "pair", left, right, changed: true });
      }
      lastSide = added.length >= removed.length ? "right" : "left";
    }
  }

  return { rows, clipped };
}
