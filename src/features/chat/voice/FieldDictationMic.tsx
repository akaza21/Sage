import { useEffect, type RefObject } from "react";
import type { DictationInputElement } from "../composer/composerDictationRuntime";
import { DictationMicButton } from "./DictationMicButton";
import { useFieldDictation } from "./useFieldDictation";

export interface FieldDictationMicProps {
  text: string;
  onTextChange: (value: string) => void;
  scope: string;
  suspended?: boolean;
  inputRef: RefObject<DictationInputElement | null>;
  maxBytes?: number;
  singleLine?: boolean;
  copyOnDismiss?: boolean;
}

export default function FieldDictationMic({
  text,
  onTextChange,
  scope,
  suspended = false,
  inputRef,
  maxBytes,
  singleLine,
  copyOnDismiss = true,
}: FieldDictationMicProps) {
  const dictation = useFieldDictation({
    text,
    onTextChange,
    scope,
    suspended,
    inputRef,
    maxBytes,
    singleLine,
    copyOnDismiss,
  });
  useEffect(() => {
    const el = inputRef.current;
    if (!el || !dictation.listening) return;
    const onKeyDown = (event: Event) => {
      if ((event as KeyboardEvent).key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      dictation.stop();
    };
    el.addEventListener("keydown", onKeyDown, true);
    return () => el.removeEventListener("keydown", onKeyDown, true);
  }, [dictation, inputRef]);
  return (
    <DictationMicButton
      dictation={dictation}
      className="pill-button composer__mic voice-field-mic"
    />
  );
}
