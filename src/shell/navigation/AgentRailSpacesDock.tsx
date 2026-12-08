import {
  useActiveTabId,
  useOpenProjectId,
  useWorkbenchTabs,
} from "../../app/workbenchReads";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Globe2 } from "../../ui/leanIcons";
import { LayoutGrid } from "../../ui/leanIconNodesLazy";

import { MenuPopover } from "../../ui/MenuPopover";
import {
  pointerPopoverPosition,
  type PopoverPoint,
} from "../../ui/pointerPopoverPosition";
import { usePinnedAppsStore } from "../../features/browser";
import { BrowserFavicon } from "../../ui/browserFavicon";
import type {
  PinnedAppScope,
  PinnedAppView,
} from "../../ports/nativePinnedAppsPort";
import {
  findSpaceForTab,
  hostnameForSpaceUrl,
  useBrowserTabDrag,
  useBrowserTabPointerDrag,
  useSpacesRailPulsing,
} from "../tabs/spacesDrag";
import { SpacesFlyoutPopover } from "../tabs/SpacesFlyoutPopover";
import "./pinned-apps.css";

const MAX_RAIL_SPACES = 3;

function monogramFor(app: PinnedAppView): string {
  if (app.iconKind === "monogram" && app.iconValue) return app.iconValue;
  return app.title.trim().slice(0, 1).toUpperCase() || "S";
}

export function AgentRailSpacesDock() {
  const apps = usePinnedAppsStore((s) => s.apps);
  const refresh = usePinnedAppsStore((s) => s.refresh);
  const openApp = usePinnedAppsStore((s) => s.open);
  const update = usePinnedAppsStore((s) => s.update);
  const unpin = usePinnedAppsStore((s) => s.unpin);
  const currentProjectId = useOpenProjectId();
  const tabs = useWorkbenchTabs();
  const activeTabId = useActiveTabId();
  const activeTab =
    tabs.find((tab) => tab.id === activeTabId && tab.kind === "browser") ??
    null;
  const drag = useBrowserTabDrag();
  const pulsing = useSpacesRailPulsing();
  useBrowserTabPointerDrag();
  const [flyoutOpen, setFlyoutOpen] = useState(false);
  const [contextMenu, setContextMenu] = useState<{
    app: PinnedAppView;
    point: PopoverPoint;
  } | null>(null);
  const spacesBtnRef = useRef<HTMLButtonElement>(null);
  const contextAnchorRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    void refresh(currentProjectId);
  }, [currentProjectId, refresh]);

  const activeSpace = activeTab
    ? findSpaceForTab(apps, activeTab.id, activeTab.browserUrl)
    : null;
  const topSpaces = apps.slice(0, MAX_RAIL_SPACES);
  const overflowCount = Math.max(0, apps.length - MAX_RAIL_SPACES);
  const railRect = drag
    ? document
        .querySelector<HTMLElement>("[data-spaces-drop-zone]")
        ?.getBoundingClientRect()
    : null;

  return (
    <>
      {topSpaces.map((app) => {
        const host = hostnameForSpaceUrl(app.url, app.allowedOrigin);
        const label = `${app.title} · ${host}`;
        const active = activeSpace?.id === app.id;
        return (
          <button
            key={app.id}
            type="button"
            className={`sp-btn${active ? " sp-btn--active" : ""}`}
            aria-label={label}
            aria-current={active ? "page" : undefined}
            data-tooltip={label}
            onClick={() => void openApp(app.id)}
            onContextMenu={(event) => {
              event.preventDefault();
              contextAnchorRef.current = event.currentTarget;
              setContextMenu({
                app,
                point: { x: event.clientX, y: event.clientY },
              });
            }}
          >
            <span className="sp-ico" aria-hidden="true">
              {app.iconKind === "favicon" ? (
                <BrowserFavicon
                  value={app.iconValue}
                  className="sp-fav"
                  fallback={<span>{monogramFor(app)}</span>}
                />
              ) : (
                <span>{monogramFor(app)}</span>
              )}
            </span>
          </button>
        );
      })}
      <button
        ref={spacesBtnRef}
        type="button"
        className={`sp-btn${pulsing ? " sp-btn--pulse" : ""}`}
        aria-label="Spaces"
        data-tooltip={overflowCount > 0 ? `Spaces (${apps.length})` : "Spaces"}
        aria-haspopup="dialog"
        aria-expanded={flyoutOpen}
        onClick={() => setFlyoutOpen((value) => !value)}
      >
        <LayoutGrid size={18} aria-hidden="true" />
        {overflowCount > 0 ? (
          <span className="sp-cnt" aria-hidden="true">
            +{overflowCount}
          </span>
        ) : null}
      </button>

      <SpacesFlyoutPopover
        open={flyoutOpen}
        triggerRef={spacesBtnRef}
        currentProjectId={currentProjectId}
        activeSpaceId={activeSpace?.id ?? null}
        onClose={() => setFlyoutOpen(false)}
      />

      {contextMenu ? (
        <MenuPopover
          id="rail-space-context-menu"
          open
          ariaLabel={`${contextMenu.app.title} actions`}
          className="sp-menu"
          triggerRef={contextAnchorRef}
          positionAt={(popover) =>
            pointerPopoverPosition(contextMenu.point, popover)
          }
          onDismiss={() => setContextMenu(null)}
        >
          {currentProjectId ? (
            <button
              type="button"
              className="menu-item"
              role="menuitem"
              onClick={() => {
                const target = contextMenu.app;
                const nextScope: PinnedAppScope =
                  target.scope === "global" ? "project" : "global";
                setContextMenu(null);
                void update(
                  {
                    appId: target.id,
                    scope: nextScope,
                    projectId:
                      nextScope === "project" ? currentProjectId : null,
                  },
                  currentProjectId,
                );
              }}
            >
              {contextMenu.app.scope === "global"
                ? "Pin to this project only"
                : "Move to Global"}
            </button>
          ) : null}
          <button
            type="button"
            className="menu-item sp-del"
            role="menuitem"
            onClick={() => {
              const target = contextMenu.app;
              setContextMenu(null);
              void unpin(target.id, currentProjectId);
            }}
          >
            Unpin from Spaces
          </button>
        </MenuPopover>
      ) : null}

      {drag
        ? createPortal(
            <>
              <div
                className={`sp-chip${drag.overRail ? " sp-chip--ok" : ""}`}
                style={{ left: drag.x + 14, top: drag.y + 12 }}
                aria-hidden="true"
              >
                <BrowserFavicon
                  value={drag.favicon}
                  className="sp-fav"
                  fallback={<Globe2 size={14} aria-hidden="true" />}
                />
                <span className="sp-chip__t">{drag.title}</span>
              </div>
              <div
                className={`sp-hint${drag.overRail ? " sp-hint--ok" : ""}`}
                style={{
                  left: Math.round((railRect?.right ?? 48) + 8),
                  top: Math.max(
                    48,
                    Math.min(window.innerHeight - 56, Math.round(drag.y - 14)),
                  ),
                }}
                role="status"
              >
                Drop to pin to Spaces
              </div>
            </>,
            document.body,
          )
        : null}
    </>
  );
}
