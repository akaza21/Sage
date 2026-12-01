import { utf8ByteLength } from "../../../domain/text";

export interface LiveDictationSpan {
  utteranceId: number;
  start: number;
  end: number;
  text: string;
  rawTranscript: string;
}

export interface SpeechChunk {
  utteranceId: number;
  text: string;
  isFinal: boolean;
}

export interface DictationReconcilerState {
  text: string;
  selectionStart: number;
  selectionEnd: number;
  activeSpan: LiveDictationSpan | null;
  sealedUpTo: number;
  composing: boolean;
  pendingSpeech: SpeechChunk | null;
  committedSegments: string[];
}

export interface ReconcileOptions {
  maxBytes: number;
  singleLine?: boolean;
}

export interface SpeechApplyResult {
  state: DictationReconcilerState;
  changed: boolean;
  overflowText: string | null;
  caretChanged: boolean;
}

export interface UserEditResult {
  state: DictationReconcilerState;
  sealedUtteranceId: number | null;
}

export function createReconcilerState(
  text: string,
  selectionStart = text.length,
  selectionEnd = text.length,
): DictationReconcilerState {
  const start = clampOffset(selectionStart, text.length);
  const end = clampOffset(selectionEnd, text.length);
  return {
    text,
    selectionStart: Math.min(start, end),
    selectionEnd: Math.max(start, end),
    activeSpan: null,
    sealedUpTo: 0,
    composing: false,
    pendingSpeech: null,
    committedSegments: [],
  };
}

export function applySelectionMove(
  state: DictationReconcilerState,
  selectionStart: number,
  selectionEnd: number,
): DictationReconcilerState {
  const start = clampOffset(selectionStart, state.text.length);
  const end = clampOffset(selectionEnd, state.text.length);
  return {
    ...state,
    selectionStart: Math.min(start, end),
    selectionEnd: Math.max(start, end),
  };
}

export function setComposing(
  state: DictationReconcilerState,
  composing: boolean,
  options: ReconcileOptions,
): SpeechApplyResult {
  const next: DictationReconcilerState = { ...state, composing };
  if (!composing && state.pendingSpeech) {
    const queued = state.pendingSpeech;
    return applySpeech({ ...next, pendingSpeech: null }, queued, options);
  }
  return {
    state: next,
    changed: false,
    overflowText: null,
    caretChanged: false,
  };
}

/**
 * Reconciles a direct user edit against any live partial span.
 * - Case A (edit strictly before span): shifts span offsets by delta.
 * - Case B (edit strictly after span): preserves span offsets unchanged.
 * - Case C (edit overlaps/mutates inside span): Freeze-and-Split — preserves
 *   the user's edit verbatim, clears the active span, and returns
 *   `sealedUtteranceId` so subsequent speech opens a fresh anchor at the caret.
 */
export function applyUserEdit(
  state: DictationReconcilerState,
  nextText: string,
  selectionStart: number,
  selectionEnd: number,
): UserEditResult {
  const start = clampOffset(selectionStart, nextText.length);
  const end = clampOffset(selectionEnd, nextText.length);
  const selStart = Math.min(start, end);
  const selEnd = Math.max(start, end);

  if (nextText === state.text) {
    return {
      state: { ...state, selectionStart: selStart, selectionEnd: selEnd },
      sealedUtteranceId: null,
    };
  }

  const span = state.activeSpan;
  if (!span) {
    return {
      state: {
        ...state,
        text: nextText,
        selectionStart: selStart,
        selectionEnd: selEnd,
      },
      sealedUtteranceId: null,
    };
  }

  const { editStart, oldEditEnd, delta } = diffEditBounds(state.text, nextText);

  // Case A: user edited strictly before the active partial span.
  if (oldEditEnd <= span.start) {
    return {
      state: {
        ...state,
        text: nextText,
        selectionStart: selStart,
        selectionEnd: selEnd,
        activeSpan: {
          ...span,
          start: span.start + delta,
          end: span.end + delta,
        },
      },
      sealedUtteranceId: null,
    };
  }

  // Case B: user edited strictly after the active partial span.
  if (editStart >= span.end) {
    return {
      state: {
        ...state,
        text: nextText,
        selectionStart: selStart,
        selectionEnd: selEnd,
      },
      sealedUtteranceId: null,
    };
  }

  // Case C: user edited inside or across the active span -> Freeze-and-Split.
  return {
    state: {
      ...state,
      text: nextText,
      selectionStart: selStart,
      selectionEnd: selEnd,
      activeSpan: null,
      sealedUpTo: Math.max(state.sealedUpTo, span.utteranceId),
      committedSegments: span.rawTranscript
        ? [...state.committedSegments, span.rawTranscript]
        : state.committedSegments,
    },
    sealedUtteranceId: span.utteranceId,
  };
}

