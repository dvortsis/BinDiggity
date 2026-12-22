import { useRef, useState } from "react";
import { ApiClient, errorText } from "../api";
import type { ProviderDto, ProviderUpsertPayload } from "../contracts";

import { ConfirmButton } from "./ConfirmButton";

interface Props {
  client: ApiClient;
  providers: ProviderDto[];
  onChanged: () => Promise<void>;
  onCreated?: (id: string) => void;
}

export function ProvidersPanel({ client, providers, onChanged, onCreated }: Props) {
  const [editing, setEditing] = useState<ProviderDto | null>(null);
  const [clearCredentials, setClearCredentials] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [fieldErrors, setFieldErrors] = useState({ host: false, port: false, credentials: false });
  const [review, setReview] = useState("");
  const [notice, setNotice] = useState("");
  const formRef = useRef<HTMLFormElement>(null);
  const [revision, setRevision] = useState(0);

  function edit(provider: ProviderDto | null) {
    setFieldErrors({ host: false, port: false, credentials: false });
    setError("");
    setClearCredentials(false);
    setEditing(provider);
  }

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
      edit(null);
      return "Provider saved.";
    });
    if (createdId && form.isConnected) onCreated?.(createdId);
  }

  function reviewProvider() {
    if (!editing || !formRef.current?.reportValidity()) return false;
    const proposed = draft(formRef.current);
    if (!!proposed.username !== !!proposed.password) { setFieldErrors(fields => ({ ...fields, credentials: true })); return false; }
    const changes = (["name", "host", "port", "tls_mode", "role", "max_connections"] as const)
      .filter(k => editing[k] !== proposed[k]).map(k => k + " " + editing[k] + " → " + proposed[k]);
    const bindingChanged = (["host", "port", "tls_mode"] as const).some(k => proposed[k] !== editing[k]);
    const credentials = clearCredentials ? "Clear stored credentials." : proposed.username ? "Replace the stored credentials." :
      bindingChanged ? "The previous credential binding will be cleared." : "Keep stored credentials.";
    setReview([`Update provider ${editing.name} (#${editing.endpoint_id})?`, changes.join(", "), credentials].filter(Boolean).join(" "));
    setError("");
    return true;
  }
  return <section className="panel providers-panel" aria-labelledby="provider-heading">
    <h2 id="provider-heading">Providers</h2>
    {providers.some(p => p.credentials_locked) &&
      <p role="alert">Stored credentials are locked. Edit the affected providers and re-enter their credentials.</p>}
    {providers.length > 0 && <div className="provider-table"><table className="data-table" aria-label="Configured providers">
      <thead><tr>{["Name", "Server", "TLS mode", "Role", "Connections", "Credentials", "Actions"].map(title =>
        <th key={title} scope="col">{title}</th>)}</tr></thead>
      <tbody>{providers.map(p => <tr key={p.endpoint_id}>
        <th scope="row">{p.name}</th><td>{p.host}:{p.port}</td><td>{p.tls_mode === "starttls" ? "STARTTLS" : "Implicit TLS"}</td><td>{p.role.charAt(0).toUpperCase() + p.role.slice(1)}</td>
        <td>{p.max_connections}</td><td>{p.credentials_locked ? "Locked" : p.has_credentials ? "Stored" : "None"}</td>
        <td className="row-actions"><button type="button" disabled={busy || typeof client.updateProvider !== "function"}
          aria-label={`Edit ${p.name}`} onClick={() => edit(p)}>Edit</button>
          <ConfirmButton ariaLabel={`Remove / Disable ${p.name}`} label="Remove / Disable" confirmLabel="Remove / Disable Provider" target={p.endpoint_id}
            disabled={busy} description={`Remove ${p.name} (${p.host}:${p.port}) and its stored credentials? In-use endpoints are disabled.`}
            onConfirm={() => change(async () => {
              const result = await client.deleteProvider(p.endpoint_id);
              if (editing?.endpoint_id === p.endpoint_id) edit(null);
              return result.status === "disabled_in_use" ? "Provider is in use and was disabled." : "Provider removed.";
            })} /></td>
      </tr>)}</tbody>
    </table></div>}
    <div className="section-columns">
      <form key={editing?.endpoint_id ?? "new"} aria-labelledby="provider-form-heading" ref={formRef}
        onInvalid={e => {
          const input = e.target;
          if (!(input instanceof HTMLInputElement)) return;
          if (input.name === "host" || input.name === "port") setFieldErrors(fields => ({ ...fields, [input.name]: true }));
        }}
        onChange={e => {
          setRevision(n => n + 1);
          const input = e.target;
          if (!(input instanceof HTMLInputElement)) return;
          if (input.name === "host" || input.name === "port") {
            const invalid = !input.validity.valid;
            setFieldErrors(fields => ({ ...fields, [input.name]: invalid }));
          }
          if (input.name === "username" || input.name === "password" || input.type === "checkbox")
            setFieldErrors(fields => ({ ...fields, credentials: false }));
        }}
        onSubmit={event => { event.preventDefault(); if (!editing) void saveProvider(); }}>
        <h3 id="provider-form-heading">{editing ? "Edit Provider" : "Add Provider"}</h3>
        <fieldset disabled={busy} className="provider-fields">
          <label>Name<input name="name" required pattern=".*\S.*" defaultValue={editing?.name} /></label>
          <label>Host<input aria-invalid={fieldErrors.host} aria-describedby={fieldErrors.host ? "provider-host-error" : undefined} name="host" required pattern="\S+" defaultValue={editing?.host} /></label>
          {fieldErrors.host && <small role="alert" id="provider-host-error">Enter a host name without spaces.</small>}
          <label>Port<input aria-invalid={fieldErrors.port} aria-describedby={fieldErrors.port ? "provider-port-error" : undefined} name="port" type="number" required min="1" max="65535" defaultValue={editing?.port ?? 563} /></label>
          {fieldErrors.port && <small role="alert" id="provider-port-error">Enter a whole-number port from 1 through 65535.</small>}
          <label>TLS mode<select name="tls_mode" defaultValue={editing?.tls_mode ?? "implicit_tls"}>
            <option value="implicit_tls">Implicit TLS</option><option value="starttls">STARTTLS</option></select></label>
          <label>Role<select name="role" defaultValue={editing?.role ?? "primary"}>
            {["primary", "fill", "disabled"].map(role => <option key={role} value={role}>{role.charAt(0).toUpperCase() + role.slice(1)}</option>)}</select></label>
          <label>Max connections<input name="max_connections" type="number" required min="1" max="64"
            defaultValue={editing?.max_connections ?? 4} /></label>
          <label>Username<input aria-invalid={fieldErrors.credentials} aria-describedby={fieldErrors.credentials ? "provider-credentials-error" : undefined} name="username" autoComplete="off" disabled={clearCredentials} /></label>
          <label>Password<input aria-invalid={fieldErrors.credentials} aria-describedby={fieldErrors.credentials ? "provider-credentials-error" : undefined} name="password" type="password" autoComplete="new-password" disabled={clearCredentials} /></label>
          {fieldErrors.credentials && <small role="alert" id="provider-credentials-error">Enter both a username and a password.</small>}
          {editing && <label><input type="checkbox" checked={clearCredentials}
            onChange={e => setClearCredentials(e.target.checked)} /> Clear stored credentials</label>}
          <div className="row-inline">{editing ? <ConfirmButton label="Save Changes" confirmLabel="Update Provider"
            target={editing.endpoint_id + "/" + revision} disabled={busy}
            onReview={reviewProvider} description={review}
            onConfirm={saveProvider} /> : <button>Add Provider</button>}
            {editing && <button type="button" onClick={() => edit(null)}>Cancel Edit</button>}</div>
        </fieldset>
      </form>
    </div>
    {error && <p role="alert">{error}</p>}
    <p role="status">{notice}</p>
  </section>;
}
