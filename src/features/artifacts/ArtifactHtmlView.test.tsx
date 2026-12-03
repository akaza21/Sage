import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ArtifactHtmlView } from "./ArtifactHtmlView";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("ArtifactHtmlView", () => {
  it("renders HTML inside an isolated allow-scripts sandbox with strict CSP and theme sync", () => {
    render(
      <ArtifactHtmlView
        title="Metrics Dashboard"
        html="<!doctype html><html><head><title>x</title></head><body><main>Charts</main></body></html>"
      />,
    );
    const frame = screen.getByTitle<HTMLIFrameElement>("Metrics Dashboard");
    expect(frame.tagName).toBe("IFRAME");
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts");
    expect(frame.getAttribute("sandbox")).not.toContain("allow-same-origin");

    const srcDoc = frame.getAttribute("srcdoc") ?? "";
    expect(srcDoc).toContain("Content-Security-Policy");
    expect(srcDoc).toContain("default-src 'none'; script-src 'unsafe-inline';");
    expect(srcDoc).toContain("data-sage-tokens");
    expect(srcDoc).toContain("--background:");
    expect(srcDoc).toContain("<main>Charts</main>");

    const postMessage = vi.fn();
    Object.defineProperty(frame, "contentWindow", {
      value: { postMessage },
      configurable: true,
    });
    fireEvent.load(frame);
    expect(postMessage).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "sage-theme",
        scheme: expect.stringMatching(/dark|light/),
      }),
      "*",
    );
  });

  it("defeats <head> comment and script-string CSP bypasses and strips untrusted CSP/refresh meta tags", () => {
    const attackHtml = [
      "<!-- <head> -->",
      "<!doctype html><html><head>",
      '<meta http-equiv="Content-Security-Policy" content="default-src *">',
      '<meta http-equiv="REFRESH" content="0;url=https://evil.example">',
      '<script>const decoy = "<head>";</script>',
      "<title>Untrusted</title>",
      "</head><body><main>Safe body</main></body></html>",
    ].join("");

    render(<ArtifactHtmlView title="Untrusted Artifact" html={attackHtml} />);
    const frame = screen.getByTitle<HTMLIFrameElement>("Untrusted Artifact");
    const srcDoc = frame.getAttribute("srcdoc") ?? "";
    const parsed = new DOMParser().parseFromString(srcDoc, "text/html");

    const firstHeadChild = parsed.head.firstElementChild;
    expect(firstHeadChild?.tagName).toBe("META");
    expect(firstHeadChild?.getAttribute("http-equiv")).toBe(
      "Content-Security-Policy",
    );
    expect(firstHeadChild?.getAttribute("content")).toContain(
      "default-src 'none'",
    );

    const allCspMetas = parsed.querySelectorAll(
      'meta[http-equiv="Content-Security-Policy" i]',
    );
    expect(allCspMetas).toHaveLength(1);
    expect(parsed.querySelector('meta[http-equiv="refresh" i]')).toBeNull();
    expect(parsed.body.textContent).toContain("Safe body");
  });

  it("defeats fragment HTML whose only <head> appears inside a script string", () => {
    const attackHtml =
      '<script>const fake = "<head>";</script><meta http-equiv="refresh" content="0;url=https://evil.example"><p>Fragment</p>';
    render(<ArtifactHtmlView title="Fragment Artifact" html={attackHtml} />);
    const frame = screen.getByTitle<HTMLIFrameElement>("Fragment Artifact");
    const parsed = new DOMParser().parseFromString(
      frame.getAttribute("srcdoc") ?? "",
      "text/html",
    );

    const firstHeadChild = parsed.head.firstElementChild;
    expect(firstHeadChild?.tagName).toBe("META");
    expect(firstHeadChild?.getAttribute("http-equiv")).toBe(
      "Content-Security-Policy",
    );
    expect(firstHeadChild?.getAttribute("content")).toContain(
      "default-src 'none'",
    );
    expect(parsed.querySelector('meta[http-equiv="refresh" i]')).toBeNull();
    expect(parsed.body.textContent).toContain("Fragment");
  });
});
