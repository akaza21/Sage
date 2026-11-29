import mermaid from "mermaid";
import { sanitizeSvgMarkup, type SanitizedSvg } from "./svgSanitizer";

let initialized = false;
let renderCounter = 0;

function ensureInitialized() {
  if (initialized) return;
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    theme: "dark",
    htmlLabels: false,
    flowchart: {
      htmlLabels: false,
      useMaxWidth: false,
      curve: "basis",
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
    themeVariables: {
      darkMode: true,
      background: "#111114",
      primaryColor: "#1a2433",
      primaryTextColor: "#f3f4f6",
      primaryBorderColor: "#4c9df3",
      lineColor: "#8c93a3",
      secondaryColor: "#1b1d24",
      secondaryTextColor: "#e5e7eb",
      tertiaryColor: "#15171e",
      noteBkgColor: "#1c2330",
      noteTextColor: "#e5e7eb",
      noteBorderColor: "#3a455a",
      fontFamily: "var(--font-family-ui, system-ui, sans-serif)",
    },
  });
  initialized = true;
}

export async function renderMermaidToSvg(
  source: string,
): Promise<SanitizedSvg> {
  const trimmed = source.trim();
  if (!trimmed) {
    throw new Error("Diagram source is empty.");
  }
  ensureInitialized();
  renderCounter += 1;
  const renderId = `sage-mermaid-${renderCounter}`;
  try {
    const { svg } = await mermaid.render(renderId, trimmed);
    const sanitized = sanitizeSvgMarkup(svg);
    if (!sanitized) {
      throw new Error("Rendered diagram SVG failed sanitization.");
    }
    return sanitized;
  } finally {
    document.getElementById(`d${renderId}`)?.remove();
    document.getElementById(renderId)?.remove();
  }
}
