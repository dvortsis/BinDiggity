import { useEffect, useId, useRef, useState } from "react";
import { errorText, type ApiClient } from "../api";
import type { ArchivePasswordDto, DecimalId, FilePasswordsDto } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { inventoryResponse } from "./WorkspacePanels";
import { off } from "./tip";

const COPIED_MS = 2000;

function sourceText(password: ArchivePasswordDto) {
  switch (password.source) {
    case "nzb": return "from the NZB";
    case "nzb_name": return "from the name of the NZB file";
    case "subject": return "from the subject, not checked";
    case "text_file": return `from ${password.source_name ?? "a text file"}, not checked`;
    case "user": return "added by you";
  }
}

/** The clipboard interface exists only on secure addresses. A server on the local network often has none. */
async function copyText(text: string, shown: HTMLElement) {
  if (navigator.clipboard) {
    try { await navigator.clipboard.writeText(text); return true; } catch { /* Refused. Try the selection. */ }
  }
  const selection = window.getSelection();
  selection?.selectAllChildren(shown);
  return document.execCommand?.("copy") ?? false;
}

function PasswordRow({ password, busy, onRemove }: { password: ArchivePasswordDto; busy: boolean; onRemove: () => Promise<void> }) {
  const value = useRef<HTMLElement>(null);
  const [copied, setCopied] = useState("");
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(""), COPIED_MS);
    return () => window.clearTimeout(timer);
  }, [copied]);
  return <li className="inventory-row">
    <div className="grow"><code ref={value} className="password-value">{password.value}</code><small>{sourceText(password)}</small></div>
    <div className="row-actions">
      <button type="button" aria-label={`Copy password ${password.value}`} onClick={async () =>
        setCopied(await copyText(password.value, value.current!) ? "Copied" : "Press Ctrl+C")}>{copied || "Copy"}</button>
      <span role="status" className="visually-hidden">{copied}</span>
      {password.password_id !== null && <ConfirmButton label="Remove" confirmLabel="Remove password" target={String(password.password_id)} disabled={busy}
        ariaLabel={`Remove password ${password.value}`} description="Remove this password from every file it came with?" onConfirm={onRemove} />}
    </div>
  </li>;
}

/**
 * The passwords known for an archive and its set. The app never opens an archive, so it shows where a password
 * came from and never calls it right. `encrypted` is what an inspection in the same view has just found.
 */
export function ArchivePasswords({ client, fileId, encrypted = false, id }: {
  client: ApiClient; fileId: DecimalId; encrypted?: boolean; id?: string;
}) {
  return typeof client.listPasswords === "function"
    ? <Passwords key={fileId} client={client} fileId={fileId} encrypted={encrypted} id={id} /> : null;
}

function Passwords({ client, fileId, encrypted, id }: { client: ApiClient; fileId: DecimalId; encrypted: boolean; id?: string }) {
  const headingId = useId();
  const [known, setKnown] = useState<FilePasswordsDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [adding, setAdding] = useState(false);
  const [draft, setDraft] = useState("");
  const live = useRef(true);
  const addButton = useRef<HTMLButtonElement>(null);
  async function run(action: () => Promise<FilePasswordsDto>, failure: string) {
    setBusy(true); setError(""); setNote("");
    try {
      const result = await inventoryResponse(action(), "passwords");
      if (live.current) setKnown(result);
      return result;
    } catch (err) {
      if (live.current) setError(errorText(err, failure));
      return null;
    } finally { if (live.current) setBusy(false); }
  }
  useEffect(() => {
    live.current = true;
    void run(() => client.listPasswords(fileId), "Could not read the passwords.");
    return () => { live.current = false; };
  }, [client, fileId]);
  async function search() {
    const before = known?.passwords.length ?? 0;
    const result = await run(() => client.searchPasswords(fileId), "Could not read the text files.");
    if (!result || !live.current) return;
    const files = (result.searched ?? []).join(", ");
    setNote(!files ? "No text file was posted with this archive."
      : result.passwords.length > before ? `Found in ${files}.` : `No other password in ${files}.`);
  }
  const none = known !== null && known.passwords.length === 0;
  return <section className="archive-passwords" id={id} tabIndex={-1} aria-labelledby={headingId} aria-busy={busy}>
    <h3 id={headingId}>Password</h3>
    {known && known.passwords.length > 0 && <ul className="member-list">{known.passwords.map(password =>
      <PasswordRow key={password.password_id ?? "subject:" + password.value} password={password} busy={busy} onRemove={async () => {
        await run(() => client.removePassword(fileId, password.password_id!), "Could not remove the password.");
      }} />)}</ul>}
    {none && <p>{encrypted || known.encrypted ? "This archive is encrypted. No password is known." : "No password is known."}</p>}
    {adding ? <form className="field-row" onSubmit={async e => {
      e.preventDefault();
      if (await run(() => client.addPassword(fileId, draft), "Could not add the password.") && live.current) {
        setDraft(""); setAdding(false);
        requestAnimationFrame(() => addButton.current?.focus());
      }
    }}>
      <label>Password<input type="text" autoFocus autoComplete="off" spellCheck={false} maxLength={256} value={draft} onChange={e => setDraft(e.target.value)} /></label>
      <button type="submit" className="primary-btn" disabled={busy || !draft.trim()} {...off(!draft.trim() && "Enter a password first")}>Add</button>
      <button type="button" onClick={() => { setDraft(""); setAdding(false); requestAnimationFrame(() => addButton.current?.focus()); }}>Cancel</button>
    </form> : <div className="form-actions">
      <button type="button" ref={addButton} disabled={busy || !known} onClick={() => setAdding(true)}>Add password</button>
      <button type="button" disabled={busy || !known} onClick={() => void search()}>Look in this set’s text files</button>
    </div>}
    <p role="status" className="password-note">{note}</p>
    {error && <p role="alert">{error}</p>}
  </section>;
}
