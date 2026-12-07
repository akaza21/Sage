import {
  MAX_VISIBLE_ACP_PROJECTION_SLOTS,
  occupiedAcpProjectionSlotCount,
} from "../../../../app/acp/acpProjectionRegistry";
import type { HarnessDefinition } from "../../../../domain/harness";
import type { WorkbenchWindowMode } from "../../../../shared/state/workbenchWindowMode";
import {
  RENDERER_RECREATION_FOCUS_OUTCOMES,
  lastRendererRecreationFocusOutcome,
  rendererRecreationPagehideListenerCount,
  type RendererRecreationFocusOutcome,
} from "./useRendererRecreationFocus";

export interface RendererRecreationCollectorCandidate {
  windowMode: WorkbenchWindowMode;
  activeTabId: string | null;
  focusedChatId: string | null;
  harness: HarnessDefinition | undefined;
}

export function admitsFocusedCodexRendererRecreation(
  candidate: RendererRecreationCollectorCandidate,
): boolean {
  const { harness } = candidate;
  return Boolean(
    candidate.windowMode === "agent" &&
    candidate.activeTabId &&
    candidate.activeTabId === candidate.focusedChatId &&
    harness?.id === "codex" &&
    harness.transport === "acp" &&
    harness.source !== "development" &&
    harness.installState === "available" &&
    harness.bindingId === "codex-app-server",
  );
}

const RENDERER_RECREATION_PACKET_SCHEMA_VERSION = 1;
export const RENDERER_RECREATION_PACKET_EVAL_SCRIPT =
  '(function(){try{var collect=window.__SAGE_COLLECT_RENDERER_RECREATION_PACKET__;if(typeof collect!=="function")return null;return collect();}catch(_error){return null;}})()';
const MAX_ANNOUNCEMENT_KIND_BYTES = 16;
const MAX_PACKET_BYTES = 512;

export type RendererRecreationFrontendPacket = {
  schemaVersion: 1;
  liveRegions: {
    polite: 0 | 1;
    assertive: 0 | 1;
  };
  pagehideListeners: 0 | 1;
  focusOutcome: RendererRecreationFocusOutcome;
  projectionSlots: 0 | 1 | 2;
};

type RendererRecreationPacketCollectorHost = Window & {
  __SAGE_COLLECT_RENDERER_RECREATION_PACKET__?: () => RendererRecreationFrontendPacket | null;
};

function countLiveRegions(
  root: ParentNode,
): RendererRecreationFrontendPacket["liveRegions"] | null {
  if (typeof document === "undefined") return null;
  const nodes = root.querySelectorAll("[data-acp-announcement]");
  let polite = 0;
  let assertive = 0;
  for (const node of nodes) {
    if (!(node instanceof HTMLElement)) return null;
    const kind = node.dataset.acpAnnouncement ?? "";
    if (utf8ByteLength(kind) > MAX_ANNOUNCEMENT_KIND_BYTES) return null;
    if (kind === "polite") polite += 1;
    else if (kind === "assertive") assertive += 1;
    else return null;
    if (polite > 1 || assertive > 1) return null;
  }
  return polite === assertive
    ? ({ polite, assertive } as RendererRecreationFrontendPacket["liveRegions"])
    : null;
}

function isFocusOutcome(
  value: string | null,
): value is RendererRecreationFocusOutcome {
  return (
    value !== null &&
    (RENDERER_RECREATION_FOCUS_OUTCOMES as readonly string[]).includes(value)
  );
}

export function installRendererRecreationPacketCollector(): void {
  if (typeof window === "undefined") return;
  (
    window as RendererRecreationPacketCollectorHost
  ).__SAGE_COLLECT_RENDERER_RECREATION_PACKET__ =
    collectRendererRecreationPacket;
}

export function mountRendererRecreationPacketCollector(): () => void {
  if (typeof window === "undefined") return () => undefined;
  installRendererRecreationPacketCollector();
  const host = window as RendererRecreationPacketCollectorHost;
  return () => {
    if (
      host.__SAGE_COLLECT_RENDERER_RECREATION_PACKET__ ===
      collectRendererRecreationPacket
    ) {
      Reflect.deleteProperty(
        host,
        "__SAGE_COLLECT_RENDERER_RECREATION_PACKET__",
      );
    }
  };
}

export function collectRendererRecreationPacket(): RendererRecreationFrontendPacket | null {
  const liveRegions = countLiveRegions(document);
  return liveRegions
    ? admitRendererRecreationPacket({
        schemaVersion: RENDERER_RECREATION_PACKET_SCHEMA_VERSION,
        liveRegions,
        pagehideListeners: rendererRecreationPagehideListenerCount() as 0 | 1,
        focusOutcome:
          lastRendererRecreationFocusOutcome() as RendererRecreationFocusOutcome,
        projectionSlots: occupiedAcpProjectionSlotCount() as 0 | 1 | 2,
      })
    : null;
}

export function admitRendererRecreationPacket(
  packet: RendererRecreationFrontendPacket | null,
): RendererRecreationFrontendPacket | null {
  if (!packet) return null;
  if (utf8ByteLength(JSON.stringify(packet)) > MAX_PACKET_BYTES) return null;
  const { polite, assertive } = packet.liveRegions;
  if (
    packet.schemaVersion !== RENDERER_RECREATION_PACKET_SCHEMA_VERSION ||
    !isFocusOutcome(packet.focusOutcome) ||
    (polite !== 0 && polite !== 1) ||
    polite !== assertive ||
    (packet.pagehideListeners !== 0 && packet.pagehideListeners !== 1) ||
    polite !== packet.pagehideListeners ||
    packet.projectionSlots < 0 ||
    packet.projectionSlots > MAX_VISIBLE_ACP_PROJECTION_SLOTS
  ) {
    return null;
  }
  return packet;
}
import { utf8ByteLength } from "../../../../domain/text";
