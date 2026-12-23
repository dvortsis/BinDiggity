import type { ApiClient } from "../api";
import type { PlaybackPolicyDto } from "../contracts";
import { useOperation } from "./FileDetails";
import { formatBytes } from "./StorageBackupPanel";
import { ReadStatus, useResource } from "./WorkspacePanels";

const CHOICES: ReadonlyArray<[keyof PlaybackPolicyDto, string, string]> = [
  ["remux", "Repackage videos for this browser", "Keeps the original picture and sound. Uses little processor time."],
  ["transcode", "Convert videos this browser cannot play", "Makes a smaller copy while you watch, up to 720p. Uses a lot of processor time."],
];

function Choice({ id, label, detail, checked, disabled, onChange }: {
  id: string; label: string; detail: string; checked: boolean; disabled: boolean; onChange: (checked: boolean) => void;
}) {
  return <li className="setting">
    <input id={"playback-choice-" + id} type="checkbox" checked={checked} disabled={disabled} aria-describedby={"playback-" + id} onChange={e => onChange(e.target.checked)}/>
    <label htmlFor={"playback-choice-" + id}>{label}</label>
    <small id={"playback-" + id}>{detail}</small></li>;
}

/** Which work the server may do so that a video plays in the browser and has a thumbnail. */
export function PlaybackPanel({ client }: { client: ApiClient }) {
  const settings = useResource(() => client.getPlaybackSettings());
  const thumbnails = useResource(() => client.getThumbnailSettings());
  const op = useOperation();
  const { data } = settings;
  return <section className="panel"><h2>Video playback</h2>
    <ReadStatus {...settings} loading={!data && !settings.error} retry={settings.refresh}/>
    {data && <><ul className="member-list">{CHOICES.map(([key, label, detail]) => <Choice key={key} id={key} label={label} detail={detail}
      checked={data.policy[key]} disabled={op.busy || !data.engine_available}
      onChange={checked => void op.run(async () => settings.setData(await client.savePlaybackSettings({ ...data.policy, [key]: checked })))}/>)}
      {thumbnails.data && <Choice id="stills" label="Load video thumbnails while browsing"
        detail={`Uses up to ${formatBytes(thumbnails.data.max_fetch_bytes)} of your download allowance for each video shown. Videos you have downloaded use none.`}
        checked={thumbnails.data.policy.remote_stills} disabled={op.busy || !thumbnails.data.engine_available}
        onChange={remote_stills => void op.run(async () => thumbnails.setData(await client.saveThumbnailSettings({ remote_stills })))}/>}</ul>
      <p className="muted"><small>{data.engine_detail}</small></p></>}
    {thumbnails.error && <ReadStatus {...thumbnails} loading={false} retry={thumbnails.refresh}/>}
    {op.error && <p role="alert">{op.error}</p>}
  </section>;
}
