import { useState } from "react";

import type { WorkbenchTab } from "../domain/chat";
import { loadBrowserSurface as loadBrowserSurfaceModule } from "../features/browser";
import { loadChatSurface as loadChatSurfaceModule } from "../features/chat";
import { loadDiffSurface as loadDiffSurfaceModule } from "../features/diff";
import {
  loadExplorerSurface as loadExplorerSurfaceModule,
  loadFileSurface,
} from "../features/files";
import { loadOutlineSurface as loadOutlineSurfaceModule } from "../features/outline";
import { loadPreviewSurface as loadPreviewSurfaceModule } from "../features/preview";
import { loadSearchSurface } from "../features/search";
import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";
import {
  registerCanvasSurface,
  registerToolSurface,
  type CanvasSurfaceOptions,
} from "./surfaceRegistry";

// Explorer stays out of the startup bundle, which the Agent window shares.
let explorerModule: { default: React.ComponentType } | null = null;
const loadExplorerSurface = () =>
  loadExplorerSurfaceModule().then((module) => {
    explorerModule = module;
    return module;
  });
const loadChatSurface = () =>
  loadChatSurfaceModule().then(({ ChatSurface }) => ({
    default: ChatSurface,
  }));
const loadOutlineSurface = () =>
  loadOutlineSurfaceModule().then(({ OutlineSurface }) => ({
    default: OutlineSurface,
  }));
const loadSourceControlView = () =>
  import("./sourceControl/SourceControlView").then(({ SourceControlView }) => ({
    default: SourceControlView,
  }));
const loadPreviewSurface = () =>
  loadPreviewSurfaceModule().then(({ PreviewSurface }) => ({
    default: PreviewSurface,
  }));
const loadDiffSurface = () =>
  loadDiffSurfaceModule().then(({ DiffSurface }) => ({
    default: DiffSurface,
  }));
const loadBrowserSurface = () =>
  loadBrowserSurfaceModule().then(({ BrowserSurface }) => ({
    default: BrowserSurface,
  }));

function LazyToolSurface({
  label,
  load,
}: {
  label: string;
  load: () => Promise<{ default: React.ComponentType }>;
}) {
  return (
    <LazyModuleBoundary
      label={label}
      load={load}
      render={(Surface) => <Surface />}
    />
  );
}

function LazyCanvasSurface({
  tab,
  label,
  load,
  ...options
}: {
  tab: WorkbenchTab;
  label: string;
  load: () => Promise<{
    default: React.ComponentType<{ tab: WorkbenchTab } & CanvasSurfaceOptions>;
  }>;
} & CanvasSurfaceOptions) {
  return (
    <LazyModuleBoundary
      label={label}
      load={load}
      render={(Surface) => <Surface tab={tab} {...options} />}
    />
  );
}

function ChatCanvas({ tab }: { tab: WorkbenchTab }) {
  return (
    <LazyModuleBoundary<{ chatId: string }>
      label="Chat"
      load={loadChatSurface}
      render={(Surface) => <Surface chatId={tab.id} />}
    />
  );
}

function ExplorerToolSurface() {
  // Chosen once per mount, so Explorer never remounts (losing an open menu or
  // dialog) when its module arrives while the fallback is showing.
  const [loaded] = useState(() => explorerModule);
  return loaded ? (
    <loaded.default />
  ) : (
    <LazyToolSurface label="Explorer" load={loadExplorerSurface} />
  );
}

let registered = false;

export function registerWorkbenchSurfaces(): void {
  if (registered) return;
  registerCanvasSurface("chat", ChatCanvas);
  registerCanvasSurface("diff", ({ tab, readOnly, hostHeader }) => (
    <LazyCanvasSurface
      tab={tab}
      readOnly={readOnly}
      hostHeader={hostHeader}
      label="Diff"
      load={loadDiffSurface}
    />
  ));
  registerCanvasSurface("file", ({ tab, readOnly, hostHeader }) => (
    <LazyCanvasSurface
      tab={tab}
      readOnly={readOnly}
      hostHeader={hostHeader}
      label="File"
      load={loadFileSurface}
    />
  ));
  registerCanvasSurface("browser", ({ tab }) => (
    <LazyCanvasSurface tab={tab} label="Browser" load={loadBrowserSurface} />
  ));
  void loadExplorerSurface().catch(() => undefined);
  registerToolSurface("explorer", ExplorerToolSurface);
  registerToolSurface("search", () => (
    <LazyToolSurface label="Search" load={loadSearchSurface} />
  ));
  registerToolSurface("sourceControl", () => (
    <LazyToolSurface label="Source Control" load={loadSourceControlView} />
  ));
  registerToolSurface("preview", () => (
    <LazyToolSurface label="Preview" load={loadPreviewSurface} />
  ));
  registerToolSurface("outline", () => (
    <LazyToolSurface label="Outline" load={loadOutlineSurface} />
  ));
  registered = true;
}
