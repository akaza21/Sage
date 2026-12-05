/* global window, document, ResizeObserver, MutationObserver, requestAnimationFrame, devicePixelRatio, getComputedStyle */
// This adapter is installed only on the configured undecorated main window.
// The measured element reserves space; real native BUTTONs own caption input
// and remain available while the WebView has a document-modal dialog open.
(() => {
  const invoke = (layout) =>
    window.__TAURI_INTERNALS__.invoke("set_window_caption_controls", {
      layout,
    });
  const host = document.createElement("sage-window-controls");
  host.setAttribute("aria-hidden", "true");
  const style = document.createElement("style");
  style.textContent = /* SAGE_WINDOW_FRAME_STYLE */ "";
  host.attachShadow({ mode: "closed" }).append(style);
  const chromeStyle = document.createElement("style");
  chromeStyle.textContent =
    ".title-bar[data-sage-window-frame] { padding-right: var(--sage-window-controls-width); }";
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  const color = (value, background) => {
    context.clearRect(0, 0, 1, 1);
    context.fillStyle = background;
    context.fillRect(0, 0, 1, 1);
    context.fillStyle = value;
    context.fillRect(0, 0, 1, 1);
    const [r, g, b] = context.getImageData(0, 0, 1, 1).data;
    return r | (g << 8) | (b << 16);
  };
  let header;
  let running = false;
  let pending = false;
  let lastLayout;
  const resize = new ResizeObserver(schedule);
  const paletteChanges = new MutationObserver(schedule);

  function connectHeader(next) {
    if (next !== header) {
      paletteChanges.disconnect();
      if (header) {
        resize.unobserve(header);
        header.removeAttribute("data-sage-window-frame");
        header.removeAttribute("data-tauri-drag-region");
        header.style.removeProperty("--sage-window-controls-width");
      }
      header = next;
      if (header) {
        header.setAttribute("data-sage-window-frame", "");
        // Tauri's deep region excludes interactive elements and implements
        // native drag and double-click maximize/restore without another hook.
        header.setAttribute("data-tauri-drag-region", "deep");
        resize.observe(header);
        paletteChanges.observe(header, {
          attributes: true,
          attributeFilter: ["class", "style"],
        });
        paletteChanges.observe(document.documentElement, {
          attributes: true,
          attributeFilter: [
            "data-theme",
            "data-contrast",
            "data-custom-theme",
            "class",
            "style",
          ],
        });
      }
    }
    schedule();
  }
  // The workbench declares this customized header; only the native Windows
  // adapter upgrades it. DOM connection owns observer setup and teardown,
  // including renderer recreation, without observing workbench content.
  window.customElements.define(
    "sage-titlebar",
    class extends window.HTMLElement {
      connectedCallback() {
        connectHeader(this);
      }
      disconnectedCallback() {
        if (header === this) connectHeader(undefined);
      }
    },
    { extends: "header" },
  );

  let lastPaletteKey;
  let lastPalette;
  async function update() {
    let layout = null;
    if (header?.getClientRects().length) {
      const rect = header.getBoundingClientRect();
      // DOM rects preserve fractional CSS pixels at mixed DPI and zoom;
      // innerWidth is integer-rounded and can introduce a physical edge gap.
      const rightInset = Math.max(
        0,
        document.documentElement.getBoundingClientRect().right - rect.right,
      );
      host.style.top = `${rect.top}px`;
      host.style.right = `${rightInset}px`;
      host.style.height = `${rect.height}px`;
      const controls = host.getBoundingClientRect();
      const reservedWidth = `${controls.width}px`;
      if (
        header.style.getPropertyValue("--sage-window-controls-width") !==
        reservedWidth
      ) {
        header.style.setProperty("--sage-window-controls-width", reservedWidth);
      }
      const headerColors = getComputedStyle(header);
      const background = headerColors.backgroundColor;
      const foregroundToken = headerColors
        .getPropertyValue("--color-text-primary")
        .trim();
      const paletteKey = `${document.documentElement.dataset.theme || ""}|${document.documentElement.dataset.contrast || ""}|${background}|${foregroundToken}|${devicePixelRatio}`;
      if (paletteKey !== lastPaletteKey) {
        const colors = getComputedStyle(host);
        const value = (name) =>
          headerColors.getPropertyValue(name) || colors.getPropertyValue(name);
        const token = (name) => color(value(name), background);
        lastPalette = {
          background: color(background, background),
          foreground: token("--color-text-primary"),
          hover: token("--window-control-hover"),
          pressed: token("--window-control-pressed"),
          closeHover: token("--window-control-close-hover"),
          closePressed: token("--window-control-close-pressed"),
          closeForeground: color("#ffffff", background),
          fontHeight: Math.round(
            parseFloat(value("--window-control-icon-size")) * devicePixelRatio,
          ),
        };
        lastPaletteKey = paletteKey;
      }
      layout = {
        rightInset: Math.round(rightInset * devicePixelRatio),
        top: Math.round(rect.top * devicePixelRatio),
        width: Math.round(controls.width * devicePixelRatio),
        height: Math.round(rect.height * devicePixelRatio),
        palette: lastPalette,
      };
    }
    const key = JSON.stringify(layout);
    if (key !== lastLayout) {
      lastLayout = undefined;
      await invoke(layout);
      lastLayout = key;
    }
  }
  // At most one IPC update is in flight, plus one coalesced pending update.
  // Native resize events position cached controls even when rAF is suspended.
  function schedule() {
    pending = true;
    if (running) return;
    running = true;
    requestAnimationFrame(async () => {
      try {
        do {
          pending = false;
          await update();
        } while (pending);
      } catch (error) {
        console.error(error);
      } finally {
        running = false;
        if (pending) schedule();
      }
    });
  }
  document.addEventListener("DOMContentLoaded", () => {
    // Tauri nonces bundled inline styles. Reuse that document's style nonce
    // before connecting either stylesheet, including the shadow stylesheet.
    const nonce = document.querySelector("style[nonce]")?.nonce;
    if (nonce) {
      style.nonce = nonce;
      chromeStyle.nonce = nonce;
    }
    document.head.append(chromeStyle);
    document.body.append(host);
    schedule();
  });
  window.addEventListener("resize", schedule);
  // A monitor-scale change can preserve the CSS viewport size, so neither
  // resize observer is guaranteed to notice its new physical pixel ratio.
  function watchScale() {
    window.matchMedia(`(resolution: ${devicePixelRatio}dppx)`).addEventListener(
      "change",
      () => {
        watchScale();
        schedule();
      },
      { once: true },
    );
  }
  watchScale();
})();
