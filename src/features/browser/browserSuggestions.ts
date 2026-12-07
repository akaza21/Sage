import { useWorkbenchStore } from "../../app/store";
import { invokeNative } from "../../ports/nativeInvoke";
import { browserStatus } from "../../ports/nativeBrowserPort";
import {
  browserSuggestedSites,
  type BrowserHistoryHighlights,
} from "../../ports/nativeBrowserHistoryPort";
import type { BrowserNavigation } from "../../ports/nativeBrowserPort";
import { browserFaviconDataUrl } from "../../ui/browserFavicon";

async function openTabStatuses(): Promise<
  PromiseSettledResult<BrowserNavigation>[]
> {
  const openTabs = useWorkbenchStore
    .getState()
    .tabs.filter((item) => item.kind === "browser" && item.status !== "closed")
    .slice(0, 8);
  return Promise.allSettled(openTabs.map((item) => browserStatus(item.id)));
}

function faviconForUrl(
  url: string,
  statuses: readonly PromiseSettledResult<BrowserNavigation>[],
): { title: string | null; favicon: string | null } {
  const match = statuses.find(
    (result) =>
      result.status === "fulfilled" &&
      !result.value.loading &&
      !result.value.error &&
      result.value.url === url,
  );
  if (match?.status !== "fulfilled") return { title: null, favicon: null };
  return {
    title: match.value.title ?? null,
    favicon: browserFaviconDataUrl(match.value.favicon),
  };
}

export function suggestedSitesWithTitles(
  sites: readonly string[],
  statuses: readonly PromiseSettledResult<BrowserNavigation>[],
): { url: string; title?: string | null; favicon?: string | null }[] {
  return sites.slice(0, 4).map((url) => {
    const live = faviconForUrl(url, statuses);
    return {
      url,
      title: live.title,
      favicon: live.favicon,
    };
  });
}

export type BrowserSuggestedSites = ReturnType<typeof suggestedSitesWithTitles>;

export interface BrowserNewTabHistory {
  frequent: {
    url: string;
    title: string | null;
    favicon: string | null;
    visitCount: number;
    lastVisitedAt: number;
  }[];
  recent: {
    id: number;
    url: string;
    title: string | null;
    favicon: string | null;
    visitedAt: number;
  }[];
}

export async function browserNewTabData(): Promise<
  [BrowserSuggestedSites, BrowserNewTabHistory]
> {
  const [sites, highlights, statuses] = await Promise.all([
    browserSuggestedSites().catch(() => [] as string[]),
    Promise.resolve()
      .then(() =>
        invokeNative<BrowserHistoryHighlights>("browser_history_highlights", {
          query: { frequentLimit: 8, recentLimit: 8 },
        }),
      )
      .catch(() => null),
    openTabStatuses(),
  ]);
  const withLive = <T extends { url: string; title?: string | null }>(
    item: T,
  ) => {
    const live = faviconForUrl(item.url, statuses);
    return {
      ...item,
      title: item.title?.trim() || live.title,
      favicon: live.favicon,
    };
  };
  return [
    suggestedSitesWithTitles(sites, statuses),
    highlights
      ? {
          frequent: highlights.frequent.slice(0, 8).map(withLive),
          recent: highlights.recent.slice(0, 8).map(withLive),
        }
      : { frequent: [], recent: [] },
  ];
}
