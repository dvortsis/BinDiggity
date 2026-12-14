import { useState, type FormEvent } from "react";
import { ApiClient, errorText } from "../api";
import type { DecimalId, NewsgroupDto, ProviderDto, ProviderUpsertPayload } from "../contracts";

interface Props {
  client: ApiClient;
  providers: ProviderDto[];
  onChanged: () => Promise<void>;
}

export function ProvidersPanel({ client, providers, onChanged }: Props) {
  const [editing, setEditing] = useState<ProviderDto | null>(null);
  const [clearCredentials, setClearCredentials] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [crawl, setCrawl] = useState<{ group: NewsgroupDto; epoch_id: DecimalId } | null>(null);
  const activeProviders = providers.filter(provider => provider.role !== "disabled");

  function edit(provider: ProviderDto | null) {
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

  function saveProvider(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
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
    void change(async () => {
      if (editing) await client.updateProvider(editing.endpoint_id, payload);
      else await client.createProvider(payload);
      form.reset();
      edit(null);
      return "Provider saved.";
    });
  }

  return <section className="panel providers-panel" aria-labelledby="provider-heading">
    <h2 id="provider-heading">Providers &amp; Newsgroups</h2>
    {providers.some(p => p.credentials_locked) &&
      <p role="alert">Stored credentials are locked. Edit the affected providers and re-enter their credentials.</p>}
    {providers.length > 0 && <div className="provider-table"><table aria-label="Configured providers">
      <thead><tr>{["Name", "Server", "TLS mode", "Role", "Connections", "Credentials", "Actions"].map(title =>
        <th key={title} scope="col">{title}</th>)}</tr></thead>
      <tbody>{providers.map(p => <tr key={p.endpoint_id}>
        <th scope="row">{p.name}</th><td>{p.host}:{p.port}</td><td>{p.tls_mode}</td><td>{p.role}</td>
        <td>{p.max_connections}</td><td>{p.credentials_locked ? "Locked" : p.has_credentials ? "Stored" : "None"}</td>
        <td><button type="button" disabled={busy || typeof client.updateProvider !== "function"}
          aria-label={`Edit ${p.name}`} onClick={() => edit(p)}>Edit</button>
          <button type="button" disabled={busy || typeof client.deleteProvider !== "function"}
            aria-label={`Remove / Disable ${p.name}`} onClick={() => void change(async () => {
              const result = await client.deleteProvider(p.endpoint_id);
              if (editing?.endpoint_id === p.endpoint_id) edit(null);
              setCrawl(null);
              return result.status === "disabled_in_use" ? "Provider is in use and was disabled." : "Provider removed.";
            })}>Remove / Disable</button></td>
      </tr>)}</tbody>
    </table></div>}
    <div className="section-columns">
      <form key={editing?.endpoint_id ?? "new"} aria-labelledby="provider-form-heading" onSubmit={saveProvider}>
        <h3 id="provider-form-heading">{editing ? "Edit Provider" : "Add Provider"}</h3>
        <fieldset disabled={busy} className="provider-fields">
          <label>Name<input name="name" required pattern=".*\S.*" defaultValue={editing?.name} /></label>
          <label>Host<input name="host" required pattern="\S+" defaultValue={editing?.host} /></label>
          <label>Port<input name="port" type="number" required min="1" max="65535" defaultValue={editing?.port ?? 563} /></label>
          <label>TLS mode<select name="tls_mode" defaultValue={editing?.tls_mode ?? "implicit_tls"}>
            <option value="implicit_tls">Implicit TLS</option><option value="starttls">STARTTLS</option></select></label>
          <label>Role<select name="role" defaultValue={editing?.role ?? "primary"}>
            {["primary", "fill", "disabled"].map(role => <option key={role}>{role}</option>)}</select></label>
          <label>Max connections<input name="max_connections" type="number" required min="0" max="64"
            defaultValue={editing?.max_connections ?? 4} /></label>
          <label>Username<input name="username" autoComplete="off" disabled={clearCredentials} /></label>
          <label>Password<input name="password" type="password" autoComplete="new-password" disabled={clearCredentials} /></label>
          {editing && <label><input type="checkbox" checked={clearCredentials}
            onChange={e => setClearCredentials(e.target.checked)} /> Clear stored credentials</label>}
          <div className="row-inline"><button disabled={typeof (editing ? client.updateProvider : client.createProvider) !== "function"}>
            {editing ? "Save Changes" : "Add Provider"}</button>
            {editing && <button type="button" onClick={() => edit(null)}>Cancel Edit</button>}</div>
        </fieldset>
      </form>
      <div>
        <form aria-labelledby="follow-heading" onSubmit={event => {
          event.preventDefault();
          const form = event.currentTarget;
          const data = new FormData(form);
          void change(async () => {
            const result = await client.createGroup({ endpoint_id: String(data.get("endpoint_id")),
              group_name: String(data.get("group_name")).trim(), followed: true });
            setCrawl(result);
            form.reset();
            return `Following ${result.group.group_name}.`;
          });
        }}>
          <h3 id="follow-heading">Follow Newsgroup &amp; Queue Crawl</h3>
          <fieldset className="provider-fields" disabled={busy || !activeProviders.length || typeof client.createGroup !== "function"}>
            <label>Provider<select name="endpoint_id" required>{activeProviders.map(p =>
              <option key={p.endpoint_id} value={p.endpoint_id}>{p.name}</option>)}</select></label>
            <label>Newsgroup name<input required name="group_name" pattern="\S+" placeholder="alt.binaries.multimedia" /></label>
            <button>Add &amp; Follow Group</button>
          </fieldset>
        </form>
        {crawl && <button type="button" disabled={busy || typeof client.enqueueJob !== "function"}
          onClick={() => void change(async () => {
            await client.enqueueJob({ kind: "header_crawl", payload: { group_name: crawl.group.group_name,
              group_id: crawl.group.group_id, epoch_id: crawl.epoch_id } });
            setCrawl(null);
            return `Crawl queued for ${crawl.group.group_name}.`;
          })}>Crawl Now · {crawl.group.group_name}</button>}
      </div>
    </div>
    {error && <p role="alert">{error}</p>}
    <p role="status">{notice}</p>
  </section>;
}
