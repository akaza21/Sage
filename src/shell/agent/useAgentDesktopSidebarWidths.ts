import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  AGENT_ICON_RAIL_WIDTH,
  type AgentDesktopSidebarPriority,
  type AgentDesktopSidebarWidths,
} from "../workbenchSidebarResize";
import { agentWorkbenchLayout } from "./agentWorkbenchLayout";
import { writeWorkbenchLayout } from "../workbenchLayoutStorage";

export function useAgentDesktopSidebarWidths(
  artifactExpanded: boolean,
  navigationCollapsed = false,
  navigationOverlayOpen = false,
  storedSidebarWidth?: number,
) {
  const [viewportWidth, setViewportWidth] = useState(window.innerWidth);
  const [widthRequests, setWidthRequests] = useState<
    Partial<AgentDesktopSidebarWidths>
  >(() =>
    storedSidebarWidth === undefined
      ? {}
      : { leftRailWidth: storedSidebarWidth + AGENT_ICON_RAIL_WIDTH },
  );
  const [priority, setPriority] =
    useState<AgentDesktopSidebarPriority>("artifact");
  const latestRef = useRef({
    viewportWidth,
    artifactExpanded,
    navigationCollapsed,
    navigationOverlayOpen,
    widthRequests,
  });
  useLayoutEffect(() => {
    Object.assign(latestRef.current, {
      viewportWidth,
      artifactExpanded,
      navigationCollapsed,
      navigationOverlayOpen,
      widthRequests,
    });
  });

  useEffect(() => {
    let frame = 0;
    const resize = () => {
      if (!frame)
        frame = requestAnimationFrame(() => {
          frame = 0;
          setViewportWidth(window.innerWidth);
        });
    };
    window.addEventListener("resize", resize);
    return () => {
      window.removeEventListener("resize", resize);
      if (frame) cancelAnimationFrame(frame);
    };
  }, []);

  const previewWidth = useCallback(
    (
      prioritize: AgentDesktopSidebarPriority,
      width: number,
      container: HTMLElement | null,
    ) => {
      if (!container) return;
      const s = latestRef.current;
      const preview = agentWorkbenchLayout({
        viewportWidth: s.viewportWidth,
        artifactExpanded: s.artifactExpanded,
        navigationCollapsed: s.navigationCollapsed,
        navigationOverlayOpen: s.navigationOverlayOpen,
        requestedWidths: {
          ...s.widthRequests,
          [prioritize === "left" ? "leftRailWidth" : "artifactWidth"]: width,
        },
        prioritize,
      });
      container.style.gridTemplateColumns = preview.gridTemplateColumns;
    },
    [],
  );

  const changeWidth = useCallback(
    (prioritize: AgentDesktopSidebarPriority, width: number) => {
      setPriority(prioritize);
      if (prioritize === "left")
        writeWorkbenchLayout({
          agentSidebarWidth: width - AGENT_ICON_RAIL_WIDTH,
        });
      setWidthRequests((requests) => ({
        ...requests,
        [prioritize === "left" ? "leftRailWidth" : "artifactWidth"]: width,
      }));
    },
    [],
  );

  const layout = useMemo(
    () =>
      agentWorkbenchLayout({
        viewportWidth,
        artifactExpanded,
        navigationCollapsed,
        navigationOverlayOpen,
        requestedWidths: widthRequests,
        prioritize: priority,
      }),
    [
      artifactExpanded,
      navigationCollapsed,
      navigationOverlayOpen,
      priority,
      viewportWidth,
      widthRequests,
    ],
  );

  return { changeWidth, previewWidth, layout };
}
