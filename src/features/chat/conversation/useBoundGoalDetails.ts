import type { ComponentType, Dispatch, ReactNode, SetStateAction } from "react";
import type { HarnessDefinition } from "../../../domain/harness";
import type { NoticeProps } from "../../../ui/Notice";
import { useCallback, useState } from "react";

export interface GoalControls {
  onOpenGoal?: () => void;
  onClearGoal?: () => void;
  goalUnobserved?: boolean;
}

export type BoundGoalDetails = ReturnType<typeof useBoundGoalDetails>;

export function useBoundGoalDetails(enabled: boolean) {
  const [controls, setControls] = useState<GoalControls>();
  const onReady = useCallback((actions: GoalControls) => {
    setControls(actions);
    return () => setControls(undefined);
  }, []);
  return {
    onReady,
    actions: enabled ? controls : undefined,
  };
}

export interface HarnessNoticePresentationProps {
  harness: HarnessDefinition | null | undefined;
  binding?: NoticeProps;
  /** Only the current compatibility fact and release, never a history. */
  builds?: readonly NoticeProps[];
  discovery?: NoticeProps;
  actions?: ReactNode;
}

export type HarnessNoticePresentation =
  ComponentType<HarnessNoticePresentationProps>;

/** One compatibility and one release identity, never a history. */
type DismissalIdentities = {
  build?: string;
  release?: string;
};

export type HarnessNoticeDismissal = [
  DismissalIdentities,
  Dispatch<SetStateAction<DismissalIdentities>>,
];
