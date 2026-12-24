import { DEFAULT_CLICKS, FILE_CLICKS, SET_CLICKS, type ClickActions } from "./clickActions";

const ROWS = [
  { key: "file", label: "Click on a file", options: FILE_CLICKS },
  { key: "file_double", label: "Double-click on a file", options: FILE_CLICKS },
  { key: "set", label: "Click on a set", options: SET_CLICKS },
  { key: "set_double", label: "Double-click on a set", options: SET_CLICKS },
] as const;

export function BrowsingSettings({ clicks, onChange }: { clicks: ClickActions; onChange: (clicks: ClickActions) => void }) {
  return <div className="settings-stack"><section className="panel"><h2>Clicks</h2>
    <p className="panel-lead">What happens when you click on something in Discover, Photos, Videos and Archives. Enter does the same as a click.</p>
    <div className="form-grid">{ROWS.map(({ key, label, options }) => {
      // Once the viewer is open, the second click cannot reach the file any more.
      const covered = key === "file_double" ? clicks.file === "viewer" : key === "set_double" && clicks.set === "viewer";
      return <label key={key} className="field">{label}
        <select value={covered ? "viewer" : clicks[key]} disabled={covered} onChange={e => onChange({ ...clicks, [key]: e.target.value })}>
          {Object.entries(options).map(([value, text]) => <option key={value} value={value}>{text}</option>)}</select></label>;
    })}</div>
    <p className="muted clicks-note">Right-click a file, a set or almost anything else for everything that you can do with it. The menu key and Shift+F10 open the same menu.</p>
    <div className="form-actions"><button type="button" disabled={JSON.stringify(clicks) === JSON.stringify(DEFAULT_CLICKS)} onClick={() => onChange(DEFAULT_CLICKS)}>Reset clicks</button></div>
  </section></div>;
}
