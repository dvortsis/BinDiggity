import type { ContentType } from "../contracts";

/** The size of the pictures in the rows of the list view, as in `[data-thumbnails]` in workspace.css. */
export const LIST_THUMBNAILS = [
  { id: "none", label: "None", width: 0 },
  { id: "small", label: "Small", width: 56 },
  { id: "medium", label: "Medium", width: 104 },
  { id: "large", label: "Large", width: 184 },
] as const;
export type ListThumbnails = typeof LIST_THUMBNAILS[number]["id"];

export const isListThumbnails = (value: unknown): value is ListThumbnails => LIST_THUMBNAILS.some(({ id }) => id === value);
/** Archives, NZB files and unknown files have no picture, so their rows stay as low as they are. */
export const hasPictures = (type: ContentType) => type === "photos" || type === "videos";

export function ListThumbnailChoice({ value, onChange }: { value: ListThumbnails; onChange: (value: ListThumbnails) => void }) {
  return <div className="list-thumbnail-choice"><span aria-hidden="true">Thumbnails</span>
    <div className="segmented-control" role="group" aria-label="Thumbnails in the list">{LIST_THUMBNAILS.map(({ id, label }) =>
      <button type="button" key={id} aria-pressed={id === value} onClick={() => onChange(id)}>{label}</button>)}</div></div>;
}
