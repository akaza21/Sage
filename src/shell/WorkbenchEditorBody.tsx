import { Activity, type CSSProperties, type ReactNode } from "react";
import { ExplorerReleasesOpenFiles } from "../shared/state/workbenchSlots";
import {
  LazyModuleBoundary,
  preloadLazyModule,
} from "../ui/LazyModuleBoundary";
import { RightSidebar } from "./chrome/RightSidebar";
import type { TabStripProps } from "./tabs/TabStrip";
import {
  EDITOR_ACTIVITY_BAR_WIDTH,
  EDITOR_TOOL_RAIL_WIDTH,
} from "./workbenchSidebarResize";
import { WorkbenchSidebarSplitter } from "./WorkbenchSidebarSplitter";
import { EDITOR_CANVAS_KINDS } from "../shared/state/workbenchWindowMode";

const loadEditorCanvas = () => import("./ActiveEditorCanvas");
// The Editor's tab strip stays off the Agent startup path.
const loadTabStrip = () => import("./tabs/TabStrip");

export function preloadEditorBody(): void {
  preloadLazyModule(loadEditorCanvas);
  preloadLazyModule(loadTabStrip);
}

function editorGridColumns(sidebarOpen: boolean, width: number): string {
  return `${sidebarOpen ? `${width + EDITOR_ACTIVITY_BAR_WIDTH}px 8px` : `${EDITOR_ACTIVITY_BAR_WIDTH}px 0`} minmax(0, 1fr)`;
}

export function WorkbenchEditorBody({
  compact,
  documentVisible,
  drawerOpen,
  editorToolMode,
  editorToolRailWidth,
  hasEditorTabs,
  sidebarOpen,
  onEditorToolRailWidthChange,
  onOpenAgent,
  terminalDockSlot,
}: {
  compact: boolean;
  documentVisible: boolean;
  drawerOpen: boolean;
  editorToolMode: "overlay" | "docked";
  editorToolRailWidth: number;
  hasEditorTabs: boolean;
  sidebarOpen: boolean;
  onEditorToolRailWidthChange: (width: number) => void;
  onOpenAgent: () => void;
  terminalDockSlot: ReactNode;
}) {
  const bodyStyle: CSSProperties | undefined = compact
    ? undefined
    : {
        // A hidden side bar returns its width to the editor canvas.
        gridTemplateColumns: editorGridColumns(
          sidebarOpen,
          editorToolRailWidth,
        ),
      };
  return (
    <Activity mode={documentVisible ? "visible" : "hidden"}>
      <div
        className="workbench__body"
        style={bodyStyle}
        data-editor-tools={editorToolMode}
        data-sidebar-open={sidebarOpen ? "true" : undefined}
      >
        <ExplorerReleasesOpenFiles.Provider value={true}>
          <RightSidebar compact={compact} />
        </ExplorerReleasesOpenFiles.Provider>
        {!compact ? (
          <WorkbenchSidebarSplitter
            ariaLabel="Resize Editor tool rail"
            side="leading"
            value={editorToolRailWidth}
            width={EDITOR_TOOL_RAIL_WIDTH}
            pointerOffsetAdjustment={EDITOR_ACTIVITY_BAR_WIDTH}
            onPreview={(width, splitter) => {
              if (splitter.parentElement) {
                splitter.parentElement.style.gridTemplateColumns =
                  editorGridColumns(sidebarOpen, width);
              }
            }}
            onChange={onEditorToolRailWidthChange}
          />
        ) : null}
        <div
          className={`center-region surface surface--card${hasEditorTabs ? "" : " center-region--empty-tabs"}`}
          inert={drawerOpen}
          aria-hidden={drawerOpen || undefined}
        >
          <Activity mode={!drawerOpen ? "visible" : "hidden"}>
            <div className="workbench__tabs">
              <LazyModuleBoundary<TabStripProps>
                label="tabs"
                load={loadTabStrip}
                fallback={null}
                render={(TabStrip) => (
                  <TabStrip
                    kinds={[...EDITOR_CANVAS_KINDS]}
                    showNewChat={false}
                  />
                )}
              />
            </div>
            <LazyModuleBoundary
              label="Editor"
              load={loadEditorCanvas}
              render={(ActiveEditorCanvas) => (
                <ActiveEditorCanvas onOpenAgent={onOpenAgent} />
              )}
            />
            {terminalDockSlot}
          </Activity>
        </div>
      </div>
    </Activity>
  );
}
