import {
  useEffect,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
} from "react";
import { isImeComposing } from "../../../ui/imeComposition";

import {
  keymapBinding,
  matchesKeymapChord,
  type KeymapChordEvent,
} from "../../../domain/keymapRegistry";
import type { AcpConfigOption } from "../../../domain/acp/acpSessionConfig";
import { selectedConfigChoice } from "../../../domain/acp/acpSessionConfigControls";
import { shortcutLabel } from "../../../ui/shortcutLabel";
import { useFieldDictation } from "../voice/useFieldDictation";

export { shortcutLabel, usesMetaModifier } from "../../../ui/shortcutLabel";

export const COMPOSER_PROMPT_PLACEHOLDER =
  "Ask anything, @ to mention, / for commands";
const COMPOSER_PROMPT_PLACEHOLDER_DISABLED =
  "Choose an available harness before starting a session";
const COMPOSER_WORKSPACE_NAME_CAP = 48;

export function useComposerDictation(
  text: string,
  onTextChange: (value: string) => void,
  scope: string,
  suspended: boolean,
  inputRef: RefObject<HTMLTextAreaElement | null>,
) {
  return useFieldDictation({
    text,
    onTextChange,
    scope,
    suspended,
    inputRef,
  });
}

export function composerOptionLabel(
  option: AcpConfigOption | undefined,
): string | null {
  return option?.type === "select"
    ? selectedConfigChoice(option)?.name || option.currentValue
    : null;
}

export function composerShortcutLabel(usesMetaModifier: boolean): string {
  return shortcutLabel("l", usesMetaModifier);
}

export function composerPromptPlaceholder(
  canPrompt: boolean,
  sessionPromptUnavailable = false,
): string {
  if (!canPrompt) {
    if (sessionPromptUnavailable) return "This session cannot accept prompts.";
    return COMPOSER_PROMPT_PLACEHOLDER_DISABLED;
  }
  return COMPOSER_PROMPT_PLACEHOLDER;
}

export function composerWorkspaceName(
  project: { name: string; isInternal?: boolean } | null | undefined,
  maxLength = COMPOSER_WORKSPACE_NAME_CAP,
): string | null {
  if (!project || project.isInternal) return null;
  const name = project.name.trim();
  // eslint-disable-next-line no-control-regex -- rejects ASCII control characters in workspace names
  if (!name || /[\u0000-\u001f\u007f]/.test(name)) return null;
  if (name.length <= maxLength) return name;
  return `${name.slice(0, maxLength - 1)}…`;
}

export function isComposerFocusChord(event: KeymapChordEvent): boolean {
  return matchesKeymapChord(keymapBinding("focusComposer"), event);
}

export function useComposerFocusHotkey(
  composerRef: RefObject<HTMLTextAreaElement | null>,
  enabled: boolean,
): void {
  useEffect(() => {
    if (!enabled) {
      return;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (!isComposerFocusChord(event)) {
        return;
      }
      const composer = composerRef.current;
      if (!composer || composer.disabled) {
        return;
      }
      event.preventDefault();
      composer.focus();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [composerRef, enabled]);
}

export function handleComposerKeyDown(
  event: ReactKeyboardEvent<HTMLTextAreaElement>,
  slashLoading: boolean,
  text: string,
  listening: boolean,
  stopDictation: () => void,
  enabled: boolean,
): void {
  if (isImeComposing(event)) return;
  if (
    slashLoading &&
    event.key === "Enter" &&
    !event.shiftKey &&
    /^\/\S*$/u.test(text)
  )
    return event.preventDefault();
  if (event.key === "Escape" && listening) {
    event.preventDefault();
    return stopDictation();
  }
  if (enabled && matchesKeymapChord(keymapBinding("sendMessage"), event)) {
    event.preventDefault();
    event.currentTarget.form?.requestSubmit();
  }
}
