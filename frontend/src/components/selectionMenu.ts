import type { ApiClient } from "../api";
import type { DecimalId } from "../contracts";
import type { MenuEntries } from "./contextMenu";
import { plural } from "./format";
import { BanIcon, CloseIcon, DownloadIcon, EyeOffIcon, LayersIcon, SearchIcon, TrashIcon } from "./Icons";
import type { UndoNotice } from "./UndoToast";

/** Each file gets a rule of its own, which takes the server a moment. */
const MAX_SINGLE_RULES = 200;

export interface SelectionMenuProps {
  client: ApiClient;
  /** The number of files and sets that are selected. */
  count: number;
  /** The selected files, when no sets are among them. */
  fileIds: readonly DecimalId[] | null;
  /** While the list or an action is loading. */
  disabled: boolean;
  onDownload: () => void;
  onPreset?: () => void;
  onCollect?: () => void;
  /** Looks into the files to find out what they are. */
  onIdentify?: () => void;
  onExportNzb: () => void;
  onExportCsv?: () => void;
  onDeleteCopies: () => void;
  onClear: () => void;
  onUndoNotice?: (notice: UndoNotice) => void;
  onRefresh: () => void;
}

/** What can be done with several files or sets at once. Add an entry here to have it in the menu of a selection. */
export function selectionEntries({ client, count, fileIds, disabled, ...on }: SelectionMenuProps): MenuEntries {
  const some = fileIds && fileIds.length <= MAX_SINGLE_RULES ? fileIds : null;
  const what = fileIds ? plural(count, "file") : plural(count, "item");
  return [
    { label: `Download ${what}…`, icon: DownloadIcon, disabled, run: on.onDownload },
    on.onPreset && { label: "Download with a preset…", disabled, run: on.onPreset },
    { label: "Export as NZB", disabled, run: on.onExportNzb },
    on.onIdentify && { label: "Find out what these are", icon: SearchIcon, disabled, run: on.onIdentify },
    on.onExportCsv && { label: "Export the list as CSV", disabled, run: on.onExportCsv },
    "separator",
    on.onCollect && { label: "Put together in a set…", icon: LayersIcon, disabled, run: on.onCollect },
    "separator",
    some && { label: `Hide ${what}`, icon: EyeOffIcon, disabled, run: async () => {
      for (const id of some) await client.hideFile(id);
      on.onUndoNotice?.({ message: "Hidden " + what, onUndo: async () => { for (const id of some) await client.unhideFile(id); on.onRefresh(); } });
      on.onClear(); on.onRefresh();
    } },
    some && { label: `Block ${what}`, icon: BanIcon, disabled, confirm: { title: `Block ${what}?`, danger: true, action: "Block",
      text: "They leave every list and cannot be downloaded until you turn off their rules in Rules.",
      run: async () => { for (const id of some) await client.blockFile(id); on.onClear(); on.onRefresh(); } } },
    "separator",
    { label: "Delete downloaded copies…", icon: TrashIcon, danger: true, disabled, run: on.onDeleteCopies },
    "separator",
    { label: "Deselect all", icon: CloseIcon, hint: "Esc", run: on.onClear },
  ];
}
