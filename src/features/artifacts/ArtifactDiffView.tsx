interface DiffLine {
  kind: "context" | "add" | "del";
  text: string;
  key: string;
}

const MAX_DIFF_LINES = 800;

function computeLineDiff(
  beforeText: string,
  afterText: string,
): { lines: DiffLine[]; truncated: boolean } {
  const oldLines = beforeText.split(/\r?\n/u);
  const newLines = afterText.split(/\r?\n/u);
  const truncated =
    oldLines.length > MAX_DIFF_LINES || newLines.length > MAX_DIFF_LINES;
  const a = oldLines.slice(0, MAX_DIFF_LINES);
  const b = newLines.slice(0, MAX_DIFF_LINES);

  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < a.length - prefix &&
    suffix < b.length - prefix &&
    a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const out: DiffLine[] = [];
  const push = (
    kind: DiffLine["kind"],
    text: string,
    oldLine: number | null,
    newLine: number | null,
  ) =>
    out.push({
      kind,
      text,
      key: `${kind}:${oldLine ?? ""}:${newLine ?? ""}`,
    });
  for (let i = 0; i < prefix; i += 1) push("context", a[i], i + 1, i + 1);
  const aMid = a.slice(prefix, a.length - suffix);
  const bMid = b.slice(prefix, b.length - suffix);

  if (aMid.length * bMid.length <= 250_000) {
    const n = aMid.length;
    const m = bMid.length;
    const dp = Array.from({ length: n + 1 }, () => new Uint16Array(m + 1));
    for (let i = n - 1; i >= 0; i -= 1) {
      for (let j = m - 1; j >= 0; j -= 1) {
        dp[i][j] =
          aMid[i] === bMid[j]
            ? dp[i + 1][j + 1] + 1
            : Math.max(dp[i + 1][j], dp[i][j + 1]);
      }
    }
    let i = 0;
    let j = 0;
    while (i < n && j < m) {
      if (aMid[i] === bMid[j]) {
        push("context", aMid[i], prefix + i + 1, prefix + j + 1);
        i += 1;
        j += 1;
      } else if (dp[i + 1][j] >= dp[i][j + 1]) {
        push("del", aMid[i], prefix + i + 1, null);
        i += 1;
      } else {
        push("add", bMid[j], null, prefix + j + 1);
        j += 1;
      }
    }
    while (i < n) {
      push("del", aMid[i], prefix + i + 1, null);
      i += 1;
    }
    while (j < m) {
      push("add", bMid[j], null, prefix + j + 1);
      j += 1;
    }
  } else {
    for (let i = 0; i < aMid.length; i += 1) {
      push("del", aMid[i], prefix + i + 1, null);
    }
    for (let j = 0; j < bMid.length; j += 1) {
      push("add", bMid[j], null, prefix + j + 1);
    }
  }

  for (let offset = 0; offset < suffix; offset += 1) {
    const oldIndex = a.length - suffix + offset;
    const newIndex = b.length - suffix + offset;
    push("context", a[oldIndex], oldIndex + 1, newIndex + 1);
  }
  return { lines: out, truncated };
}

export function ArtifactDiffView({
  previousVersion,
  currentVersion,
  previousContent,
  currentContent,
}: {
  previousVersion: number;
  currentVersion: number;
  previousContent: string;
  currentContent: string;
}) {
  const { lines, truncated } = computeLineDiff(previousContent, currentContent);
  return (
    <div
      className="artifact-diff"
      role="region"
      aria-label={`Changes from v${previousVersion} to v${currentVersion}`}
    >
      <div className="artifact-diff__banner">
        <span>{`Comparing v${previousVersion} -> v${currentVersion}`}</span>
        {truncated ? <span>Truncated at {MAX_DIFF_LINES} lines</span> : null}
      </div>
      <pre className="artifact-diff__lines">
        {lines.map((line) => (
          <div
            key={line.key}
            className={`artifact-diff__line artifact-diff__line--${line.kind}`}
          >
            <span className="artifact-diff__gutter" aria-hidden="true">
              {line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}
            </span>
            <span>{line.text || " "}</span>
          </div>
        ))}
      </pre>
    </div>
  );
}
