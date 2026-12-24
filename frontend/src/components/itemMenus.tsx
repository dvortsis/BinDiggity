import { createContext, useContext, useMemo, useRef, useState, type MouseEvent, type ReactNode } from "react";
import type { DecimalId, FileRowDto, MemberExpr, SetRowDto } from "../contracts";
import { titleCase } from "./BrowseQueryControls";
import type { FileClick, SetClick, ClickActions } from "./clickActions";
import { ask, openMenu, type MenuAction, type MenuEntries } from "./contextMenu";
import { copyText } from "./editMenu";
import { downloadStatus, fileName, type FileActionHandlers } from "./FileDetails";
import { formatDay, plural, senderName } from "./format";
import { BanIcon, BookmarkIcon, CheckCircleIcon, CloseIcon, DownloadIcon, ExternalIcon, EyeOffIcon, FileIcon, FilterIcon, FolderIcon,
  PanelRightIcon, PreviewIcon, ShieldIcon, TrashIcon } from "./Icons";
import { exportWarnings, saveNzb } from "./NzbExchange";
import { PresetDownloadDialog } from "./PresetDownloads";
import { normalizePredicateText } from "./queryValidation";

/** Something that a file has in common with others, and that a search or a rule can look for. */
export interface Fact { kind: "sender" | "subject" | "extension" | "day"; label: string; /** To follow "Everything ". */ phrase: string; expr: MemberExpr; copy?: string }

/** Shorter words are part of too many subjects. */
const SHORTEST_SUBJECT = 4;
type Described = Pick<FileRowDto, "normalized_sender" | "normalized_subject" | "subject_pattern" | "extension" | "post_date_utc">;

export function senderFact(sender: string | null | undefined): Fact | null {
  return sender ? { kind: "sender", label: `Sender “${short(senderName(sender))}”`, phrase: `from “${senderName(sender)}”`, copy: sender,
    expr: { node: "leaf", value: { op: "eq", field: "sender", value: sender } } } : null;
}
/** The title that the files of one post share. It is only offered where it stands in the subject as it is, because that is what is looked for. */
export function subjectFact(file: Described): Fact | null {
  const title = file.subject_pattern?.trim();
  if (!title || title.length < SHORTEST_SUBJECT || !file.normalized_subject?.includes(title)) return null;
  return { kind: "subject", label: `Subject “${short(title)}”`, phrase: `with “${title}” in the subject`, copy: title,
    expr: { node: "leaf", value: { op: "contains", field: "subject", value: title } } };
}
export function factsOf(file: Described): Fact[] {
  const extension = file.extension && normalizePredicateText("extension", file.extension.replace(/^\./, ""));
  const start = file.post_date_utc === null ? null : Math.floor(new Date(file.post_date_utc * 1000).setHours(0, 0, 0, 0) / 1000);
  const end = start === null ? 0 : Math.floor(new Date((start + 36 * 3600) * 1000).setHours(0, 0, 0, 0) / 1000) - 1;
  return [senderFact(file.normalized_sender), subjectFact(file),
    extension ? { kind: "extension", label: `File type .${extension}`, phrase: `that is a .${extension} file`,
      expr: { node: "leaf", value: { op: "eq", field: "extension", value: extension } } } satisfies Fact : null,
    start !== null ? { kind: "day", label: `Posted on ${formatDay(start)}`, phrase: `posted on ${formatDay(start)}`, expr: { node: "and", value: [
      { node: "leaf", value: { op: "gte_i64", field: "post_date_utc", value: start } },
      { node: "leaf", value: { op: "lte_i64", field: "post_date_utc", value: end } }] } } satisfies Fact : null].filter(fact => fact !== null);
}
function short(text: string) { return text.length > 40 ? text.slice(0, 39).trimEnd() + "…" : text; }

const partsOf = (expr: MemberExpr | null) => expr?.node === "and" ? expr.value : expr ? [expr] : [];
/** Adds a condition to a filter. Another sender, type or day takes the place of the one before, because no file has both. */
export function withFilter(current: MemberExpr | null, added: MemberExpr): MemberExpr {
  const parts = partsOf(added);
  const replaced = (old: MemberExpr) => parts.some(part => JSON.stringify(old) === JSON.stringify(part) || (old.node === "leaf" && part.node === "leaf" &&
    old.value.op === part.value.op && old.value.field === part.value.field && old.value.op !== "contains"));
  const value = [...partsOf(current).filter(old => !replaced(old)), ...parts];
  return value.length === 1 ? value[0] : { node: "and", value };
}

