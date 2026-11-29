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
});
