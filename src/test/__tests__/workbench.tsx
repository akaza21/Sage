import { useRef } from "react";

import { acpProjectionStoreFor } from "../../features/chat/acp/state/acpProjectionRegistry";
import { useWorkbenchStore } from "../../app/store";
import type { AcpChatPage, ProjectGeneration } from "../../domain/acp";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import type { WorkbenchTab } from "../../domain/chat";
import type { ResourceRef } from "../../domain/resource";
import { useRendererRecreationFocus } from "../../features/chat/acp/projection/useRendererRecreationFocus";

export function seedRepository(
  store = useWorkbenchStore,
  options?: {
    projectId?: string;
    name?: string;
    rootId?: string;
    branch?: string;
    branches?: string[];
  },
): void {
  const projectId = options?.projectId ?? "project-a";
  const name = options?.name ?? "Alpha";
  const rootId = options?.rootId ?? "root-a";
  const branch = options?.branch ?? "main";
  const branches = options?.branches ?? ["main", "topic"];
  store.setState({
    project: {
      id: projectId,
      name,
      roots: [
        {
          id: rootId,
          name,
          ordinal: 0,
          availability: "available",
          message: null,
        },
      ],
    },
    repositories: {
      roots: [
        {
          rootId,
          state: "repository",
          branch,
          branches,
          changes: [],
          truncated: false,
          elapsedMs: 1,
          message: null,
        },
      ],
      truncated: false,
      elapsedMs: 1,
    },
  });
}

export function seedArtifactOwner(
  owner: AgentArtifactOwner,
  options?: { title?: string; revision?: string },
): void {
  const store = acpProjectionStoreFor(owner.chatId);
  const scope = {
    projectId: owner.projectId,
    projectGeneration: "0" as ProjectGeneration,
    chatId: owner.chatId,
  };
  store.getState().activateScope(scope);
  store.getState().applyAuthoritativePage(scope, {
    projectId: owner.projectId,
    chatId: owner.chatId,
    title: options?.title ?? "Chat B",
    projectionRevision: options?.revision ?? "1",
    currentSessionId: owner.sessionId,
    sessions: [],
    turns: [],
    nextCursor: null,
  } as unknown as AcpChatPage);
}

export function FocusHarness({
  value,
  open = true,
  target = true,
}: {
  value: AcpChatPage | null;
  open?: boolean;
  target?: boolean;
}) {
  const surfaceRef = useRef<HTMLElement>(null);
  useRendererRecreationFocus(surfaceRef, value);
  return (
    <section ref={surfaceRef}>
      <details data-sage-activity-id="activity-a" open={open}>
        <summary>Activity summary</summary>
        {target ? (
          <div data-sage-id="item-a" role="treeitem" tabIndex={0}>
            Item
          </div>
        ) : null}
      </details>
    </section>
  );
}

export function fileTab(
  resourceOrPath: ResourceRef | string,
  overrides?: Partial<WorkbenchTab>,
): WorkbenchTab {
  if (typeof resourceOrPath === "string") {
    const title = resourceOrPath.split("/").at(-1) ?? resourceOrPath;
    return {
      id: `file:root-a:${resourceOrPath}`,
      kind: "file",
      title,
      position: 0,
      pinned: false,
      dirty: false,
      resource: { rootId: "root-a", relativePath: resourceOrPath },
      ...overrides,
    };
  }
  return {
    id: `file:${resourceOrPath.relativePath}`,
    kind: "file",
    title: resourceOrPath.relativePath,
    position: 0,
    pinned: false,
    dirty: false,
    resource: resourceOrPath,
    ...overrides,
  };
}
