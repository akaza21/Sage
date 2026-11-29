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
  });

  it("rejects non-svg roots, malformed xml, and oversized payloads", () => {
    expect(sanitizeSvgMarkup("<div>not svg</div>")).toBeNull();
    expect(sanitizeSvgMarkup("plain text not xml")).toBeNull();
    expect(sanitizeSvgMarkup("<parsererror>broken</parsererror>")).toBeNull();
    expect(sanitizeSvgMarkup(`<svg>${"x".repeat(525_000)}</svg>`)).toBeNull();
  });
});
