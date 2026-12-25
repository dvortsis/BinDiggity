import { useEffect, useId, useState } from "react";
import { errorText, type ApiClient } from "../api";
import { buildDefaultQueryAst, type ContentType, type DecimalId, type SetRowDto } from "../contracts";
import { useOperation } from "./FileDetails";
import { plural } from "./format";
import { Modal } from "./interaction";

/** Sets made here get this tag, so that they are found again among those that the app found. */
export const MY_SETS = "My sets";
/** The most sets that are offered to add to. */
const OFFERED = 200;

export interface FilesForSet {
  /** Read when the set is made, because a group can have thousands of files. */
  files: () => Promise<DecimalId[]>;
  /** Null when only the server knows. */
  count: number | null;
  title?: string;
  contentType?: ContentType;
}

/** A name for a set from the subject pattern of its files. "tower#.jpg" stands for tower1.jpg, tower2.jpg and so on, and gives "tower". */
export function suggestedName(pattern: string | null | undefined): string {
  return (pattern ?? "").replace(/(\.part#)?\.(?=[a-z\d#]*[a-z])[a-z\d#]{1,5}$/i, "").replace(/[\s_.-]*#+[\s_.-]*/g, " ")
    .replace(/\(\s*\)|\[\s*\]/g, "").replace(/[\s_]+/g, " ").replace(/^[\s\-–,.:]+|[\s\-–,.:(\[]+$/g, "");
}

/** The sets that the user made, newest first. */
export async function listMySets(client: ApiClient, contentType: ContentType): Promise<SetRowDto[]> {
  const groups = (await client.listGroups()).groups.map(group => group.group_id);
  const { items } = await client.queryCatalog({ ast: { ...buildDefaultQueryAst(contentType), projection: "sets", include_singletons_in_sets: false,
    scope: { scope: "virtual_groups", value: groups }, set_gate: { node: "set_tag_eq", value: MY_SETS }, page_size: OFFERED } });
  return items.filter((row): row is SetRowDto => "set_id" in row);
}

/** Puts files into a new set, or into one that the user made before. */
export function SetDialog({ client, files, contentType, onClose, onDone }: {
  client: ApiClient; files: FilesForSet; contentType: ContentType; onClose: () => void;
  /** `undo` is given for a new set. */
  onDone: (id: DecimalId, message: string, undo?: () => Promise<unknown>) => void;
}) {
  const [title, setTitle] = useState(files.title ?? "");
  const [target, setTarget] = useState("");
  const [sets, setSets] = useState<SetRowDto[]>([]);
  const [listError, setListError] = useState("");
  const op = useOperation();
  const help = useId();
  useEffect(() => {
    let current = true;
    listMySets(client, contentType).then(found => { if (current) setSets(found); },
      err => { if (current) setListError(errorText(err, "Could not load your sets.")); });
    return () => { current = false; };
  }, [client, contentType]);
  const what = files.count === null ? "the selected files" : plural(files.count, "file");
  const existing = sets.find(set => set.set_id === target);
  function submit() {
    void op.run(async () => {
      const ids = await files.files();
      if (!ids.length) throw new Error("There are no files to put in a set.");
      if (existing) {
        const { added } = await client.addSetMembers(existing.set_id, ids);
        onDone(existing.set_id, added ? `Added ${plural(added, "file")} to ${existing.title ?? "the set"}.` : `All of these files are in ${existing.title ?? "the set"} already.`);
      } else {
        const { set_id } = await client.createSet(ids, title.trim(), MY_SETS);
        onDone(set_id, `Made a set of ${plural(ids.length, "file")}.`, () => client.dissolveSet(set_id));
      }
      onClose();
    });
  }
  return <Modal className="app-dialog" aria-label="Put files in a set" onDismiss={() => { if (!op.busy) onClose(); }}>
    <form className="set-dialog" onSubmit={e => { e.preventDefault(); submit(); }}>
      <h2>Put {what} in a set</h2>
      {sets.length > 0 && <label>Set <select disabled={op.busy} value={target} onChange={e => setTarget(e.target.value)}>
        <option value="">A new set</option>
        {sets.map(set => <option key={set.set_id} value={set.set_id}>{set.title ?? "Set " + set.set_id} ({plural(set.eligible_count, "file")})</option>)}</select></label>}
      {!existing && <label>Name <input autoFocus disabled={op.busy} value={title} aria-describedby={help} onChange={e => setTitle(e.target.value)} placeholder="Optional" /></label>}
      <p className="muted" id={help}>You can step through the files of a set in the preview pane. New posts and a rebuild of the sets never change it.</p>
      {listError && <p className="muted">{listError} You can still make a new one.</p>}
      {op.error && <p role="alert">{op.error}</p>}
      <div className="dialog-actions"><button type="button" disabled={op.busy} onClick={onClose}>Cancel</button>
        <button type="submit" className="primary-btn" disabled={op.busy}>{existing ? "Add to the set" : "Make the set"}</button></div>
    </form>
  </Modal>;
}
