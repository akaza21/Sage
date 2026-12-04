const SVG_NS = "http://www.w3.org/2000/svg";

const words = (raw: string) => new Set(raw.split(" "));

const ALLOWED_TAGS = words(
  "svg g path rect circle ellipse line polyline polygon text tspan defs marker clippath mask pattern lineargradient radialgradient stop title desc style switch",
);

const PRES_STR =
  "fill fill-opacity fill-rule stroke stroke-width stroke-dasharray stroke-dashoffset stroke-linecap stroke-linejoin stroke-miterlimit stroke-opacity opacity text-anchor dominant-baseline alignment-baseline font-family font-size font-weight font-style letter-spacing marker-start marker-mid marker-end";
const ALLOWED_ATTRS = words(
  `${PRES_STR} id class role aria-label aria-labelledby aria-describedby aria-hidden viewbox width height preserveaspectratio transform d x y x1 y1 x2 y2 cx cy r rx ry dx dy points markerwidth markerheight markerunits refx refy orient clip-path mask offset stop-color stop-opacity gradientunits gradienttransform patternunits patterntransform spreadmethod xmlns style`,
);
const URL_REFERENCE_ATTRS = words(
  "fill stroke clip-path mask marker-start marker-mid marker-end",
);
const UNSAFE_CSS =
  "javascript:|vbscript:|expression\\s*\\(|-moz-binding|behavior\\s*:|url\\s*\\(\\s*['\"]?\\s*(?!#)";
const UNSAFE_CSS_RE = new RegExp(`@import|${UNSAFE_CSS}`, "iu");
const UNSAFE_DECL_RE = new RegExp(
  `[a-zA-Z_-]+\\s*:\\s*[^;{}]*(?:${UNSAFE_CSS}[^)]*\\)|${UNSAFE_CSS})[^;{}]*;?`,
  "giu",
);
const safeStyleValue = (value: string) => !UNSAFE_CSS_RE.test(value);
const sanitizeCssText = (cssText: string) => {
  const cleaned = cssText
    .replace(/@import\b[^;{}]*(?:;|$)/giu, "")
    .replace(UNSAFE_DECL_RE, "")
    .trim();
  return safeStyleValue(cleaned) ? cleaned : "";
};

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
    const cssText = sanitizeCssText(source.textContent ?? "");
    if (!cssText) return null;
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
  const dim = (attr: "width" | "height", fallback: number) => {
    const value = Number.parseFloat(svg.getAttribute(attr) ?? "");
    return Number.isFinite(value) && value > 0 ? Math.ceil(value) : fallback;
  };
  return { width: dim("width", 480), height: dim("height", 280) };
}

export interface SanitizedSvg {
  svg: SVGSVGElement;
  svgMarkup: string;
  width: number;
  height: number;
}

const PRESENTATION_PROPS = words(`${PRES_STR} visibility display color`);

const TEXT_TAGS = words("text tspan");

function parseDeclarations(block: string): Array<[string, string, boolean]> {
  const out: Array<[string, string, boolean]> = [];
  for (const raw of block.split(";")) {
    const colon = raw.indexOf(":");
    if (colon <= 0) continue;
    const prop = raw.slice(0, colon).trim().toLowerCase();
    if (!PRESENTATION_PROPS.has(prop)) continue;
    let val = raw.slice(colon + 1).trim();
    if (!val || !safeStyleValue(val)) continue;
    let important = false;
    if (/\s*!important$/iu.test(val)) {
      important = true;
      val = val.replace(/\s*!important$/iu, "").trim();
    }
    if (!val || (URL_REFERENCE_ATTRS.has(prop) && !safeUrlAttrValue(val)))
      continue;
    out.push([prop, val, important]);
  }
  return out;
}

function inlineStyleToPresentationAttrs(svg: SVGSVGElement): void {
  const applied = new WeakMap<Element, Map<string, boolean>>();
  const applyDecl = (
    el: Element,
    prop: string,
    val: string,
    important: boolean,
  ) => {
    let map = applied.get(el);
    if (!map) {
      map = new Map();
      applied.set(el, map);
    }
    if (map.get(prop) && !important) return;
    map.set(prop, important);
    if (prop === "color") {
      const tag = el.localName.toLowerCase();
      if (TEXT_TAGS.has(tag)) {
        if (!map.get("fill") || important) {
          el.setAttribute("fill", val);
          map.set("fill", important);
        }
      } else {
        for (const textEl of Array.from(el.querySelectorAll("text, tspan"))) {
          let tMap = applied.get(textEl);
          if (!tMap) {
            tMap = new Map();
            applied.set(textEl, tMap);
          }
          if (!tMap.has("fill")) textEl.setAttribute("fill", val);
        }
      }
      return;
    }
    el.setAttribute(prop, val);
  };

  const svgId = svg.getAttribute("id");
  const idPrefix = svgId
    ? new RegExp(
        `^#${svgId.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&")}(?=[\\s>+~.:\\[]|$)`,
        "u",
      )
    : null;

  for (const styleEl of Array.from(svg.querySelectorAll("style"))) {
    const css = (styleEl.textContent ?? "").replace(/\/\*[\s\S]*?\*\//gu, "");
    const ruleRe = /([^{}@]+)\{([^{}]*)\}/gu;
    let match: RegExpExecArray | null;
    while ((match = ruleRe.exec(css)) !== null) {
      const decls = parseDeclarations(match[2]!);
      if (decls.length === 0) continue;
      for (const rawSel of match[1]!.split(",")) {
        const trimmed = rawSel.trim();
        if (!trimmed || trimmed.includes(":")) continue;
        const sel = idPrefix ? trimmed.replace(idPrefix, "").trim() : trimmed;
        if (!sel) {
          for (const [p, v, imp] of decls) applyDecl(svg, p, v, imp);
          continue;
        }
        let nodes: NodeListOf<Element>;
        try {
          nodes = svg.querySelectorAll(sel);
        } catch {
          continue;
        }
        for (const node of Array.from(nodes)) {
          for (const [p, v, imp] of decls) applyDecl(node, p, v, imp);
        }
      }
    }
  }

  for (const el of Array.from(svg.querySelectorAll("[style]"))) {
    const decls = parseDeclarations(el.getAttribute("style") ?? "");
    for (const [p, v] of decls) applyDecl(el, p, v, true);
  }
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
  inlineStyleToPresentationAttrs(svg);
  const svgMarkup = new XMLSerializer().serializeToString(svg);
  return { svg, svgMarkup, width, height };
}
