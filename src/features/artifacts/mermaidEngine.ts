import mermaid from "mermaid";
import { sanitizeSvgMarkup, type SanitizedSvg } from "./svgSanitizer";

let initializedTheme: "dark" | "light" | null = null;
let renderCounter = 0;

const MERMAID_FONT = 'Inter, "Segoe UI", system-ui, -apple-system, sans-serif';

function activeMermaidTheme(): "dark" | "light" {
  return document.documentElement.getAttribute("data-theme") === "light"
    ? "light"
    : "dark";
}

function themeVariablesFor(mode: "dark" | "light") {
  if (mode === "light") {
    return {
      darkMode: false,
      background: "#ffffff",
      primaryColor: "#eef4fc",
      primaryTextColor: "#14161a",
      primaryBorderColor: "#2d6cdf",
      lineColor: "#525866",
      textColor: "#14161a",
      mainBkg: "#eef4fc",
      nodeBorder: "#2d6cdf",
      clusterBkg: "#f5f7fa",
      clusterBorder: "#c5ccd8",
      edgeLabelBackground: "#ffffff",
      secondaryColor: "#f3f5f8",
      secondaryTextColor: "#1f232b",
      tertiaryColor: "#eef0f4",
      noteBkgColor: "#f5f8ff",
      noteTextColor: "#1f232b",
      noteBorderColor: "#b8c7e0",
      actorBkg: "#eef4fc",
      actorBorder: "#2d6cdf",
      actorTextColor: "#14161a",
      signalColor: "#374151",
      signalTextColor: "#14161a",
      labelTextColor: "#14161a",
      fontFamily: MERMAID_FONT,
      fontSize: "14px",
    };
  }
  return {
    darkMode: true,
    background: "#111114",
    primaryColor: "#1a2433",
    primaryTextColor: "#f3f4f6",
    primaryBorderColor: "#4c9df3",
    lineColor: "#8c93a3",
    textColor: "#f3f4f6",
    mainBkg: "#1a2433",
    nodeBorder: "#4c9df3",
    clusterBkg: "#15171e",
    clusterBorder: "#3a455a",
    edgeLabelBackground: "#15171e",
    secondaryColor: "#1b1d24",
    secondaryTextColor: "#e5e7eb",
    tertiaryColor: "#15171e",
    noteBkgColor: "#1c2330",
    noteTextColor: "#e5e7eb",
    noteBorderColor: "#3a455a",
    actorBkg: "#1a2433",
    actorBorder: "#4c9df3",
    actorTextColor: "#f3f4f6",
    signalColor: "#c8cfdc",
    signalTextColor: "#f3f4f6",
    labelTextColor: "#f3f4f6",
    fontFamily: MERMAID_FONT,
    fontSize: "14px",
  };
}

function ensureInitialized() {
  const mode = activeMermaidTheme();
  if (initializedTheme === mode) return;
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    theme: "base",
    layout: "dagre",
    htmlLabels: false,
    flowchart: {
      htmlLabels: false,
      useMaxWidth: false,
      curve: "basis",
      padding: 16,
      nodeSpacing: 40,
      rankSpacing: 50,
    },
    sequence: {
      useMaxWidth: false,
    },
    state: {
      useMaxWidth: false,
    },
    er: {
      useMaxWidth: false,
    },
    class: {
      useMaxWidth: false,
    },
    themeVariables: themeVariablesFor(mode),
  });
  initializedTheme = mode;
}

export async function renderDiagramToSvg(
  source: string,
): Promise<SanitizedSvg> {
  if (/^\s*(?:<\?xml[\s\S]*?\?>\s*)?<svg\b/iu.test(source)) {
    const sanitized = sanitizeSvgMarkup(source);
    if (!sanitized)
      throw new Error("SVG markup could not be safely sanitized.");
    return sanitized;
  }
  return renderMermaidToSvg(source);
}

export async function renderMermaidToSvg(
  source: string,
): Promise<SanitizedSvg> {
  const trimmed = source.trim();
  if (!trimmed) {
    throw new Error("Diagram source is empty.");
  }
  ensureInitialized();
  if (typeof document !== "undefined" && document.fonts?.ready) {
    await document.fonts.ready.catch(() => {});
  }
  renderCounter += 1;
  const renderId = `sage-mermaid-${renderCounter}`;
  try {
    const { svg } = await mermaid.render(renderId, trimmed);
    const sanitized = sanitizeSvgMarkup(svg);
    if (!sanitized) {
      throw new Error("Rendered diagram SVG failed sanitization.");
    }
    const vars = themeVariablesFor(activeMermaidTheme());
    for (const el of Array.from(
      sanitized.svg.querySelectorAll(
        ".node rect, .node polygon, .node path, .node circle",
      ),
    )) {
      if (!el.getAttribute("fill")) el.setAttribute("fill", vars.mainBkg);
      if (!el.getAttribute("stroke"))
        el.setAttribute("stroke", vars.nodeBorder);
    }
    for (const el of Array.from(
      sanitized.svg.querySelectorAll("text, tspan"),
    )) {
      const f = el.getAttribute("fill");
      if (!f || f === "currentColor") el.setAttribute("fill", vars.textColor);
    }
    sanitized.svgMarkup = new XMLSerializer().serializeToString(sanitized.svg);
    return sanitized;
  } finally {
    document.getElementById(`d${renderId}`)?.remove();
    document.getElementById(renderId)?.remove();
  }
}
