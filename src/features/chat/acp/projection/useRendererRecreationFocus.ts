import { useEffect, useRef, useState, type RefObject } from "react";

import { compareDecimalRevision } from "../../../../app/acp/acpProjectionMerge";
import type { AcpChatPage } from "../../../../domain/acp";
import { utf8ByteLength } from "../../../../domain/text";

const STORAGE_KEY = "sage:renderer-recreation-focus:v1";
const MAX_ENVELOPE_BYTES = 4096;
const MAX_ID_BYTES = 512;
const FIELDS = [
  "activityId",
  "chatId",
  "projectId",
  "projectionRevision",
  "sageId",
] as const;

interface FocusEnvelope {
  schemaVersion: 1;
  projectId: string;
  chatId: string;
  projectionRevision: string;
  sageId: string;
  activityId: string;
}

function readEnvelope(): FocusEnvelope | null {
  let raw: string | null;
  try {
    raw = sessionStorage.getItem(STORAGE_KEY);
    sessionStorage.removeItem(STORAGE_KEY);
  } catch {
    return null;
  }
  if (!raw || utf8ByteLength(raw) > MAX_ENVELOPE_BYTES) return null;
  try {
    const v = JSON.parse(raw) as unknown;
    if (!v || typeof v !== "object" || Array.isArray(v)) return null;
    const rec = v as Record<string, unknown>;
    if (
      Object.keys(rec).sort().join("\0") !==
        `${FIELDS.join("\0")}\0schemaVersion` ||
      rec.schemaVersion !== 1 ||
      typeof rec.projectionRevision !== "string" ||
      !/^[1-9][0-9]{0,19}$/.test(rec.projectionRevision) ||
      FIELDS.some((k) => {
        const s = rec[k];
        return typeof s !== "string" || !s || utf8ByteLength(s) > MAX_ID_BYTES;
      })
    )
      return null;
    return rec as unknown as FocusEnvelope;
  } catch {
    return null;
  }
}

function writeEnvelope(surface: HTMLElement, page: AcpChatPage) {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement) || !surface.contains(active)) return;
  const target = active.closest<HTMLElement>("[data-sage-id]");
  const sageId = target?.dataset.sageId;
  const activityId = target?.closest<HTMLElement>("[data-sage-activity-id]")
    ?.dataset.sageActivityId;
  if (!sageId || !activityId) return;
  const raw = JSON.stringify({
    schemaVersion: 1,
    projectId: page.projectId,
    chatId: page.chatId,
    projectionRevision: page.projectionRevision,
    sageId,
    activityId,
  });
  if (utf8ByteLength(raw) > MAX_ENVELOPE_BYTES) return;
  try {
    sessionStorage.setItem(STORAGE_KEY, raw);
  } catch {
    // Best-effort disposable enhancement.
  }
}

export const RENDERER_RECREATION_FOCUS_OUTCOMES = [
  "exact-sage-id",
  "activity-summary-fallback",
  "no-restoration-when-no-valid-envelope",
] as const;

export type RendererRecreationFocusOutcome =
  (typeof RENDERER_RECREATION_FOCUS_OUTCOMES)[number];

let pagehideListenerCount = 0;
let lastFocusOutcome: RendererRecreationFocusOutcome | null = null;

function matchingElement(
  root: HTMLElement,
  attr: "sageId" | "sageActivityId",
  value: string,
) {
  const sel = attr === "sageId" ? "[data-sage-id]" : "[data-sage-activity-id]";
  for (const el of root.querySelectorAll<HTMLElement>(sel)) {
    if (el.dataset[attr] === value) return el;
  }
}

export const rendererRecreationPagehideListenerCount = () =>
  pagehideListenerCount;
export const lastRendererRecreationFocusOutcome = () => lastFocusOutcome;
export function resetRendererRecreationFocusEvidence(): void {
  lastFocusOutcome = null;
}

export function useRendererRecreationFocus(
  surfaceRef: RefObject<HTMLElement | null>,
  page: AcpChatPage | null,
) {
  const [pending] = useState(readEnvelope);
  const consumedRef = useRef(false);
  const pageRef = useRef(page);
  useEffect(() => {
    pageRef.current = page;
  }, [page]);

  const listen = page !== null;
  useEffect(() => {
    if (!listen) return;
    const preserve = () => {
      if (surfaceRef.current && pageRef.current)
        writeEnvelope(surfaceRef.current, pageRef.current);
    };
    window.addEventListener("pagehide", preserve);
    pagehideListenerCount += 1;
    return () => {
      window.removeEventListener("pagehide", preserve);
      pagehideListenerCount -= 1;
    };
  }, [listen, surfaceRef]);

  useEffect(() => {
    if (consumedRef.current || !page || !surfaceRef.current) return;
    const fail = () => {
      lastFocusOutcome = "no-restoration-when-no-valid-envelope";
      consumedRef.current = true;
    };
    if (
      !pending ||
      pending.projectId !== page.projectId ||
      pending.chatId !== page.chatId
    )
      return fail();
    const rev = compareDecimalRevision(
      page.projectionRevision,
      pending.projectionRevision,
    );
    if (rev === null) return fail();
    if (rev < 0) return;
    consumedRef.current = true;
    const surface = surfaceRef.current;
    const target = matchingElement(surface, "sageId", pending.sageId);
    if (target && !target.closest("details:not([open])")) {
      target.focus();
      if (document.activeElement === target) {
        lastFocusOutcome = "exact-sage-id";
        return;
      }
    }
    const activity = matchingElement(
      surface,
      "sageActivityId",
      pending.activityId,
    );
    const summary = [...(activity?.children ?? [])].find(
      (el): el is HTMLElement =>
        el instanceof HTMLElement && el.tagName === "SUMMARY",
    );
    summary?.focus();
    lastFocusOutcome =
      summary && document.activeElement === summary
        ? "activity-summary-fallback"
        : "no-restoration-when-no-valid-envelope";
  }, [page, pending, surfaceRef]);
}
