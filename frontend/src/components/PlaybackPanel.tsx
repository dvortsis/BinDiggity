import type { ApiClient } from "../api";
import type { PlaybackPolicyDto } from "../contracts";
import { useOperation } from "./FileDetails";
import { ReadStatus, useResource } from "./WorkspacePanels";

const CHOICES: ReadonlyArray<[keyof PlaybackPolicyDto, string, string]> = [
  ["remux", "Repackage videos for this browser", "Keeps the original picture and sound. Uses little processor time."],
  ["transcode", "Convert videos this browser cannot play", "Makes a smaller copy while you watch, up to 720p. Uses a lot of processor time."],
];

/** Which work the server may do so that a video plays in the browser. */
export function PlaybackPanel({ client }: { client: ApiClient }) {
  const settings = useResource(() => client.getPlaybackSettings());
  const op = useOperation();
  const { data } = settings;
  return <section className="panel"><h2>Video playback</h2>
    <ReadStatus {...settings} loading={!data && !settings.error} retry={settings.refresh}/>
    {data && <><ul className="member-list">{CHOICES.map(([key, label, detail]) => <li key={key} className="setting">
      <input id={"playback-choice-" + key} type="checkbox" checked={data.policy[key]} disabled={op.busy || !data.engine_available} aria-describedby={"playback-" + key}
        onChange={e => { const policy = { ...data.policy, [key]: e.target.checked };
          void op.run(async () => settings.setData(await client.savePlaybackSettings(policy))); }}/>
      <label htmlFor={"playback-choice-" + key}>{label}</label>
      <small id={"playback-" + key}>{detail}</small></li>)}</ul>
      <p className="muted"><small>{data.engine_detail}</small></p></>}
    {op.error && <p role="alert">{op.error}</p>}
  </section>;
}
