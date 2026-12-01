import { lazy, Suspense } from "react";
import type { FieldDictationMicProps } from "./FieldDictationMic";

const FieldDictationMic = lazy(() => import("./FieldDictationMic"));

export function LazyFieldMic(props: FieldDictationMicProps) {
  if (props.suspended) return null;
  return (
    <Suspense fallback={null}>
      <FieldDictationMic {...props} />
    </Suspense>
  );
}