export function applySpeech(
  state: DictationReconcilerState,
  chunk: SpeechChunk,
  options: ReconcileOptions,
): SpeechApplyResult {
  if (chunk.utteranceId <= state.sealedUpTo) {
    return { state, changed: false, overflowText: null, caretChanged: false };
  }
  const spoken = sanitizeTranscript(chunk.text, options.singleLine);
  if (!spoken) {
    return { state, changed: false, overflowText: null, caretChanged: false };
  }
  if (state.composing) {
    return {
      state: { ...state, pendingSpeech: { ...chunk, text: spoken } },
      changed: false,
      overflowText: null,
      caretChanged: false,
    };
  }

  let base = state;
  let replaceStart: number;
  let replaceEnd: number;

  if (base.activeSpan && base.activeSpan.utteranceId === chunk.utteranceId) {
    replaceStart = base.activeSpan.start;
    replaceEnd = base.activeSpan.end;
  } else {
    if (base.activeSpan) {
      base = {
        ...base,
        activeSpan: null,
        committedSegments: base.activeSpan.rawTranscript
          ? [...base.committedSegments, base.activeSpan.rawTranscript]
          : base.committedSegments,
      };
    }
    replaceStart = base.selectionStart;
    replaceEnd = base.selectionEnd;
  }

  const prefix = base.text.slice(0, replaceStart);
  const suffix = base.text.slice(replaceEnd);
  const leading =
    prefix.length > 0 && !/[\s([{'"`“‘/-]$/.test(prefix) ? " " : "";
  const trailing =
    suffix.length > 0 && !/^[\s.,!?;:)\]}'"”’]/.test(suffix) ? " " : "";

  const baseOverhead = utf8ByteLength(prefix) + utf8ByteLength(suffix);
  const paddingBytes = utf8ByteLength(leading) + utf8ByteLength(trailing);
  const availableForSpoken = Math.max(
    0,
    options.maxBytes - baseOverhead - paddingBytes,
  );

  let accepted = spoken;
  let overflowText: string | null = null;
  if (utf8ByteLength(spoken) > availableForSpoken) {
    const split = splitToUtf8Budget(spoken, availableForSpoken);
    accepted = split.fit;
    overflowText = split.overflow;
  }

  if (!accepted) {
    return {
      state: {
        ...base,
        activeSpan: chunk.isFinal ? null : base.activeSpan,
      },
      changed: false,
      overflowText: overflowText ?? spoken,
      caretChanged: false,
    };
  }

  const inserted = `${leading}${accepted}${trailing}`;
  const nextText = `${prefix}${inserted}${suffix}`;
  const delta = inserted.length - (replaceEnd - replaceStart);
  const speechEndCaret = replaceStart + leading.length + accepted.length;

  let nextSelStart = base.selectionStart;
  let nextSelEnd = base.selectionEnd;
  if (base.selectionEnd <= replaceStart && base.selectionStart < replaceStart) {
    // User caret is strictly before the dictated span: never steal it.
  } else if (base.selectionStart >= replaceEnd) {
    nextSelStart = base.selectionStart + delta;
    nextSelEnd = base.selectionEnd + delta;
  } else {
    nextSelStart = speechEndCaret;
    nextSelEnd = speechEndCaret;
  }

  // If the caret sat right at the insertion point (empty selection at replaceStart),
  // advance it to the end of the dictated text so continued typing flows naturally.
  if (
    base.selectionStart === replaceStart &&
    base.selectionEnd === replaceEnd
  ) {
    nextSelStart = speechEndCaret;
    nextSelEnd = speechEndCaret;
  }

  const nextSpan: LiveDictationSpan | null =
    chunk.isFinal || overflowText !== null
      ? null
      : {
          utteranceId: chunk.utteranceId,
          start: replaceStart,
          end: replaceStart + inserted.length,
          text: inserted,
          rawTranscript: accepted,
        };

  const nextCommitted =
    chunk.isFinal || overflowText !== null
      ? [...base.committedSegments, accepted]
      : base.committedSegments;

  const caretChanged =
    nextSelStart !== base.selectionStart || nextSelEnd !== base.selectionEnd;

  return {
    state: {
      ...base,
      text: nextText,
      selectionStart: nextSelStart,
      selectionEnd: nextSelEnd,
      activeSpan: nextSpan,
      committedSegments: nextCommitted,
    },
    changed: nextText !== base.text,
    overflowText,
    caretChanged,
  };
}

/** Collects everything spoken during the current dictation session for fallback copy. */
export function fullSessionTranscript(state: DictationReconcilerState): string {
  const parts = [...state.committedSegments];
  if (state.activeSpan?.rawTranscript) {
    parts.push(state.activeSpan.rawTranscript);
  }
  return parts.join(" ").trim();
}

function sanitizeTranscript(raw: string, singleLine?: boolean): string {
  const cleaned = singleLine ? raw.replace(/[\r\n]+/g, " ") : raw;
  return cleaned.trim();
}

function clampOffset(offset: number, length: number): number {
  if (!Number.isFinite(offset)) return length;
  return Math.max(0, Math.min(length, Math.trunc(offset)));
}

function diffEditBounds(prev: string, next: string) {
  let prefix = 0;
  const minLen = Math.min(prev.length, next.length);
  while (
    prefix < minLen &&
    prev.charCodeAt(prefix) === next.charCodeAt(prefix)
  ) {
    prefix += 1;
  }
  let prevEnd = prev.length;
  let nextEnd = next.length;
  while (
    prevEnd > prefix &&
    nextEnd > prefix &&
    prev.charCodeAt(prevEnd - 1) === next.charCodeAt(nextEnd - 1)
  ) {
    prevEnd -= 1;
    nextEnd -= 1;
  }
  return {
    editStart: prefix,
    oldEditEnd: prevEnd,
    delta: next.length - prev.length,
  };
}

function splitToUtf8Budget(
  text: string,
  budgetBytes: number,
): { fit: string; overflow: string } {
  if (budgetBytes <= 0) {
    return { fit: "", overflow: text };
  }
  let end = 0;
  let lastSpace = -1;
  let used = 0;
  for (const ch of text) {
    const chBytes = utf8ByteLength(ch);
    if (used + chBytes > budgetBytes) break;
    used += chBytes;
    end += ch.length;
    if (/\s/.test(ch)) lastSpace = end;
  }
  if (end === 0) {
    return { fit: "", overflow: text };
  }
  // Avoid chopping a short word mid-word when space is almost exhausted; move
  // the whole word into clipboard overflow instead.
  if (
    lastSpace === -1 &&
    end < text.length &&
    !/\s/.test(text[end] ?? "") &&
    budgetBytes < 40
  ) {
    return { fit: "", overflow: text };
  }
  const cut = lastSpace > 0 && lastSpace >= end - 24 ? lastSpace : end;
  const fit = text.slice(0, cut).trimEnd();
  const overflow = text.slice(cut).trimStart();
  return { fit, overflow: overflow || text.slice(end).trimStart() };
}
