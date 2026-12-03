import { useEffect, useMemo, useRef } from "react";
import "./artifact-canvas-view.css";

const SANDBOX_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:;";

function readHostThemeTokens(): {
  scheme: "dark" | "light";
  tokens: Record<string, string>;
} {
  const styles = getComputedStyle(document.documentElement);
  const pick = (name: string, fallback: string) =>
    styles.getPropertyValue(name).trim() || fallback;
  const colorScheme = pick("color-scheme", "dark");
  const scheme = colorScheme.includes("light") ? "light" : "dark";
  return {
    scheme,
    tokens: {
      "--background": pick("--color-canvas", "#111114"),
      "--card": pick("--color-card", "#070708"),
      "--surface": pick("--color-surface", "#131317"),
      "--foreground": pick("--color-text-primary", "#ffffff"),
      "--muted-foreground": pick("--color-text-secondary", "#bcbdc6"),
      "--border": pick("--color-border-strong", "rgba(255,255,255,0.08)"),
      "--primary": pick("--color-accent", "#4c9df3"),
      "--primary-foreground": pick("--color-accent-foreground", "#07111c"),
      "--success": pick("--color-success", "#7aae66"),
      "--warning": pick("--color-warning", "#f3c949"),
      "--danger": pick("--color-danger", "#de5555"),
      "--font-sans": pick("--font-family-ui", "system-ui, sans-serif"),
      "--font-mono": pick("--font-family-mono", "ui-monospace, monospace"),
    },
  };
}

const THEME_SYNC_SCRIPT =
  '(function(){window.addEventListener("message",function(e){if(!e.data||e.data.type!=="sage-theme")return;var r=document.documentElement;if(e.data.scheme)r.style.colorScheme=e.data.scheme;var t=e.data.tokens||{};for(var k in t){if(Object.prototype.hasOwnProperty.call(t,k))r.style.setProperty(k,t[k]);}});})();';

function buildSandboxedHtmlDocument(rawHtml: string): string {
  const { scheme, tokens } = readHostThemeTokens();
  const vars = Object.entries(tokens)
    .map(([key, value]) => `${key}:${value};`)
    .join("");

  const doc = new DOMParser().parseFromString(rawHtml, "text/html");
  for (const meta of Array.from(doc.querySelectorAll("meta[http-equiv]"))) {
    const equiv = meta.getAttribute("http-equiv")?.trim().toLowerCase();
    if (equiv === "content-security-policy" || equiv === "refresh") {
      meta.remove();
    }
  }

  let head = doc.head;
  if (!head) {
    head = doc.createElement("head");
    doc.documentElement.prepend(head);
  }

  const cspMeta = doc.createElement("meta");
  cspMeta.setAttribute("http-equiv", "Content-Security-Policy");
  cspMeta.setAttribute("content", SANDBOX_CSP);

  const styleEl = doc.createElement("style");
  styleEl.setAttribute("data-sage-tokens", "");
  styleEl.textContent = `:root{color-scheme:${scheme};${vars}}html,body{background:var(--background);color:var(--foreground);font-family:var(--font-sans);margin:0;}`;

  const themeScript = doc.createElement("script");
  themeScript.textContent = THEME_SYNC_SCRIPT;

  const injectedNodes: Node[] = [cspMeta];
  if (!doc.querySelector("meta[charset]")) {
    const charsetMeta = doc.createElement("meta");
    charsetMeta.setAttribute("charset", "utf-8");
    injectedNodes.push(charsetMeta);
  }
  injectedNodes.push(styleEl, themeScript);
  head.prepend(...injectedNodes);

  return `<!DOCTYPE html>${doc.documentElement.outerHTML}`;
}

export function ArtifactHtmlView({
  html,
  title,
}: {
  html: string;
  title: string;
}) {
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const srcDoc = useMemo(() => buildSandboxedHtmlDocument(html), [html]);

  const syncTheme = () => {
    const win = iframeRef.current?.contentWindow;
    if (!win) return;
    const { scheme, tokens } = readHostThemeTokens();
    win.postMessage({ type: "sage-theme", scheme, tokens }, "*");
  };

  useEffect(() => {
    const observer = new MutationObserver(syncTheme);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["style", "class", "data-theme"],
    });
    return () => observer.disconnect();
  }, []);

  return (
    <div className="artifact-html">
      <iframe
        ref={iframeRef}
        className="artifact-html__frame"
        title={title || "Interactive artifact"}
        sandbox="allow-scripts"
        srcDoc={srcDoc}
        onLoad={syncTheme}
      />
    </div>
  );
}

export default ArtifactHtmlView;
