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
const URL_REF = words(
  "fill stroke clip-path mask marker-start marker-mid marker-end",
);
const PRES_PROPS = words(`${PRES_STR} visibility display color`);
const TEXT_TAGS = words("text tspan");

const UNSAFE_CSS =
  "javascript:|vbscript:|expression\\s*\\(|-moz-binding|behavior\\s*:|url\\s*\\(\\s*['\"]?\\s*(?!#)";
const UNSAFE_CSS_RE = new RegExp(`@import|${UNSAFE_CSS}`, "iu");
const UNSAFE_DECL_RE = new RegExp(
  `[a-zA-Z_-]+\\s*:\\s*[^;{}]*(?:${UNSAFE_CSS}[^)]*\\)|${UNSAFE_CSS})[^;{}]*;?`,
  "giu",
);
const safeStyle = (v: string) => !UNSAFE_CSS_RE.test(v);

function safeUrl(v: string): boolean {
  const t = v.trim();
  if (/^url\s*\(/iu.test(t))
    return /^url\(\s*['"]?#[A-Za-z0-9_.:-]+['"]?\s*\)$/iu.test(t);
  return (
    !/javascript:|vbscript:|data:/iu.test(t) && !/^https?:|^\/\//iu.test(t)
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
  for (const attr of source.attributes) {
    const name = attr.name.toLowerCase();
    if (
      name.startsWith("on") ||
      !ALLOWED_ATTRS.has(name) ||
      (name === "style" && !safeStyle(attr.value)) ||
      (URL_REF.has(name) && !safeUrl(attr.value))
    )
      continue;
    clean.setAttribute(attr.name, attr.value);
  }
  if (tag === "style") {
    const css = (source.textContent ?? "")
      .replace(/@import\b[^;{}]*(?:;|$)/giu, "")
      .replace(UNSAFE_DECL_RE, "")
      .trim();
    if (!css || !safeStyle(css)) return null;
    clean.appendChild(doc.createTextNode(css));
    return clean;
  }
  for (const child of source.childNodes) {
    if (child.nodeType === Node.TEXT_NODE) {
      clean.appendChild(doc.createTextNode(child.textContent ?? ""));
    } else if (child.nodeType === Node.ELEMENT_NODE) {
      const next = sanitizeNode(child as Element, doc, depth + 1);
      if (next) clean.appendChild(next);
    }
  }
  return clean;
}

function extractDimensions(svg: SVGSVGElement) {
  const vb = svg
    .getAttribute("viewBox")
    ?.trim()
    .split(/[\s,]+/u)
    .map(Number);
  if (vb?.length === 4 && vb.every(Number.isFinite) && vb[2]! > 0 && vb[3]! > 0)
    return { width: Math.ceil(vb[2]!), height: Math.ceil(vb[3]!) };
  const dim = (a: string, fb: number) => {
    const n = Number.parseFloat(svg.getAttribute(a) ?? "");
    return Number.isFinite(n) && n > 0 ? Math.ceil(n) : fb;
  };
  return { width: dim("width", 480), height: dim("height", 280) };
}

export interface SanitizedSvg {
  svg: SVGSVGElement;
  svgMarkup: string;
  width: number;
  height: number;
}

function parseDeclarations(block: string): Array<[string, string, boolean]> {
  const out: Array<[string, string, boolean]> = [];
  for (const raw of block.split(";")) {
    const colon = raw.indexOf(":");
    if (colon <= 0) continue;
    const prop = raw.slice(0, colon).trim().toLowerCase();
    if (!PRES_PROPS.has(prop)) continue;
    let val = raw.slice(colon + 1).trim();
    if (!val || !safeStyle(val)) continue;
    const important = /\s*!important$/iu.test(val);
    if (important) val = val.replace(/\s*!important$/iu, "").trim();
    if (!val || (URL_REF.has(prop) && !safeUrl(val))) continue;
    out.push([prop, val, important]);
  }
  return out;
}

function inlineStyleToPresentationAttrs(svg: SVGSVGElement): void {
  const applied = new WeakMap<Element, Map<string, boolean>>();
  const mapFor = (el: Element) => {
    let m = applied.get(el);
    if (!m) applied.set(el, (m = new Map()));
    return m;
  };
  const applyDecl = (el: Element, prop: string, val: string, imp: boolean) => {
    const m = mapFor(el);
    if (m.get(prop) && !imp) return;
    m.set(prop, imp);
    if (prop === "color") {
      if (TEXT_TAGS.has(el.localName.toLowerCase())) {
        if (!m.get("fill") || imp) {
          el.setAttribute("fill", val);
          m.set("fill", imp);
        }
      } else {
        for (const t of el.querySelectorAll("text, tspan")) {
          if (!mapFor(t).has("fill")) t.setAttribute("fill", val);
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

  for (const styleEl of svg.querySelectorAll("style")) {
    const css = (styleEl.textContent ?? "").replace(/\/\*[\s\S]*?\*\//gu, "");
    for (const match of css.matchAll(/([^{}@]+)\{([^{}]*)\}/gu)) {
      const decls = parseDeclarations(match[2]!);
      if (!decls.length) continue;
      for (const rawSel of match[1]!.split(",")) {
        const trimmed = rawSel.trim();
        if (!trimmed || trimmed.includes(":")) continue;
        const sel = idPrefix ? trimmed.replace(idPrefix, "").trim() : trimmed;
        if (!sel) {
          for (const [p, v, imp] of decls) applyDecl(svg, p, v, imp);
          continue;
        }
        try {
          for (const node of svg.querySelectorAll(sel))
            for (const [p, v, imp] of decls) applyDecl(node, p, v, imp);
        } catch {
          // Ignore unsupported selector syntax.
        }
      }
    }
  }

  for (const el of svg.querySelectorAll("[style]")) {
    for (const [p, v] of parseDeclarations(el.getAttribute("style") ?? ""))
      applyDecl(el, p, v, true);
  }
}

export function sanitizeSvgMarkup(rawSvg: string): SanitizedSvg | null {
  if (!rawSvg.trim() || rawSvg.length > 512 * 1024) return null;
  const parsed = new DOMParser().parseFromString(rawSvg, "image/svg+xml");
  if (parsed.querySelector("parsererror")) return null;
  const root = parsed.documentElement;
  if (!root || root.localName.toLowerCase() !== "svg") return null;
  const sanitized = sanitizeNode(root, document, 0);
  if (!sanitized) return null;
  const svg = sanitized as unknown as SVGSVGElement;
  const { width, height } = extractDimensions(svg);
  if (!svg.getAttribute("viewBox"))
    svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
  svg.setAttribute("width", String(width));
  svg.setAttribute("height", String(height));
  svg.removeAttribute("style");
  inlineStyleToPresentationAttrs(svg);
  return {
    svg,
    svgMarkup: new XMLSerializer().serializeToString(svg),
    width,
    height,
  };
}
