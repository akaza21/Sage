import { Check, MessageSquare, RotateCcw, Trash2 } from "../../ui/leanIcons";
import type { ArtifactAnnotation } from "./types";

interface ArtifactAnnotationPanelProps {
  annotations: readonly ArtifactAnnotation[];
  attachedAnnotationIds: ReadonlySet<string>;
  activeAnnotationId: string | null;
  busyAnnotationId: string | null;
  onSelectAnnotation: (annotation: ArtifactAnnotation) => void;
  onToggleAttach: (annotation: ArtifactAnnotation) => void;
  onResolveAnnotation: (annotationId: string, resolved: boolean) => void;
  onDeleteAnnotation: (annotationId: string) => void;
  onSubmitReview: () => void;
}

export function ArtifactAnnotationPanel({
  annotations,
  attachedAnnotationIds,
  activeAnnotationId,
  busyAnnotationId,
  onSelectAnnotation,
  onToggleAttach,
  onResolveAnnotation,
  onDeleteAnnotation,
  onSubmitReview,
}: ArtifactAnnotationPanelProps) {
  if (annotations.length === 0) {
    return null;
  }

  const unresolved = annotations.filter((item) => !item.resolved);
  const resolved = annotations.filter((item) => item.resolved);

  return (
    <aside
      className="artifact-annotations"
      aria-label="Artifact review annotations"
    >
      <div className="artifact-annotations__header">
        <span className="artifact-annotations__title">
          <MessageSquare size={14} aria-hidden="true" />
          Review comments ({unresolved.length} open
          {resolved.length > 0 ? `, ${resolved.length} resolved` : ""})
        </span>
        {unresolved.length > 0 ? (
          <button
            type="button"
            className="artifact-surface__btn artifact-surface__btn--primary"
            onClick={onSubmitReview}
          >
            Submit Review ({unresolved.length})
          </button>
        ) : null}
      </div>

      <ul className="artifact-annotations__list">
        {annotations.map((item) => {
          const attached = attachedAnnotationIds.has(item.id);
          const selected = activeAnnotationId === item.id;
          const busy = busyAnnotationId === item.id;
          return (
            <li
              key={item.id}
              className={`artifact-annotation-card${
                item.resolved ? " artifact-annotation-card--resolved" : ""
              }${selected ? " artifact-annotation-card--active" : ""}`}
            >
              <button
                type="button"
                className="artifact-annotation-card__jump"
                onClick={() => onSelectAnnotation(item)}
                title="Jump to quoted section"
              >
                <span className="artifact-annotation-card__meta">
                  <span>v{item.version}</span>
                  <span>{item.resolved ? "Resolved" : "Open"}</span>
                  {attached ? <span>In draft</span> : null}
                </span>
                <blockquote className="artifact-annotation-card__quote">
                  {item.quote}
                </blockquote>
              </button>
              <p className="artifact-annotation-card__comment">
                {item.comment}
              </p>
              <div className="artifact-annotation-card__actions">
                {!item.resolved ? (
                  <button
                    type="button"
                    className="artifact-surface__btn"
                    onClick={() => onToggleAttach(item)}
                  >
                    {attached ? "Remove from draft" : "Attach to draft"}
                  </button>
                ) : null}
                <button
                  type="button"
                  className="artifact-surface__btn"
                  disabled={busy}
                  aria-label={
                    item.resolved ? "Reopen annotation" : "Resolve annotation"
                  }
                  onClick={() => onResolveAnnotation(item.id, !item.resolved)}
                >
                  {item.resolved ? (
                    <>
                      <RotateCcw size={12} aria-hidden="true" />
                      Reopen
                    </>
                  ) : (
                    <>
                      <Check size={12} aria-hidden="true" />
                      Resolve
                    </>
                  )}
                </button>
                <button
                  type="button"
                  className="artifact-surface__btn artifact-surface__btn--danger"
                  disabled={busy}
                  aria-label="Delete annotation"
                  onClick={() => onDeleteAnnotation(item.id)}
                >
                  <Trash2 size={12} aria-hidden="true" />
                  Delete
                </button>
              </div>
            </li>
          );
        })}
      </ul>
    </aside>
  );
}
