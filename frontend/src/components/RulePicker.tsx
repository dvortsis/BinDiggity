import { useState } from "react";
import type { ApiClient } from "../api";
import { buildDefaultQueryAst, type FileRowDto, type SetRowDto } from "../contracts";
import { contentTypes } from "./BrowseQueryControls";
import { fileName, useOperation } from "./FileDetails";
import { formatBytes, plural, senderName } from "./format";
import { humanizeKey } from "./ThemesSettings";
import { off } from "./tip";
import { useResource } from "./WorkspacePanels";
import { validTargetId } from "./WorkflowViews";

export type PickKind = "logical_file" | "real_set";
interface Found { id: string; name: string; about: string }
const MOST = 8;

const describeFile = (file: FileRowDto): Found => ({ id: file.file_id, name: fileName(file),
  about: [file.normalized_sender && senderName(file.normalized_sender), file.known_bytes != null && formatBytes(Number(file.known_bytes))].filter(Boolean).join(" · ") });
const describeSet = (set: SetRowDto): Found => ({ id: set.set_id, name: set.title ?? "Set " + set.set_id, // Titles come from the subjects of the posts, so several sets can share one.
  about: `Set ${set.set_id} · ${plural(set.total_authorized_count, "file")}` });

async function lookUp(client: ApiClient, kind: PickKind, phrase: string): Promise<Found[]> {
  const files = kind === "logical_file";
  const [byId, ...pages] = await Promise.all([files && validTargetId(phrase) ? client.getFile(phrase).catch(() => null) : null,
    ...contentTypes.map(type => client.queryCatalog({ ast: { ...buildDefaultQueryAst(type), projection: files ? "files" : "sets", page_size: MOST }, search_phrase: phrase }))]);
  const found = [...(byId ? [describeFile(byId)] : []), ...pages.flatMap(page => page.items.flatMap(item =>
    files ? "file_id" in item ? [describeFile(item as FileRowDto)] : [] : "set_id" in item && !("file_id" in item) ? [describeSet(item as SetRowDto)] : []))];
  return found.filter((one, i) => found.findIndex(other => other.id === one.id) === i).slice(0, MOST);
}

/** Finds one file by its name, or one set by its files, so that nobody has to know its number. The number of a file is looked up too. */
export function RulePicker({ client, kind, onPick }: { client: ApiClient; kind: PickKind; onPick: (id: string, name: string) => void }) {
  const [text, setText] = useState("");
  const [found, setFound] = useState<Found[] | null>(null);
  const op = useOperation();
  const sets = kind === "real_set", phrase = text.trim();
  const find = () => op.run(async () => setFound(await lookUp(client, kind, phrase)));
  return <div className="file-picker"><div className="field-row"><label>{sets ? "A word from its subject or file names" : "File name"}<input type="search" value={text} disabled={op.busy}
    onChange={e => { setText(e.target.value); setFound(null); }}
    onKeyDown={e => { if (e.key === "Enter") { e.preventDefault(); if (phrase) void find(); } }} /></label>
    <button type="button" disabled={op.busy || !phrase} {...off(!phrase && (sets ? "Enter a word first" : "Enter a part of the name first"))} onClick={find}>Find</button></div>
    {op.error && <p role="alert">{op.error}</p>}
    <div role="status">{found?.length === 0 && <p className="muted">{sets ? "No set in your groups has this word in its files." : "No file in your groups has this name."}</p>}</div>
    {!!found?.length && <ul className="pick-list" aria-label={`${sets ? "Sets" : "Files"} found`}>{found.map(({ id, name, about }) => <li key={id}>
      <button type="button" className="quiet-btn" onClick={() => onPick(id, name)}><span>{name}</span><small>{about}</small></button></li>)}</ul>}
  </div>;
}

export function numericId(id: number | string) { return Number.isSafeInteger(Number(id)) ? String(id) : "with an unsupported ID"; }

/** The name of what a rule or exception points at. Only files have a name to look up. */
export function TargetName({ client, kind, id, known: name, lookup = true }: { client: ApiClient; kind: string; id: number | string | null; known?: string;
  /** Off for blocked and hidden files, which the server does not describe. */ lookup?: boolean }) {
  const known = id !== null && Number.isSafeInteger(Number(id));
  const file = useResource(() => client.getFile(String(id)), kind === "logical_file" && known && !name && lookup);
  const label = { logical_file: "file", real_set: "the files of set", membership: "set entry", source_observation: "post" }[kind] ?? humanizeKey(kind);
  return <>{name ? name : file.data ? fileName(file.data) : `${label} ${id === null ? "" : numericId(id)}`.trim()}</>;
}
