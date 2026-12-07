import { useEffect, useRef, useState, type RefObject } from "react";

import { compareDecimalRevision } from "../../../../app/acp/acpProjectionMerge";
import type { AcpChatPage } from "../../../../domain/acp";

const storageKey = "sage:renderer-recreation-focus:v1";
const maximumEnvelopeBytes = 4096;
const maximumIdentityBytes = 512;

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
    raw = sessionStorage.getItem(storageKey);
    sessionStorage.removeItem(storageKey);
  } catch {
    return null;
  }
  if (!raw || utf8ByteLength(raw) > maximumEnvelopeBytes) return null;
  try {
    const value = JSON.parse(raw) as unknown;
    if (!value || typeof value !== "object" || Array.isArray(value))
      return null;
    const record = value as Record<string, unknown>;
    const strings = [
      "activityId",
      "chatId",
      "projectId",
      "projectionRevision",
      "sageId",
    ];
    if (
      Object.keys(record).sort().join("\0") !==
        `${strings.join("\0")}\0schemaVersion` ||
      record.schemaVersion !== 1 ||
      typeof record.projectionRevision !== "string" ||
      !/^[1-9][0-9]{0,19}$/.test(record.projectionRevision) ||
      strings.some((k) => {
        const v = record[k];
        return (
          typeof v !== "string" ||
          !v ||
          utf8ByteLength(v) > maximumIdentityBytes
        );
      })
    ) {
      return null;
    }
    return record as unknown as FocusEnvelope;
  } catch {
    return null;
  }
}

function writeEnvelope(surface: HTMLElement, page: AcpChatPage) {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement) || !surface.contains(active)) return;
  const target = active.closest<HTMLElement>("[data-sage-id]");
  const activity = target?.closest<HTMLElement>("[data-sage-activity-id]");
  const sageId = target?.dataset.sageId;
  const activityId = activity?.dataset.sageActivityId;
  if (!sageId || !activityId) return;
  const envelope: FocusEnvelope = {
    schemaVersion: 1,
    projectId: page.projectId,
    chatId: page.chatId,
    projectionRevision: page.projectionRevision,
    sageId,
    activityId,
  };
  const raw = JSON.stringify(envelope);
  if (utf8ByteLength(raw) > maximumEnvelopeBytes) return;
  try {
    sessionStorage.setItem(storageKey, raw);
  } catch {
    // Renderer recreation focus is a best-effort disposable enhancement.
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
  attribute: "sageId" | "sageActivityId",
  value: string,
) {
  const selector =
    attribute === "sageId" ? "[data-sage-id]" : "[data-sage-activity-id]";
  for (const element of root.querySelectorAll<HTMLElement>(selector)) {
    if (element.dataset[attribute] === value) return element;
  }
}

export function rendererRecreationPagehideListenerCount(): number {
  return pagehideListenerCount;
}

export function lastRendererRecreationFocusOutcome(): RendererRecreationFocusOutcome | null {
  return lastFocusOutcome;
}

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

  const listenForPagehide = page !== null;
  useEffect(() => {
    if (!listenForPagehide) return;
    function preserveFocus() {
      const surface = surfaceRef.current;
      const currentPage = pageRef.current;
      if (surface && currentPage) writeEnvelope(surface, currentPage);
    }
    window.addEventListener("pagehide", preserveFocus);
    pagehideListenerCount += 1;
    return () => {
      window.removeEventListener("pagehide", preserveFocus);
      pagehideListenerCount -= 1;
    };
  }, [listenForPagehide, surfaceRef]);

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
    const revision = compareDecimalRevision(
      page.projectionRevision,
      pending.projectionRevision,
    );
    if (revision === null) return fail();
    if (revision < 0) return;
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
      (element): element is HTMLElement =>
        element instanceof HTMLElement && element.tagName === "SUMMARY",
    );
    summary?.focus();
    lastFocusOutcome =
      summary && document.activeElement === summary
        ? "activity-summary-fallback"
        : "no-restoration-when-no-valid-envelope";
  }, [page, pending, surfaceRef]);
}
import { utf8ByteLength } from "../../../../domain/text";
