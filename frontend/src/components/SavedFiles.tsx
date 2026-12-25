import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import type { ApiClient } from "../api";
import type { DecimalId, DownloadLocationDto, SavedCopyDto } from "../contracts";
import type { MenuAction, MenuEntries } from "./contextMenu";
import { useOperation } from "./FileDetails";
import { DownloadIcon, ExternalIcon, FolderIcon } from "./Icons";

const Location = createContext<DownloadLocationDto | null>(null);
/** Where downloads are, and whether this application can open them. Null until that is known. */
export const useDownloadLocation = () => useContext(Location);

export function DownloadLocationProvider({ client, enabled, children }: { client: ApiClient; enabled: boolean; children: ReactNode }) {
  const [location, setLocation] = useState<DownloadLocationDto | null>(null);
  useEffect(() => {
    if (!enabled || typeof client.getDownloadLocation !== "function") return;
    let current = true;
    client.getDownloadLocation().then(found => { if (current) setLocation(found); }).catch(() => { /* Downloads work without it. */ });
    return () => { current = false; };
  }, [client, enabled]);
  return <Location.Provider value={location}>{children}</Location.Provider>;
}

const OPEN_HINT = "Open it with the program that Windows uses for this type";
const FOLDER_HINT = "Show the file in its folder on this computer";
const SAVE_HINT = "Save this file with your browser";
/** Why a file has no Open button. */
export const NOT_OPENED = "This type of file is not opened from here, because it could run something. Show it in its folder instead.";

function saveCopy(client: ApiClient, id: DecimalId) {
  const link = document.createElement("a");
  link.href = client.savedFileUrl(id);
  // The server names the file.
  link.download = "";
  link.click();
}

/** What can be done with a file on the disk: open it where the application runs on this computer, or else save it with the browser. */
export function SavedFileActions({ client, copy, name }: { client: ApiClient; copy: SavedCopyDto; name: string }) {
  const location = useDownloadLocation();
  const op = useOperation();
  if (!location) return null;
  const id = copy.local_copy_id;
  if (!location.opens_files) return <button type="button" title={SAVE_HINT} aria-label={`Save a copy of ${name}`} onClick={() => saveCopy(client, id)}><DownloadIcon size={16} />Save a copy</button>;
  return <>
    {copy.openable && <button type="button" title={OPEN_HINT} aria-label={`Open ${name}`} disabled={op.busy} onClick={() => op.run(async () => { await client.openSavedFile(id); })}><ExternalIcon size={16} />Open</button>}
    <button type="button" title={copy.openable ? FOLDER_HINT : NOT_OPENED} aria-label={`Show ${name} in its folder`} disabled={op.busy} onClick={() => op.run(async () => { await client.openSavedFile(id, true); })}><FolderIcon size={16} />Show in folder</button>
    {op.error && <p role="alert">{op.error}</p>}
  </>;
}

/** The same for a right-click menu. */
export function savedFileEntries(client: ApiClient, location: DownloadLocationDto | null, copy: SavedCopyDto | null | undefined): MenuEntries {
  if (!location || !copy) return [];
  const id = copy.local_copy_id;
  if (!location.opens_files) return [{ label: "Save a copy", icon: DownloadIcon, run: () => saveCopy(client, id) }];
  return [
    copy.openable && { label: "Open the downloaded file", icon: ExternalIcon, run: () => client.openSavedFile(id) } satisfies MenuAction,
    { label: "Show in folder", icon: FolderIcon, run: () => client.openSavedFile(id, true) },
  ];
}

/** Opens the folder that holds all downloads. Its path stands for it where nothing can open it. */
export function DownloadsFolder({ client }: { client: ApiClient }) {
  const location = useDownloadLocation();
  const op = useOperation();
  if (!location) return null;
  return <div className="row-inline downloads-folder"><p className="panel-lead">Saved in <code>{location.folder}</code></p>
    {location.opens_files && <button type="button" disabled={op.busy} onClick={() => op.run(async () => { await client.showDownloadsFolder(); })}><FolderIcon size={16} />Open folder</button>}
    {op.error && <p role="alert">{op.error}</p>}</div>;
}

/** How often a waiting download is looked at. */
const QUEUED_MS = 2000;
/** Moving through a list passes many files. */
const SETTLE_MS = 150;

/** The copy of a file in the downloads folder. A waiting or running download is followed until it ends. Another `version` looks again. */
export function useSavedCopy(client: ApiClient, id: DecimalId, version: unknown): SavedCopyDto | null {
  const location = useDownloadLocation();
  const [found, setFound] = useState<{ id: DecimalId; copy: SavedCopyDto | null } | null>(null);
  const known = location !== null;
  useEffect(() => {
    if (!known || typeof client.getFileStatuses !== "function") return;
    let current = true, timer = 0;
    const look = async () => {
      try {
        const { files } = await client.getFileStatuses([id]);
        if (!current) return;
        setFound({ id, copy: files[0]?.saved ?? null });
        if (files[0]?.queued) timer = window.setTimeout(look, QUEUED_MS);
      } catch { /* The buttons stay away. */ }
    };
    timer = window.setTimeout(look, SETTLE_MS);
    return () => { current = false; window.clearTimeout(timer); };
  }, [client, id, version, known]);
  return found?.id === id ? found.copy : null;
}
