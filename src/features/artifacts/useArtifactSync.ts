import { useEffect } from "react";

export function useArtifactSync(
  projectId: string | null | undefined,
  chatId: string | null | undefined,
): void {
  useEffect(() => {
    if (!projectId || !chatId) return;
    let disposed = false;
    let release = () => {};
    void import("./artifactSync").then(
      ({ retainArtifactEventSync, syncArtifactsForChat }) => {
        if (disposed) return;
        release = retainArtifactEventSync();
        void syncArtifactsForChat(projectId, chatId);
      },
    );
    return () => {
      disposed = true;
      release();
    };
  }, [projectId, chatId]);
}
