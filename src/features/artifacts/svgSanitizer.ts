const SVG_NS = "http://www.w3.org/2000/svg";

const ALLOWED_TAGS = new Set([
  "svg",
  "g",
  "path",
  "rect",
  "circle",
  "ellipse",
  "line",
  "polyline",
  "polygon",
  "text",
  "tspan",
  "defs",
  "marker",
  "clippath",
  "mask",
  "pattern",
  "lineargradient",
  "radialgradient",
  "stop",
  "title",
  "desc",
  "style",
  "switch",
]);

const ALLOWED_ATTRS = new Set([
  "id",
  "class",
  "role",
  "aria-label",
  "aria-labelledby",
  "aria-describedby",
  "aria-hidden",
  "viewbox",
  "width",
  "height",
  "preserveaspectratio",
  "transform",
  "d",
  "x",
  "y",
  "x1",
  "y1",
  "x2",
  "y2",
  "cx",
  "cy",
  "r",
  "rx",
  "ry",
  "dx",
  "dy",
  "points",
  "fill",
  "fill-opacity",
  "fill-rule",
  "stroke",
  "stroke-width",
  "stroke-dasharray",
  "stroke-dashoffset",
  "stroke-linecap",
  "stroke-linejoin",
  "stroke-miterlimit",
  "stroke-opacity",
  "opacity",
  "text-anchor",
  "dominant-baseline",
  "alignment-baseline",
  "font-family",
  "font-size",
  "font-weight",
  "font-style",
  "letter-spacing",
  "marker-start",
  "marker-mid",
  "marker-end",
  "markerwidth",
  "markerheight",
  "markerunits",
  "refx",
  "refy",
  "orient",
  "clip-path",
  "mask",
  "offset",
  "stop-color",
  "stop-opacity",
  "gradientunits",
  "gradienttransform",
  "patternunits",
  "patterntransform",
  "spreadmethod",
  "xmlns",
  "style",
]);

const URL_REFERENCE_ATTRS = new Set([
  "fill",
  "stroke",
  "clip-path",
  "mask",
  "marker-start",
  "marker-mid",
  "marker-end",
]);

const UNSAFE_CSS_RE =
  /@import|javascript:|vbscript:|expression\s*\(|-moz-binding|behavior\s*:|url\s*\(\s*['"]?\s*(?!#)/iu;

function safeStyleValue(value: string): boolean {
  return !UNSAFE_CSS_RE.test(value);
}

function safeUrlAttrValue(value: string): boolean {
  const trimmed = value.trim();
  if (/^url\s*\(/iu.test(trimmed)) {
    return /^url\(\s*['"]?#[A-Za-z0-9_.:-]+['"]?\s*\)$/iu.test(trimmed);
  }
  return (
    !/javascript:|vbscript:|data:/iu.test(trimmed) &&
    !/^https?:|^\/\//iu.test(trimmed)
  );
}

function sanitizeNode(
  source: Element,
  doc: Document,
  depth: number,
): Element | null {
  if (depth > 48) return null;
  const tag = source.localName.toLowerCase();
  if (!ALLOWED_TAGS.has(tag)) return null;

  const clean = doc.createElementNS(SVG_NS, source.localName);
  for (const attr of Array.from(source.attributes)) {
    const name = attr.name.toLowerCase();
    if (name.startsWith("on") || !ALLOWED_ATTRS.has(name)) continue;
    if (name === "style" && !safeStyleValue(attr.value)) continue;
    if (URL_REFERENCE_ATTRS.has(name) && !safeUrlAttrValue(attr.value))
      continue;
    clean.setAttribute(attr.name, attr.value);
  }

  if (tag === "style") {
    const cssText = source.textContent ?? "";
    if (!safeStyleValue(cssText)) return null;
    clean.appendChild(doc.createTextNode(cssText));
    return clean;
  }

  for (const child of Array.from(source.childNodes)) {
    if (child.nodeType === Node.TEXT_NODE) {
      clean.appendChild(doc.createTextNode(child.textContent ?? ""));
    } else if (child.nodeType === Node.ELEMENT_NODE) {
      const sanitizedChild = sanitizeNode(child as Element, doc, depth + 1);
      if (sanitizedChild) clean.appendChild(sanitizedChild);
    }
  }
  return clean;
}

function extractDimensions(svg: SVGSVGElement): {
  width: number;
  height: number;
} {
  const viewBox = svg
    .getAttribute("viewBox")
    ?.trim()
    .split(/[\s,]+/u)
    .map(Number);
  if (
    viewBox &&
    viewBox.length === 4 &&
    viewBox.every(Number.isFinite) &&
    viewBox[2] > 0 &&
    viewBox[3] > 0
  ) {
    return {
      width: Math.ceil(viewBox[2]),
      height: Math.ceil(viewBox[3]),
    };
  }
  const attrWidth = Number.parseFloat(svg.getAttribute("width") ?? "");
  const attrHeight = Number.parseFloat(svg.getAttribute("height") ?? "");
  return {
    width:
      Number.isFinite(attrWidth) && attrWidth > 0 ? Math.ceil(attrWidth) : 480,
    height:
      Number.isFinite(attrHeight) && attrHeight > 0
        ? Math.ceil(attrHeight)
        : 280,
  };
}

export interface SanitizedSvg {
  svg: SVGSVGElement;
  svgMarkup: string;
  width: number;
  height: number;
}

export function sanitizeSvgMarkup(rawSvg: string): SanitizedSvg | null {
  if (!rawSvg.trim() || rawSvg.length > 512 * 1024) return null;
  const parser = new DOMParser();
  const parsed = parser.parseFromString(rawSvg, "image/svg+xml");
  if (parsed.querySelector("parsererror")) return null;
  const root = parsed.documentElement;
  if (!root || root.localName.toLowerCase() !== "svg") return null;

  const sanitized = sanitizeNode(root, document, 0);
  if (!sanitized) return null;
  const svg = sanitized as unknown as SVGSVGElement;
  const { width, height } = extractDimensions(svg);
  if (!svg.getAttribute("viewBox")) {
    svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
  }
  svg.setAttribute("width", String(width));
  svg.setAttribute("height", String(height));
  svg.removeAttribute("style");
  const svgMarkup = new XMLSerializer().serializeToString(svg);
  return { svg, svgMarkup, width, height };
}
