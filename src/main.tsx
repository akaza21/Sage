import { renderBackendMissing } from "./app/backendMissingScreen";
import { mountApp } from "./app/mountApp";
import { hasWorkbenchBackend } from "./ports/workbenchRuntime";

try {
  localStorage.removeItem("sage:composer:model-favorites:v1");
  const s = localStorage.getItem("sage:resolved-theme");
  if (s === "light" || s === "dark") {
    const d = document.documentElement;
    d.dataset.theme = d.style.colorScheme = s;
  }
} catch {
  // Ignore unavailable storage during bootstrap.
}

const root = document.getElementById("root");
if (!root) throw new Error("Sage could not find its application root.");
if (import.meta.env.DEV && !hasWorkbenchBackend()) renderBackendMissing(root);
else mountApp(root);
