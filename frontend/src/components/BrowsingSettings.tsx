import { useCallback, useEffect, useState } from "react";
import { errorText, type ApiClient } from "../api";
import { UsenetPanel, type UsenetState } from "./UsenetSettings";
import { TYPE_NAMES } from "./format";
import type { CombinedGroupDto, ContentType, Presentation } from "../contracts";
import { contentTypes } from "./BrowseQueryControls";
import { DEFAULT_CLICKS, FILE_CLICKS, SET_CLICKS, type ClickActions } from "./clickActions";
import { DEFAULT_VIEWS, VIEW_LABELS, type DefaultViews } from "./views";
import { off } from "./tip";
import { WhenAnotherStartsSetting } from "./listJobs";

const ROWS = [
  { key: "file", label: "Click on a file", options: FILE_CLICKS },
  { key: "file_double", label: "Double-click on a file", options: FILE_CLICKS },
  { key: "set", label: "Click on a set", options: SET_CLICKS },
  { key: "set_double", label: "Double-click on a set", options: SET_CLICKS },
] as const;

function CombinedGroupsPanel({ client }: { client: ApiClient }) {
  const [groups, setGroups] = useState<CombinedGroupDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const res = await client.listGroupAliases();
      setGroups(res.groups ?? []);
    } catch (err) {
      setError(errorText(err, "Could not load combined groups."));
    } finally {
      setLoading(false);
    }
  }, [client]);

  useEffect(() => { void load(); }, [load]);

  async function uncombine(groupKey: string, canonicalKey: string, memberKey?: string) {
    setBusy(true);
    setError("");
    try {
      await client.uncombineGroup({ group_key: groupKey, canonical_key: memberKey ? undefined : canonicalKey, member_key: memberKey });
      await load();
    } catch (err) {
      setError(errorText(err, "Could not uncombine group."));
    } finally {
      setBusy(false);
    }
  }

  return <section className="panel"><h2>Combined groups</h2>
    <p className="panel-lead">Manual combinations created at the same grouping level apply everywhere across grouping views and branch actions. Search and block rules stay literal.</p>
    {error && <p role="alert">{error}</p>}
    {loading ? <p className="muted">Loading combined groups…</p> : !groups.length ? <p className="muted">No groups have been combined manually.</p> :
      <ul className="setting-rows">{groups.map(group => <li key={`${group.group_key}:${group.canonical_key}`} className="setting-row">
        <div>
          <strong>{group.display_label || group.canonical_key}</strong>{" "}
          <span className="muted">({group.group_key})</span>
          <div className="row-inline" style={{ flexWrap: "wrap", gap: "0.35rem", marginTop: "0.25rem" }}>
            {group.members.map(member => <span key={member} className="pill">
              {member}{" "}
              <button type="button" className="link-button" disabled={busy}
                aria-label={`Remove ${member} from ${group.display_label || group.canonical_key}`}
                onClick={() => void uncombine(group.group_key, group.canonical_key, member)}>×</button>
            </span>)}
          </div>
        </div>
        <button type="button" disabled={busy} onClick={() => void uncombine(group.group_key, group.canonical_key)}>Uncombine</button>
      </li>)}</ul>}
  </section>;
}

export function BrowsingSettings({ clicks, onChange, views, onViewsChange, qol, client }: {
  client?: ApiClient;
  qol?: UsenetState;
  clicks: ClickActions; onChange: (clicks: ClickActions) => void; views: DefaultViews; onViewsChange: (views: DefaultViews) => void;
}) {
  const sameViews = contentTypes.every(type => views[type] === DEFAULT_VIEWS[type]);
  const sameClicks = JSON.stringify(clicks) === JSON.stringify(DEFAULT_CLICKS);
  return <div className="settings-stack"><section className="panel"><h2>Default views</h2>
    <p className="panel-lead">Another view that you pick while you browse is remembered here.</p>
    <div className="form-grid">{contentTypes.map((type: ContentType) => <label key={type} className="field">{TYPE_NAMES[type]}
      <select value={views[type]} onChange={e => onViewsChange({ ...views, [type]: e.target.value as Presentation })}>
        {Object.entries(VIEW_LABELS).map(([value, text]) => <option key={value} value={value}>{text}</option>)}</select></label>)}</div>
    <div className="form-actions"><button type="button" disabled={sameViews} {...off(sameViews && "These are the standard views already")} onClick={() => onViewsChange(DEFAULT_VIEWS)}>Reset views</button></div>
  </section>
  <UsenetPanel tab="Browsing" qol={qol} />
  {client && typeof client.listGroupAliases === "function" && <CombinedGroupsPanel client={client} />}
  <section className="panel"><h2>Long lists</h2>
    <p className="panel-lead">Sorting, grouping or counting a large newsgroup is a job. Jobs, in the left bar, shows them all.</p>
    <div className="setting-rows"><WhenAnotherStartsSetting /></div>
  </section>
  <section className="panel"><h2>Clicks</h2>
    <p className="panel-lead">For results. Enter does the same as a click.</p>
    <div className="form-grid">{ROWS.map(({ key, label, options }) => {
      // Once the viewer is open, the second click cannot reach the file any more.
      const covered = key === "file_double" ? clicks.file === "viewer" : key === "set_double" && clicks.set === "viewer";
      return <label key={key} className="field">{label}
        <select value={covered ? "viewer" : clicks[key]} disabled={covered} {...off(covered && "The first click opens the viewer already")} onChange={e => onChange({ ...clicks, [key]: e.target.value })}>
          {Object.entries(options).map(([value, text]) => <option key={value} value={value}>{text}</option>)}</select></label>;
    })}</div>
    <p className="muted clicks-note">For everything that you can do with an item: right-click it, or press the menu key or <kbd>Shift</kbd> <kbd>F10</kbd>.</p>
    <div className="form-actions"><button type="button" disabled={sameClicks} {...off(sameClicks && "These are the standard clicks already")} onClick={() => onChange(DEFAULT_CLICKS)}>Reset clicks</button></div>
  </section></div>;
}
