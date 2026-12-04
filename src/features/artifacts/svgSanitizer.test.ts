import { describe, expect, it } from "vitest";
import { sanitizeSvgMarkup } from "./svgSanitizer";

describe("sanitizeSvgMarkup", () => {
  it("preserves safe vector elements and extracts viewBox dimensions", () => {
    const raw = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360">
      <defs>
        <clipPath id="clip-box"><rect x="0" y="0" width="640" height="360"/></clipPath>
      </defs>
      <g clip-path="url(#clip-box)">
        <rect x="10" y="20" width="120" height="40" fill="#1a2433" />
        <text x="70" y="45">Hello</text>
      </g>
    </svg>`;
    const result = sanitizeSvgMarkup(raw);
    expect(result).not.toBeNull();
    expect(result?.width).toBe(640);
    expect(result?.height).toBe(360);
    expect(result?.svgMarkup).toContain("<clipPath");
    expect(result?.svgMarkup).toContain("url(#clip-box)");
    expect(result?.svgMarkup).toContain("Hello");
  });

  it("strips scripts, foreignObject, event handlers, and unsafe URLs", () => {
    const raw = `<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" onclick="alert(1)">
      <script>alert("xss")</script>
      <foreignObject width="100" height="50"><div>html</div></foreignObject>
      <style>@import url("https://evil.test/x.css"); rect { fill: red; }</style>
      <rect x="0" y="0" width="100" height="50" fill="url(https://evil.test/p.svg)" onmouseover="evil()" />
      <path d="M0 0 L10 10" stroke="javascript:alert(1)" />
    </svg>`;
    const result = sanitizeSvgMarkup(raw);
    expect(result).not.toBeNull();
    expect(result?.svgMarkup).not.toContain("<script");
    expect(result?.svgMarkup).not.toContain("foreignObject");
    expect(result?.svgMarkup).not.toContain("onclick");
    expect(result?.svgMarkup).not.toContain("onmouseover");
    expect(result?.svgMarkup).not.toContain("evil.test");
    expect(result?.svgMarkup).not.toContain("javascript:");
    expect(result?.svgMarkup).toContain("rect { fill: red; }");
  });

  it("preserves safe Mermaid style rules while stripping unsafe CSS imports or external URLs", () => {
    const raw = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">
      <style>
        @import url("https://fonts.example.test/font.css");
        #d1 .node rect { fill: #1a2433; stroke: #4c9df3; }
        #d1 .label { color: #f3f4f6; background-image: url("https://evil.test/bg.png"); }
        #d1 .marker { marker-end: url(#arrow); }
      </style>
      <rect x="0" y="0" width="100" height="50" />
    </svg>`;
    const result = sanitizeSvgMarkup(raw);
    expect(result).not.toBeNull();
    expect(result?.svgMarkup).not.toContain("fonts.example.test");
    expect(result?.svgMarkup).not.toContain("evil.test");
    expect(result?.svgMarkup).toContain("fill: #1a2433");
    expect(result?.svgMarkup).toContain("stroke: #4c9df3");
    expect(result?.svgMarkup).toContain("url(#arrow)");
  });

  it("inlines safe style rules into CSP-exempt SVG presentation attributes", () => {
    const raw = `<svg id="sage-mermaid-1" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">
      <style>
        #sage-mermaid-1 .node rect { fill: #1a2433; stroke: #4c9df3; stroke-width: 2px; }
        #sage-mermaid-1 .nodeLabel { color: #f3f4f6; }
      </style>
      <g class="node">
        <rect x="0" y="0" width="100" height="50" />
        <g class="nodeLabel"><text x="10" y="20">Node</text></g>
      </g>
    </svg>`;
    const result = sanitizeSvgMarkup(raw);
    expect(result).not.toBeNull();
    const rect = result!.svg.querySelector("rect")!;
    const text = result!.svg.querySelector("text")!;
    expect(rect.getAttribute("fill")).toBe("#1a2433");
    expect(rect.getAttribute("stroke")).toBe("#4c9df3");
    expect(rect.getAttribute("stroke-width")).toBe("2px");
    expect(text.getAttribute("fill")).toBe("#f3f4f6");
  });

  it("rejects non-svg roots, malformed xml, and oversized payloads", () => {
    expect(sanitizeSvgMarkup("<div>not svg</div>")).toBeNull();
    expect(sanitizeSvgMarkup("plain text not xml")).toBeNull();
    expect(sanitizeSvgMarkup("<parsererror>broken</parsererror>")).toBeNull();
    expect(sanitizeSvgMarkup(`<svg>${"x".repeat(525_000)}</svg>`)).toBeNull();
  });
});
