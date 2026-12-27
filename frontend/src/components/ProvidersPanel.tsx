import { useEffect, useRef, useState } from "react";
import { ApiClient, errorText } from "../api";
import type { DraftTestResponse, ProviderDto, ProviderUpsertPayload } from "../contracts";
import { ConfirmButton } from "./ConfirmButton";
import { ConnectionReport, useStoppableTest } from "./ConnectionTest";
import { refreshedText } from "./connection";
import { PlusIcon, RefreshIcon } from "./Icons";
import { restoreFocus } from "./interaction";
import { off } from "./tip";
import { Hint } from "./Hint";

interface Props {
  client: ApiClient;
  providers: ProviderDto[];
  onChanged: () => Promise<void>;
  onCreated?: (id: string) => void;
}

const FIELD_LABELS = { name: "Name", host: "Host", port: "Port", tls_mode: "Encryption", role: "Role", max_connections: "Most connections" } as const;
const VALUE_LABELS: Record<string, string> = { implicit_tls: "TLS", starttls: "STARTTLS", primary: "Primary", fill: "Backup (fill)", disabled: "Disabled" };
const shown = (value: string | number) => VALUE_LABELS[value] ?? String(value);
/** Changing one of these makes an earlier test result meaningless. */
const CONNECTION_FIELDS = ["host", "port", "tls_mode", "username", "password", "clear_credentials"];
/** A test of unsaved settings always has a connection of its own, so that step says nothing when it passes. */
const withoutFreeSlot = (report: DraftTestResponse["report"]) =>
  ({ ...report, stages: report.stages.filter(s => s.stage !== "local_limits" || s.status !== "passed") });
const NO_ERRORS = { host: false, port: false, credentials: false };

function draftSummary({ report, credentials }: DraftTestResponse, keptElsewhere: boolean): { headline?: string; summary: string } {
  if (!report.ok) return { summary: "" };
  if (credentials === "entered") return { summary: "Signed in with the user name and password you entered. They are not saved yet." };
  if (credentials === "stored") return { summary: "Signed in with the stored user name and password." };
  return { headline: "The server answered, but sign-in was not tested.",
    summary: keptElsewhere ? "The stored user name and password belong to the earlier host, port and encryption. Enter them again to test them."
      : report.capabilities.includes("AUTHINFO") ? "This server asks for a user name and password. Enter them and test again." : "No user name was entered." };
}

