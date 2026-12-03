import {
  keymapBinding,
  matchesKeymapChord,
} from "../../../domain/keymapRegistry";

export interface RegisteredDictationTarget {
  isListening: () => boolean;
  toggle: () => void;
}

const elementTargets = new WeakMap<Element, RegisteredDictationTarget>();
const activeControllers = new Set<RegisteredDictationTarget>();
let globalHotkeyInstalled = false;

export function registerDictationElement(
  element: Element | null,
  target: RegisteredDictationTarget,
): () => void {
  ensureGlobalDictationHotkey();
  if (element) elementTargets.set(element, target);
  activeControllers.add(target);
  return () => {
    if (element && elementTargets.get(element) === target) {
      elementTargets.delete(element);
    }
    activeControllers.delete(target);
  };
}

function triggerFocusedDictationToggle(): boolean {
  // 1. If any dictation session is currently live, stop it cleanly first.
  for (const controller of activeControllers) {
    if (controller.isListening()) {
      controller.toggle();
      return true;
    }
  }
  // 2. Otherwise toggle dictation on the currently focused input if registered.
  const focused = document.activeElement;
  if (focused) {
    const direct = elementTargets.get(focused);
    if (direct) {
      direct.toggle();
      return true;
    }
  }
  // 3. Fallback: target the primary visible enabled composer textarea.
  const composer = document.querySelector<HTMLTextAreaElement>(
    "form.composer:not([hidden]) textarea:not(:disabled)",
  );
  if (composer) {
    const registered = elementTargets.get(composer);
    if (registered) {
      composer.focus();
      registered.toggle();
      return true;
    }
  }
  return false;
}

function onGlobalDictationKeyDown(event: KeyboardEvent) {
  if (event.repeat) return;
  if (!matchesKeymapChord(keymapBinding("voice.toggleDictation"), event)) {
    return;
  }
  if (triggerFocusedDictationToggle()) {
    event.preventDefault();
    event.stopPropagation();
  }
}

function ensureGlobalDictationHotkey() {
  if (globalHotkeyInstalled || typeof window === "undefined") return;
  globalHotkeyInstalled = true;
  window.addEventListener("keydown", onGlobalDictationKeyDown);
}

if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    if (globalHotkeyInstalled && typeof window !== "undefined") {
      window.removeEventListener("keydown", onGlobalDictationKeyDown);
      globalHotkeyInstalled = false;
    }
  });
}
