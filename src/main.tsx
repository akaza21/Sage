import { mountApp } from "./app/mountApp";
import { hasWorkbenchBackend } from "./ports/workbenchRuntime";

try {
  localStorage.removeItem("sage:composer:model-favorites:v1");
  const s = localStorage.getItem("sage:resolved-theme");
  if (s === "light" || s === "dark") {
    const d = document.documentElement;
    d.dataset.theme = d.style.colorScheme = s;
  }
  const bg = localStorage.getItem("sage:resolved-bg");
  if (bg && /^#[0-9a-f]{6}$/i.test(bg)) {
    document.documentElement.style.background = bg;
  }
} catch {
  // Ignore unavailable storage during bootstrap.
}

const root = document.getElementById("root");
if (!root) throw new Error("Sage could not find its application root.");
if (import.meta.env.DEV && !hasWorkbenchBackend()) renderBackendMissing(root);
else mountApp(root);

// Shown by the dev server when a plain browser tab has no Sage backend: no
// desktop shell, no dev bridge, and not the Playwright `ui-fixture` mode.
// Plain DOM with inline style properties, so it needs no app stylesheet.
function renderBackendMissing(root: HTMLElement): void {
  const panel = document.createElement("main");
  panel.setAttribute("role", "alert");
  Object.assign(panel.style, {
    maxWidth: "32rem",
    margin: "20vh auto 0",
    padding: "0 16px",
    color: "#d8d8d8",
    font: "14px/1.5 system-ui, sans-serif",
  });
  const title = document.createElement("h1");
  title.textContent = "Sage's backend isn't running";
  Object.assign(title.style, { fontSize: "18px", fontWeight: "600" });
  const detail = document.createElement("p");
  const command = document.createElement("code");
  command.textContent = "npm run dev";
  detail.append("Start it with ", command, " and open the URL it prints.");
  panel.append(title, detail);
  root.replaceChildren(panel);
}