/** What the menus need from the page around them. */
export interface MenuServices extends FileActionHandlers {
  clicks?: ClickActions;
  onOpenFile?: (how: FileClick, file: FileRowDto, sequence?: readonly FileRowDto[], setId?: DecimalId) => void;
  onOpenSet?: (how: SetClick, set: SetTarget) => void;
  /** Absent where there is no list to filter. */
  onFilter?: (expr: MemberExpr) => void;
}
export type SetTarget = Pick<SetRowDto, "set_id" | "content_type"> & { title?: string | null };
interface Selecting { selected: boolean; disabled?: boolean; toggle: () => void }
export interface FileMenuOptions {
  sequence?: readonly FileRowDto[];
  setId?: DecimalId;
  select?: Selecting;
  /** Entries of the place that opens the menu, such as the buttons of the viewer. */
  extra?: MenuEntries;
  /** In the viewer the file is open already. */
  opened?: boolean;
  onUnavailable?: (id: DecimalId) => void;
}

interface ItemMenus {
  file: (event: MouseEvent, file: FileRowDto, options?: FileMenuOptions) => void;
  set: (event: MouseEvent, set: SetTarget, options?: { lead?: FileRowDto; select?: Selecting; extra?: MenuEntries }) => void;
  /** For a heading or a row that stands for one value, such as a sender. */
  facts: (event: MouseEvent, facts: readonly (Fact | null)[], label: string) => void;
  filter?: (expr: MemberExpr) => void;
  openFile?: MenuServices["onOpenFile"];
}
const nothing = () => {};
const Menus = createContext<ItemMenus>({ file: nothing, set: nothing, facts: nothing });
/** The menus for files and sets. Outside the provider they do nothing, and the menu of the row is shown. */
export const useItemMenus = () => useContext(Menus);

export function ItemMenusProvider({ services, children }: { services: MenuServices; children: ReactNode }) {
  const latest = useRef(services);
  latest.current = services;
  const [presetFor, setPresetFor] = useState<FileRowDto | null>(null);
  const filters = !!services.onFilter, opens = !!services.onOpenFile;
  // The menus read the services when they open, so that rows need not be drawn again when a service changes.
  const menus = useMemo<ItemMenus>(() => ({
    file: (event, file, options = {}) => openMenu(event, () => fileEntries(latest.current, file, options, () => setPresetFor(file)), fileName(file)),
    set: (event, set, options = {}) => openMenu(event, () => setEntries(latest.current, set, options), set.title ?? "Set " + set.set_id),
    facts: (event, facts, label) => openMenu(event, () => {
      const known = facts.filter(fact => fact !== null);
      return [...filterEntries(latest.current, known), "separator", ...ruleEntries(latest.current, known), "separator", copyEntries(known)];
    }, label),
    filter: filters ? expr => latest.current.onFilter?.(expr) : undefined,
    openFile: opens ? (...args) => latest.current.onOpenFile?.(...args) : undefined,
  }), [filters, opens]);
  return <Menus.Provider value={menus}>{children}
    {presetFor && <PresetDownloadDialog client={services.client} fileIds={[presetFor.file_id]} onClose={() => setPresetFor(null)} onQueued={jobs => {
      services.onStatus(`Queued ${plural(jobs.length, "download")} for ${fileName(presetFor)}.`); services.onRefresh();
    }} />}
  </Menus.Provider>;
}

function filterEntries({ onFilter }: MenuServices, facts: readonly Fact[]): MenuEntries {
  if (!onFilter) return [];
  return [
    { label: "Show only", icon: FilterIcon, entries: facts.map(fact => ({ label: fact.label, run: () => onFilter(fact.expr) })) },
    { label: "Leave out", icon: CloseIcon, entries: facts.map(fact => ({ label: fact.label, run: () => onFilter({ node: "not", value: fact.expr }) })) },
  ];
}

/** Hides or blocks everything that a fact describes, now and in the future. */
async function applyRule({ client, onStatus, onUndoNotice, onRefresh }: MenuServices, action: "hide" | "block", fact: Fact) {
  const { rule_ids, affected_files } = await client.applyCategoryPolicy({ action, predicates: [fact.expr], mode: "per_category" });
  const done = `${action === "hide" ? "Hidden" : "Blocked"}: ${plural(affected_files, "file")} ${fact.phrase}`;
  onUndoNotice({ message: done, onUndo: async () => {
    // The HTTP client URL-encodes its argument. Preserve decimal IDs beyond JS integer precision.
    for (const id of rule_ids) await client.deletePolicy(id as unknown as number);
    onStatus("The rule was removed."); onRefresh();
  } });
  onRefresh();
}

