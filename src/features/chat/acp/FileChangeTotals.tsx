type LineChanges = { additions: number | null; deletions: number | null };

function lineChangeTotal(
  changes: readonly LineChanges[],
  side: keyof LineChanges,
) {
  return changes.reduce<number | null>(
    (total, change) =>
      total === null || change[side] === null ? null : total + change[side],
    0,
  );
}

export function FileChangeTotals({
  changes,
  incomplete = false,
}: {
  changes: readonly LineChanges[];
  incomplete?: boolean;
}) {
  if (!changes.length || incomplete) return null;
  const additions = lineChangeTotal(changes, "additions");
  const deletions = lineChangeTotal(changes, "deletions");
  if (additions === null && deletions === null) return null;
  return (
    <span className="acp-file-changes__totals" aria-label="Line changes">
      {additions !== null ? (
        <span className="acp-file-changes__additions">+{additions}</span>
      ) : null}
      {deletions !== null ? (
        <span className="acp-file-changes__deletions">-{deletions}</span>
      ) : null}
    </span>
  );
}

export function rootDisplayName(
  rootLabels: Readonly<Record<string, string>>,
  rootId: string,
): string {
  const projected = Object.hasOwn(rootLabels, rootId)
    ? rootLabels[rootId]
    : null;
  return typeof projected === "string" && projected.length > 0
    ? projected
    : rootId;
}

export const CHAT_FILE_CHIP_NAME_CAP = 48;

const CHAT_FILE_CHIP_COUNT_CAP = 999;

export function chatFileChipCount(
  sign: "+" | "-",
  value: number | null,
): string | null {
  if (value === null) return null;
  if (value > CHAT_FILE_CHIP_COUNT_CAP) {
    return `${sign}${CHAT_FILE_CHIP_COUNT_CAP}+`;
  }
  return `${sign}${value}`;
}
