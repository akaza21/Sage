import { type TurnProjection } from "../../domain/acp";
import "./turn-navigator.css";
import { turnAnswerPreview } from "./turnNavigatorModel";

export function TurnPreviewCard({
  id,
  turn,
  title,
  top,
}: {
  id: string;
  turn: TurnProjection;
  title: string;
  top: number;
}) {
  const answer = turnAnswerPreview(turn);
  return (
    <div
      id={id}
      role="tooltip"
      className="turn-navigator__preview"
      style={{ top }}
    >
      <strong>{title}</strong>
      {answer ? <p>{answer}</p> : null}
    </div>
  );
}