export function ProvidersPanel({ client, providers, onChanged, onCreated }: Props) {
  const [editing, setEditing] = useState<ProviderDto | null>(null);
  const [adding, setAdding] = useState(false);
  const [clearCredentials, setClearCredentials] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [fieldErrors, setFieldErrors] = useState(NO_ERRORS);
  const [review, setReview] = useState("");
  const [notice, setNotice] = useState("");
  const panel = useRef<HTMLElement>(null);
  const formRef = useRef<HTMLFormElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const addButton = useRef<HTMLButtonElement>(null);
  const [revision, setRevision] = useState(0);
  const [tested, setTested] = useState<{ result: DraftTestResponse; keptElsewhere: boolean } | null>(null);
  const test = useStoppableTest();
  const formOpen = editing !== null || adding || providers.length === 0;

  function show(provider: ProviderDto | null, add = false) {
    test.stop();
    setTested(null);
    setFieldErrors(NO_ERRORS);
    setError("");
    setClearCredentials(false);
    setEditing(provider);
    setAdding(add);
  }
  function openForm(provider: ProviderDto | null) {
    opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setNotice("");
    show(provider, !provider);
  }
  // A form the user opened takes focus. Closing it returns focus to the button that opened it.
  useEffect(() => {
    if (editing || adding) formRef.current?.querySelector<HTMLInputElement>('input[name="name"]')?.focus();
    else if (opener.current) {
      // The Add provider button is replaced while the form is open.
      restoreFocus(opener.current.isConnected ? opener.current : addButton.current);
      opener.current = null;
    }
  }, [editing, adding]);

  async function change(operation: () => Promise<string>) {
    if (busy) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      setNotice(await operation());
      await onChanged();
    } catch (err) {
      setError(errorText(err, "Unable to save changes."));
    } finally {
      setBusy(false);
    }
  }

  function draft(form: HTMLFormElement) {
    const data = new FormData(form);
    const value = (key: string) => String(data.get(key) ?? "");
    const payload: ProviderUpsertPayload = {
      name: value("name").trim(), host: value("host").trim(), port: Number(value("port")),
      tls_mode: value("tls_mode") as ProviderUpsertPayload["tls_mode"],
      role: value("role") as ProviderUpsertPayload["role"], max_connections: Number(value("max_connections")),
    };
    if (clearCredentials) payload.clear_credentials = true;
    else {
      if (value("username")) payload.username = value("username");
      if (value("password")) payload.password = value("password");
    }
    return payload;
  }

  /** Tries the connection fields as they are now. The other fields do not matter for a test. */
  async function testDraft() {
    const form = formRef.current;
    if (!form) return;
    for (const name of ["host", "port"]) {
      const input = form.elements.namedItem(name);
      if (input instanceof HTMLInputElement && !input.reportValidity()) return;
    }
    const { host, port, tls_mode, username, password, clear_credentials } = draft(form);
    if (!!username !== !!password) { setFieldErrors(fields => ({ ...fields, credentials: true })); return; }
    setTested(null);
    await test.start(async signal => {
      const result = await client.testProviderDraft({ endpoint_id: editing?.endpoint_id, host, port, tls_mode, username, password, clear_credentials }, signal);
      if (!signal.aborted) setTested({ result, keptElsewhere: !!editing?.has_credentials && !clear_credentials });
    });
  }

  async function saveProvider() {
    const form = formRef.current;
    if (!form || !form.reportValidity()) return;
    const payload = draft(form);
    if (!!payload.username !== !!payload.password) { setFieldErrors(fields => ({ ...fields, credentials: true })); return; }
    let createdId: string | undefined;
    await change(async () => {
      if (editing) await client.updateProvider(editing.endpoint_id, payload);
      else {
        const { provider, credentials_locked } = await client.createProvider(payload);
        if (provider.role !== "disabled" && !credentials_locked && !provider.credentials_locked) createdId = provider.endpoint_id;
      }
      form.reset();
      show(null);
      return "Provider saved.";
    });
    if (createdId && panel.current?.isConnected) onCreated?.(createdId);
  }

  function reviewProvider() {
    if (!editing || !formRef.current?.reportValidity()) return false;
    const proposed = draft(formRef.current);
    if (!!proposed.username !== !!proposed.password) { setFieldErrors(fields => ({ ...fields, credentials: true })); return false; }
    const changes = (Object.keys(FIELD_LABELS) as (keyof typeof FIELD_LABELS)[])
      .filter(k => editing[k] !== proposed[k]).map(k => `${FIELD_LABELS[k]}: ${shown(editing[k])} → ${shown(proposed[k])}.`);
    const bindingChanged = (["host", "port", "tls_mode"] as const).some(k => proposed[k] !== editing[k]);
    const credentials = clearCredentials ? "The stored user name and password will be removed." :
      proposed.username ? "The stored user name and password will be replaced." :
      !editing.has_credentials ? "" :
      bindingChanged ? "The stored user name and password will be removed, because they belong to the earlier host, port and encryption." :
      "The stored user name and password are kept.";
    setReview([`Update ${editing.name}?`, ...(changes.length ? changes : ["Nothing else changed."]), credentials].filter(Boolean).join(" "));
    setError("");
    return true;
  }
  return <section className="panel providers-panel" aria-labelledby="provider-heading" ref={panel}>
    <div className="panel-heading"><h2 id="provider-heading">Providers</h2>
      {!formOpen && <button type="button" ref={addButton} className="primary-btn" onClick={() => openForm(null)}><PlusIcon size={16} />Add provider</button>}</div>
    {providers.some(p => p.role !== "disabled") && typeof client.refreshProviders === "function" && <div className="provider-refresh">
      <button type="button" disabled={busy} aria-describedby="provider-refresh-hint"
        onClick={() => change(async () => refreshedText(await client.refreshProviders()))}><RefreshIcon size={16} />Refresh providers</button>
      <small id="provider-refresh-hint" className="muted">For crawls or downloads that seem stuck. Finished work is kept.</small>
      <Hint about="refreshing providers" lines={["Opens new connections", "Starts running jobs again", "Queues jobs again that failed because of a provider"]} /></div>}
    {providers.some(p => p.credentials_locked) &&
      <p role="alert">Stored sign-in details are locked. Edit the affected providers and enter the user name and password again.</p>}
    {providers.length > 0 && <div className="provider-table"><table className="data-table" aria-label="Configured providers">
      <thead><tr>{["Name", "Server", "Encryption", "Role", "Connections", "Sign-in", "Actions"].map(title =>
        <th key={title} scope="col" className={title === "Connections" ? "numeric" : undefined}>{title}</th>)}</tr></thead>
      <tbody>{providers.map(p => <tr key={p.endpoint_id} data-editing={editing?.endpoint_id === p.endpoint_id || undefined}>
        <th scope="row">{p.name}</th><td>{p.host}:{p.port}</td><td>{shown(p.tls_mode)}</td><td>{shown(p.role)}</td>
        <td className="numeric">{p.max_connections}</td><td>{p.credentials_locked ? "Locked" : p.has_credentials ? "Stored" : "None"}</td>
        <td><div className="row-actions"><button type="button" disabled={busy || typeof client.updateProvider !== "function"}
          aria-label={`Edit ${p.name}`} onClick={() => openForm(p)}>Edit</button>
          <ConfirmButton ariaLabel={`Remove ${p.name}`} label="Remove" confirmLabel="Remove provider" variant="quiet" target={p.endpoint_id}
            disabled={busy} description={`Remove ${p.name} (${p.host}:${p.port}) with its stored user name and password? If posts in your catalog still depend on it, it is disabled instead.`}
            onConfirm={() => change(async () => {
              const result = await client.deleteProvider(p.endpoint_id);
              if (editing?.endpoint_id === p.endpoint_id) show(null);
              return result.status === "disabled_in_use" ? "Provider is in use and was disabled." : "Provider removed.";
            })} /></div></td>
      </tr>)}</tbody>
    </table></div>}
    {formOpen && <form key={editing?.endpoint_id ?? "new"} className="provider-form" aria-labelledby="provider-form-heading" ref={formRef}
        onInvalid={e => {
          const input = e.target;
          if (!(input instanceof HTMLInputElement)) return;
          if (input.name === "host" || input.name === "port") setFieldErrors(fields => ({ ...fields, [input.name]: true }));
        }}
        onChange={e => {
          setRevision(n => n + 1);
          const input = e.target;
          if (!(input instanceof HTMLInputElement || input instanceof HTMLSelectElement)) return;
          if (CONNECTION_FIELDS.includes(input.name)) { test.stop(); setTested(null); }
          if (input.name === "host" || input.name === "port") {
            const invalid = !input.validity.valid;
            setFieldErrors(fields => ({ ...fields, [input.name]: invalid }));
          }
          if (["username", "password", "clear_credentials"].includes(input.name))
            setFieldErrors(fields => ({ ...fields, credentials: false }));
        }}
        onSubmit={event => { event.preventDefault(); if (!editing) void saveProvider(); }}>
        <h3 id="provider-form-heading">{editing ? `Edit ${editing.name}` : "Add provider"}</h3>
        <fieldset disabled={busy} className="provider-fields form-grid">
          <label>Name<input name="name" required pattern=".*\S.*" defaultValue={editing?.name} /></label>
          <div className="field"><label>Host<input aria-invalid={fieldErrors.host} aria-describedby={fieldErrors.host ? "provider-host-error" : undefined} name="host" required pattern="\S+"
            placeholder="news.example.com" autoCapitalize="none" spellCheck={false} defaultValue={editing?.host} /></label>
            {fieldErrors.host && <small role="alert" id="provider-host-error">Enter a host name without spaces.</small>}</div>
          <div className="field"><label>Port<input aria-invalid={fieldErrors.port} aria-describedby={fieldErrors.port ? "provider-port-error" : undefined} name="port" type="number" required min="1" max="65535" defaultValue={editing?.port ?? 563} /></label>
            {fieldErrors.port && <small role="alert" id="provider-port-error">Enter a whole-number port from 1 through 65535.</small>}</div>
          <label>Encryption<select name="tls_mode" defaultValue={editing?.tls_mode ?? "implicit_tls"}>
            <option value="implicit_tls">TLS (port 563)</option><option value="starttls">STARTTLS (port 119)</option></select></label>
          <label>User name<input aria-invalid={fieldErrors.credentials} aria-describedby={fieldErrors.credentials ? "provider-credentials-error" : undefined} name="username" autoComplete="off"
            autoCapitalize="none" spellCheck={false} placeholder={editing?.has_credentials ? "Unchanged" : undefined} disabled={clearCredentials} {...off(clearCredentials && "They will be removed when you save")} /></label>
          <label>Password<input aria-invalid={fieldErrors.credentials} aria-describedby={fieldErrors.credentials ? "provider-credentials-error" : undefined} name="password" type="password" autoComplete="new-password"
            placeholder={editing?.has_credentials ? "Unchanged" : undefined} disabled={clearCredentials} {...off(clearCredentials && "They will be removed when you save")} /></label>
          {fieldErrors.credentials && <small className="field-wide" role="alert" id="provider-credentials-error">Enter both a user name and a password.</small>}
          {(editing?.has_credentials || editing?.credentials_locked) && <label className="check-row field-wide"><input type="checkbox" name="clear_credentials" checked={clearCredentials}
            onChange={e => setClearCredentials(e.target.checked)} /> Remove the stored user name and password</label>}
          <div className="field"><label>Role<select name="role" defaultValue={editing?.role ?? "primary"} aria-describedby="provider-role-hint">
            {["primary", "fill", "disabled"].map(role => <option key={role} value={role}>{shown(role)}</option>)}</select></label>
            <small id="provider-role-hint" className="muted">A backup provider is only asked for what the primary ones are missing.</small></div>
          <div className="field"><label>Most connections<input name="max_connections" type="number" required min="1" max="64" aria-describedby="provider-connections-hint"
            defaultValue={editing?.max_connections ?? 4} /></label>
            <small id="provider-connections-hint" className="muted">Stay within what your account allows.</small></div>
          <div className="form-actions field-wide">{editing ? <ConfirmButton label="Save changes" confirmLabel="Update provider" variant="default"
            target={editing.endpoint_id + "/" + revision} disabled={busy}
            onReview={reviewProvider} description={review}
            onConfirm={saveProvider} /> : <button className="primary-btn">Add provider</button>}
            {test.running ? <button type="button" onClick={test.stop}>Stop test</button>
              : <button type="button" onClick={() => void testDraft()}>Test connection</button>}
            {(editing || providers.length > 0) && <button type="button" onClick={() => show(null)}>Cancel</button>}
            {test.running && <span role="status">Testing the connection.</span>}</div>
        </fieldset>
        {test.error && <p role="alert">{test.error}</p>}
        {tested && <ConnectionReport report={withoutFreeSlot(tested.result.report)} name={editing?.name ?? "the new provider"}
          {...draftSummary(tested.result, tested.keptElsewhere)} />}
      </form>}
    {error && <p role="alert">{error}</p>}
    <p role="status" className="panel-notice">{notice}</p>
  </section>;
}