/** Hide and Block, for the thing itself and for what it has in common with others. */
function ruleEntries(services: MenuServices, facts: readonly Fact[], own?: { hide: MenuAction; block: MenuAction }): MenuEntries {
  // A rule for one day would say nothing about what comes later.
  const lasting = facts.filter(fact => fact.kind !== "day");
  return [
    { label: "Hide", icon: EyeOffIcon, entries: [own?.hide, "separator", ...lasting.map(fact => ({ label: fact.label, run: () => applyRule(services, "hide", fact) }))] },
    { label: "Block", icon: BanIcon, entries: [own?.block, "separator", ...lasting.map((fact): MenuAction => ({ label: fact.label, confirm: {
      title: `Block everything ${fact.phrase}?`, danger: true, action: "Block",
      text: "These files leave every list and cannot be loaded or downloaded. This also goes for files that arrive later. You can turn the rule off in Rules.",
      run: () => applyRule(services, "block", fact) } }))] },
  ];
}

function copyEntries(facts: readonly Fact[], names: MenuEntries = []): { label: string; icon: typeof FileIcon; entries: MenuEntries } {
  return { label: "Copy", icon: FileIcon, entries: [...names, ...facts.map(fact => fact.copy !== undefined &&
    { label: titleCase(fact.kind), run: () => copyText(fact.copy!) })] };
}

async function exportNzb({ client, onStatus }: MenuServices, ids: DecimalId[], name: string, allowIncomplete = false): Promise<void> {
  const result = await client.exportNzb(ids, allowIncomplete);
  if (result.xml === null) {
    ask({ title: "Export an incomplete NZB?", text: exportWarnings(result.report).join(" ") || "Some parts are missing.", action: "Export anyway",
      run: () => exportNzb({ client, onStatus } as MenuServices, ids, name, true) });
    return;
  }
  saveNzb(result.xml, name);
  onStatus(`Exported ${plural(result.file_count, "file")} to NZB.${result.report?.includes_password ? " Includes the archive password." : ""}`);
}

function bookmark({ client, onStatus }: MenuServices, target_kind: "file" | "set", target_id: DecimalId, label: string): MenuAction {
  return { label: "Bookmark", icon: BookmarkIcon, run: async () => {
    // Saving a bookmark again would drop its note.
    const existing = (await client.listBookmarks()).bookmarks.some(b => b.target_kind === target_kind && b.target_id === target_id);
    if (!existing) await client.createBookmark({ target_kind, target_id, label });
    onStatus("Bookmarked " + label);
  } };
}
const selectEntry = (select: Selecting | undefined): MenuAction | undefined => select &&
  { label: select.selected ? "Clear the selection of this one" : "Select", icon: CheckCircleIcon, disabled: select.disabled, run: select.toggle };

/** Names the click that does the same, so that the menu teaches it. */
function clickHint<T>(how: T, click: T | undefined, double: T | undefined) {
  return click === how ? "Click" : double === how ? "Double-click" : undefined;
}

/** Everything that can be done with one file. */
export function fileEntries(services: MenuServices, file: FileRowDto, options: FileMenuOptions, onPreset: () => void): MenuEntries {
  const { client, clicks, onOpenFile, onStatus, onRefresh, onUndoNotice, onProtect } = services;
  const id = file.file_id, name = fileName(file);
  const facts = factsOf(file);
  const open = (how: FileClick, label: string, icon: MenuAction["icon"]): MenuAction => ({ label, icon, hint: clickHint(how, clicks?.file, clicks?.file_double),
    run: () => onOpenFile!(how, file, options.sequence, options.setId) });
  const removed = () => { (options.onUnavailable ?? services.onUnavailable)(id); onRefresh(); };
  return [
    ...(onOpenFile ? [
      open("pane", "Show in the preview pane", PanelRightIcon),
      !options.opened && open("viewer", "Open in the viewer", PreviewIcon),
      !options.opened && { label: "Open in", icon: ExternalIcon, entries: [open("corner", "A small player in the corner", undefined), open("window", "A separate window", undefined)] },
    ] : []),
    "separator", ...(options.extra ?? []), "separator",
    { label: "Download", icon: DownloadIcon, hint: clickHint("download", clicks?.file, clicks?.file_double), run: () => downloadFile(services, file) },
    typeof client.previewPreset === "function" && { label: "Download with a preset…", run: onPreset },
    { label: "Export as NZB", run: () => exportNzb(services, [id], name) },
    "separator",
    ...filterEntries(services, facts),
    ...ruleEntries(services, facts, {
      hide: { label: "This file", run: async () => {
        await client.hideFile(id);
        onUndoNotice({ message: "Hidden " + name, onUndo: async () => { await client.unhideFile(id); onStatus("Restored " + name); onRefresh(); } });
        removed();
      } },
      block: { label: "This file", confirm: { title: `Block ${name}?`, text: "It leaves every list and cannot be downloaded until you turn off its rule in Rules.", danger: true, action: "Block file",
        run: async () => { await client.blockFile(id); onStatus("Blocked " + name); removed(); } } },
    }),
    "separator",
    selectEntry(options.select),
    bookmark(services, "file", id, name),
    { label: "Protect…", icon: ShieldIcon, run: () => onProtect(file) },
    copyEntries(facts, [{ label: "File name", run: () => copyText(name) },
      file.normalized_subject ? { label: "Whole subject", run: async () => copyText((await client.getFile(id)).original_subject ?? file.normalized_subject!) } : null]),
    "separator",
    { label: "Remove from the catalog", icon: TrashIcon, danger: true, confirm: { title: `Remove ${name} from the catalog?`, text: "A downloaded copy stays on disk.", danger: true, action: "Remove",
      run: async () => { await client.purgeFileMetadata(id); onStatus("Removed from the catalog: " + name); removed(); } } },
  ];
}

