import type {
  NotificationChat,
  NotificationPort,
} from "../ports/nativeNotificationPort";

type VisibilitySource = Pick<
  Document,
  "visibilityState" | "addEventListener" | "removeEventListener"
>;

export function createNotificationVisibilityCoordinator(
  port: NotificationPort,
  source: VisibilitySource = document,
) {
  const sources = new Map<unknown, readonly string[] | null>();
  let generation = -1;
  let revision = 0;
  let lastKey: string | null | undefined;

  const sync = () => {
    if (generation >= 0) {
      const visible = [...sources.values()].filter(
        (list): list is readonly string[] => list !== null,
      );
      const documentVisible =
        visible.length > 0 && source.visibilityState === "visible";
      const chatIds = documentVisible
        ? [...new Set(visible.flat().filter(Boolean))].slice(0, 2)
        : [];
      const key = documentVisible ? chatIds.join("\0") : null;
      if (lastKey !== key) {
        lastKey = key;
        void port
          .reportVisibility({
            generation,
            revision: ++revision,
            documentVisible,
            chatIds,
          })
          .catch(() => {});
      }
    }
    if (!sources.size && generation !== -2) {
      source.removeEventListener("visibilitychange", sync);
      generation = -1;
      lastKey = undefined;
      revision = 0;
    }
  };

  return (key: unknown, chatIds?: readonly string[] | null) => {
    if (chatIds === undefined) {
      if (!sources.delete(key)) return;
    } else {
      sources.set(key, chatIds);
      if (generation === -1) {
        source.addEventListener("visibilitychange", sync);
        generation = -2;
        void port.beginVisibility().then(
          (value) => {
            generation = value;
            sync();
          },
          () => {
            generation = -1;
            sync();
          },
        );
      }
    }
    sync();
  };
}

export function listenNotificationNavigation(
  port: NotificationPort,
  open: (chat: NotificationChat) => Promise<void>,
  onError: () => void,
) {
  let disposed = false;
  let running = false;
  let pending = true;
  let unlisten: (() => void) | undefined;
  const wake = () => {
    pending = true;
    if (disposed || running) return;
    running = true;
    void (async () => {
      try {
        while (!disposed && pending) {
          pending = false;
          const chat = await port.takeChat();
          if (chat && !disposed) await open(chat);
        }
      } catch {
        if (!disposed) onError();
      } finally {
        running = false;
      }
    })();
  };
  void port
    .listenOpen(wake)
    .then((stop) => {
      if (disposed) stop();
      else {
        unlisten = stop;
        wake();
      }
    })
    .catch(() => {
      if (!disposed) onError();
    });
  return {
    dispose() {
      disposed = true;
      unlisten?.();
    },
  };
}
