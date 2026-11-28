import { useState } from "react";

/**
 * A model or effort picked while a turn runs, where the harness takes one
 * (`modelChangeDuringTurn`). The host holds the pick and applies it when the
 * running turn ends; until then the pill keeps the old model and notes that
 * the pick is waiting. Disposable UI state: cleared when the turn ends.
 */
export function useMidTurnModelPick(turnBusy: boolean, capable: boolean) {
  const [waiting, setWaiting] = useState(false);
  if (waiting && !turnBusy) setWaiting(false);
  const unlocked = turnBusy && capable;
  return {
    unlocked,
    waiting: waiting && turnBusy,
    /** Wraps a config change so a pick made mid-turn is noted as waiting. */
    track:
      <Args extends unknown[]>(change: (...args: Args) => Promise<unknown>) =>
      (...args: Args) => {
        if (unlocked) setWaiting(true);
        return change(...args);
      },
  };
}
