const EFFORT_LABELS: Record<string, string> = {
  low: "Low",
  medium: "Medium",
  med: "Medium",
  high: "High",
  xhigh: "Extra High",
  max: "Max",
  minimal: "Minimal",
  none: "Off",
};

const titleCase = (s: string) =>
  s.replace(/-/g, " ").replace(/\b[a-z]/g, (c) => c.toUpperCase());

export function formatModelDisplayName(raw: string): string {
  const s = raw.trim();
  if (!s) return raw;
  const low = s.toLowerCase();
  if (low === "opus" || low === "sonnet" || low === "haiku")
    return `Claude ${low[0].toUpperCase()}${low.slice(1)}`;
  const claude =
    /^claude[- ](sonnet|opus|haiku)[- ](\d+)(?:[- .](\d{1,2}))?(?:[- ]\d{8})?$/i.exec(
      s,
    );
  if (claude)
    return `Claude ${claude[1][0].toUpperCase()}${claude[1].slice(1).toLowerCase()} ${claude[2]}${claude[3] ? "." + claude[3] : ""}`;
  const m = /^(gpt|gemini)[- ](\d+(?:\.\d+)?)(?:[- ](.+))?$/i.exec(s);
  if (m) {
    const prefix = m[1].toLowerCase() === "gpt" ? "GPT-" : "Gemini ";
    return `${prefix}${m[2]}${m[3] ? " " + titleCase(m[3]) : ""}`;
  }
  return s;
}

export function formatEffortDisplayName(raw: string): string {
  const s = raw.trim();
  return s
    ? (EFFORT_LABELS[s.toLowerCase()] ?? s[0].toUpperCase() + s.slice(1))
    : raw;
}

const UNITS = [
  ["d", 86_400],
  ["h", 3_600],
  ["m", 60],
  ["s", 1],
] as const;

export function formatElapsedSeconds(totalSeconds: number): string {
  let remaining = Math.max(0, Math.round(totalSeconds));
  const parts: string[] = [];
  for (const [unit, size] of UNITS) {
    const value = Math.floor(remaining / size);
    remaining -= value * size;
    if (value) parts.push(`${value}${unit}`);
  }
  return parts.length ? parts.join(" ") : "0s";
}

export function elapsedSecondsBetween(
  startedAt: number,
  endedAt: number | null,
): number | null {
  if (
    endedAt === null ||
    !Number.isFinite(startedAt) ||
    !Number.isFinite(endedAt) ||
    endedAt < startedAt
  ) {
    return null;
  }
  return (endedAt - startedAt) / 1_000;
}
