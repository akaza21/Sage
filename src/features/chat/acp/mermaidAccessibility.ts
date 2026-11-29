const DIAGRAM_KINDS: Record<string, { label: string; svgLabel: string }> = {
  graph: { label: "Flowchart", svgLabel: "Mermaid diagram" },
  flowchart: { label: "Flowchart", svgLabel: "Mermaid diagram" },
  sequencediagram: {
    label: "Sequence diagram",
    svgLabel: "Mermaid sequence diagram",
  },
  classdiagram: { label: "Class diagram", svgLabel: "Mermaid class diagram" },
  statediagram: { label: "State diagram", svgLabel: "Mermaid state diagram" },
  "statediagram-v2": {
    label: "State diagram",
    svgLabel: "Mermaid state diagram",
  },
  erdiagram: { label: "ER diagram", svgLabel: "Mermaid ER diagram" },
  pie: { label: "Pie chart", svgLabel: "Mermaid pie chart" },
  gantt: { label: "Gantt chart", svgLabel: "Mermaid gantt chart" },
  mindmap: { label: "Mindmap", svgLabel: "Mermaid mindmap diagram" },
  gitgraph: { label: "Git graph", svgLabel: "Mermaid git graph" },
};

function cleanNodeText(raw: string): string {
  return raw
    .trim()
    .replace(/^["'`]|["'`]$/g, "")
    .slice(0, 64);
}

function extractNodeSummary(source: string): string[] {
  const labels: string[] = [];
  const seen = new Set<string>();
  const push = (value: string) => {
    const clean = cleanNodeText(value);
    if (!clean || seen.has(clean)) return;
    seen.add(clean);
    labels.push(clean);
  };

  for (const line of source.split(/\r?\n/u).slice(1, 32)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("%%")) continue;
    for (const match of trimmed.matchAll(
      /\b([A-Za-z0-9_-]+)\s*(?:\[\[([^\]]+)\]\]|\[([^\]]+)\]|\(([^)]+)\)|\{([^}]+)\})/gu,
    )) {
      const label = match[2] ?? match[3] ?? match[4] ?? match[5];
      if (label) push(label);
    }
    const edgeMatch =
      /^\s*([A-Za-z0-9_*[\]-]+)\s*(?:--+>?|==+>?|\.\.+>?|->>|-->>)\s*([A-Za-z0-9_*[\]-]+)/u.exec(
        trimmed,
      );
    if (edgeMatch) {
      push(edgeMatch[1]);
      push(edgeMatch[2]);
    }
    const participantMatch =
      /^\s*(?:participant|actor|class|state)\s+([A-Za-z0-9_.-]+)/iu.exec(
        trimmed,
      );
    if (participantMatch) {
      push(participantMatch[1]);
    }
    if (labels.length >= 2) break;
  }
  return labels.slice(0, 2);
}

export function diagramKindMeta(source: string): {
  label: string;
  svgLabel: string;
} {
  const firstWord =
    source
      .split(/\r?\n/u)
      .map((line) => line.trim())
      .find((line) => line.length > 0 && !line.startsWith("%%"))
      ?.split(/\s+/u)[0]
      ?.toLowerCase() ?? "";
  return (
    DIAGRAM_KINDS[firstWord] ?? {
      label: "Diagram",
      svgLabel: "Mermaid diagram",
    }
  );
}

export function mermaidAccessibility(source: string): {
  name: string;
  svgLabel: string;
  description: string;
} {
  const trimmed = source.trim();
  const meta = diagramKindMeta(trimmed);
  if (!trimmed) {
    return {
      name: "Diagram source: empty",
      svgLabel: meta.svgLabel,
      description: "",
    };
  }
  const nodes = extractNodeSummary(trimmed);
  const summary =
    nodes.length > 0
      ? nodes.join(", ")
      : trimmed.slice(0, 64).replace(/\s+/gu, " ");
  return {
    name: `Diagram: ${summary}`,
    svgLabel: meta.svgLabel,
    description: `${meta.label}${nodes.length > 0 ? `: ${nodes.join("; ")}` : ""}`,
  };
}