export async function downloadFile({ client, onStatus }: Pick<MenuServices, "client" | "onStatus">, file: FileRowDto) {
  onStatus(downloadStatus(await client.enqueueDownload(file.file_id), `Queued ${fileName(file)}.`));
}

/** Everything that can be done with one set. `lead` is one of its files, as far as the list has read them. */
export function setEntries(services: MenuServices, set: SetTarget, { lead, select, extra = [] }: { lead?: FileRowDto; select?: Selecting; extra?: MenuEntries }): MenuEntries {
  const { client, clicks, onOpenSet, onStatus, onRefresh, onUndoNotice } = services;
  const id = set.set_id, name = set.title ?? "Set " + id;
  // The files of a set can have other types and days, so only what a post has in common is offered.
  const facts = lead ? [senderFact(lead.normalized_sender), subjectFact(lead)].filter(fact => fact !== null) : [];
  const open = (how: SetClick, label: string, icon: MenuAction["icon"]): MenuAction => ({ label, icon, hint: clickHint(how, clicks?.set, clicks?.set_double), run: () => onOpenSet!(how, set) });
  const files = async () => [...new Set((await client.listSetMembers(id, set.content_type)).members.map(member => member.file_id))];
  const rule = (axis: "hide" | "block") => async () => {
    const { rule: made } = await client.createPolicy({ axis, target_kind: "real_set", target_id: id, enabled: true });
    onUndoNotice({ message: `${axis === "hide" ? "Hidden" : "Blocked"} ${name}`, onUndo: async () => { await client.deletePolicy(made.rule_id); onRefresh(); } });
    onRefresh();
  };
  return [
    ...(onOpenSet ? [open("pane", "Show in the preview pane", PanelRightIcon), open("files", "Show its files", FolderIcon), open("viewer", "Open its files in the viewer", PreviewIcon)] : []),
    "separator", ...extra, "separator",
    { label: "Download the set", icon: DownloadIcon, run: async () => {
      const ids = await files();
      if (!ids.length) { onStatus("This set has no files to download."); return; }
      ask({ title: `Download ${plural(ids.length, "file")} from ${name}?`, text: "All files of the set are added to the queue.", action: "Download", run: async () => {
        const { manifest_id } = await client.createSelection("download_entire_set", ids);
        const receipt = await client.enqueueManifestDownload(manifest_id);
        onStatus(downloadStatus(receipt, `Queued ${plural(receipt.jobs.length, "download")} for ${name}.`)); onRefresh();
      } });
    } },
    { label: "Export as NZB", run: async () => exportNzb(services, await files(), name) },
    "separator",
    ...filterEntries(services, facts),
    ...ruleEntries(services, facts, { hide: { label: "This set", run: rule("hide") }, block: { label: "This set", confirm: { title: `Block ${name}?`,
      text: "Its files leave every list and cannot be downloaded until you turn off the rule in Rules.", danger: true, action: "Block set", run: rule("block") } } }),
    "separator",
    selectEntry(select),
    bookmark(services, "set", id, name),
    copyEntries(facts, [{ label: "Name", run: () => copyText(name) }]),
  ];
}
