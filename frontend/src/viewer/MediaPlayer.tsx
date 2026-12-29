import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { ApiError, errorText, type ApiClient } from "../api";
import type { FileRowDto, PictureChoice, PictureSize, PlaybackPlanDto } from "../contracts";
import { FileMetadata, fileName, stopWhenGone } from "../components/FileDetails";
import { useReconnected } from "../components/connection";
import { PauseIcon, PlayIcon } from "../components/Icons";
import type { PlaybackPosition } from "./handoff";
import { bufferedAhead, formatTime, MAX_HOLD_MS, prefersDirect, resumeTarget, savedPicture, savePicture, smallerSize, StallTracker, STATUS_LABELS,
  supportedCodecs, type PlaybackStatus } from "./playback";
import { QualityMenu, SubtitleMenu } from "./PlayerMenus";
import { languageCode, trackLabel } from "./subtitles";
import { useSubtitles } from "./useSubtitles";

const SCRUB_DELAY_MS = 250;
const CUT_OFF_SECS = 3;
const REOPEN_AFTER_MS = 30_000;
const SETTLED_MS = 1_000;

export interface MediaPlayerProps {
  client: ApiClient;
  file: FileRowDto;
  initial?: PlaybackPosition;
  autoPlay?: boolean;
  onSessionCheck: () => void;
  onEnded?: () => void;
  /** Without them, the place that shows the player lists the details itself. */
  details?: boolean;
  /** Filled with a reader for the current position, for a handoff to another window. */
  position: RefObject<(() => PlaybackPosition | undefined) | null>;
}

export function MediaPlayer(props: MediaPlayerProps) {
  const { client, file } = props;
  if (props.details === false) return <div className="media-stage">{file.content_type === "photos" ? <PhotoStage {...props} /> : <VideoStage {...props} />}</div>;
  const playable = file.content_type === "photos" || file.content_type === "videos";
  return <div className="media-stage">
    {file.content_type === "photos" ? <PhotoStage {...props} /> : file.content_type === "videos" ? <VideoStage {...props} /> : null}
    {playable ? <details><summary>File details</summary><FileMetadata client={client} file={file} /></details> : <FileMetadata client={client} file={file} />}
  </div>;
}

function StatusLine({ status, note }: { status: PlaybackStatus; note?: string }) {
  return <p className="playback-status" data-status={status} role="status">
    {!(status === "unavailable" && note) && <strong>{STATUS_LABELS[status]}</strong>}{note && <span>{note}</span>}</p>;
}

/** Names the reason a picture did not load. The image element itself only reports that it failed. */
async function failureReason(client: ApiClient, file: FileRowDto): Promise<{ status: PlaybackStatus; note?: string }> {
  try {
    await client.checkMedia(file.file_id);
    return { status: "failed", note: "The file could not be displayed." };
  } catch (err) {
    if (err instanceof ApiError && err.status === 403) return { status: "blocked", note: err.message };
    return { status: "unavailable", note: err instanceof ApiError ? err.message : undefined };
  }
}

function PhotoStage({ client, file, onSessionCheck }: MediaPlayerProps) {
  const [attempt, setAttempt] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const [failure, setFailure] = useState<{ status: PlaybackStatus; note?: string } | null>(null);
  const live = useLive();
  const retry = () => { setFailure(null); setLoaded(false); setAttempt(n => n + 1); };
  useReconnected(() => { if (failure && failure.status !== "blocked") retry(); });
  if (failure) return <div role="alert" className="media-failure"><p>Media unavailable.</p><StatusLine {...failure} />
    <button type="button" onClick={retry}>Retry media</button></div>;
  return <>
    <img key={attempt} ref={stopWhenGone} src={client.mediaUrl(file.file_id)} alt={fileName(file)} onLoad={() => setLoaded(true)} onError={() => {
      setFailure({ status: "failed" });
      onSessionCheck();
      void failureReason(client, file).then(reason => { if (live.current) setFailure(reason); });
    }} />
    {!loaded && <StatusLine status="preparing" />}
  </>;
}

function useLive() {
  const live = useRef(true);
  useLayoutEffect(() => { live.current = true; return () => { live.current = false; }; }, []);
  return live;
}

type Source = { mode: "direct"; url: string } | { mode: "remux" | "transcode"; url: string; base: number; size: PictureSize | null };
/** `id` differs for every opening, so that opening the same address again loads it again. */
type OpenSource = Source & { id: number };
const isSize = (picture: PictureChoice): picture is PictureSize => picture !== "auto" && picture !== "original";

function VideoStage({ client, file, initial, autoPlay, onSessionCheck, onEnded, position }: MediaPlayerProps) {
  const [plan, setPlan] = useState<PlaybackPlanDto | null>(null);
  // A size chosen before applies to this video too, so the file itself is not opened first.
  const [startsDirect] = useState(() => prefersDirect(file.extension) && !isSize(savedPicture()));
  const [choice, setChoice] = useState(savedPicture);
  /** What the open stream was asked for. "Auto" becomes a size after a step down. */
  const picture = useRef<PictureChoice>(choice);
  const [stepped, setStepped] = useState<PictureSize | null>(null);
  const [mayStep, setMayStep] = useState(true);
  const [lookingAtVideo, setLookingAtVideo] = useState(false);
  const directHasFailed = useRef(false);
  const [source, setSource] = useState<OpenSource | null>(() =>
    startsDirect ? { mode: "direct", url: client.mediaUrl(file.file_id), id: 0 } : null);
  const openings = useRef(0);
  const open = useCallback((next: Source) => setSource({ ...next, id: ++openings.current }), []);
  const [status, setStatus] = useState<PlaybackStatus>("preparing");
  const [note, setNote] = useState("");
  const [struggling, setStruggling] = useState(false);
  const [target, setTarget] = useState<number | null>(null);
  const [now, setNow] = useState(initial?.time ?? 0);
  const [playing, setPlaying] = useState(false);
  const [busy, setBusy] = useState(false);
  const video = useRef<HTMLVideoElement>(null);
  const live = useLive();
  const wanted = useRef({ time: initial?.time ?? 0, playing: initial ? !initial.paused : !!autoPlay });
  const seekGeneration = useRef(0);
  const scrub = useRef<number>(undefined);
  const reopened = useRef<number | null>(null);
  const stalls = useRef(new StallTracker());
  const hold = useRef<number | null>(null);
  /** Seconds of video that arrived in each second of the last hold. */
  const fillRate = useRef<number | null>(null);
  /** Whether this source has played since it was opened or moved. Until then, waiting is not a stall. */
  const underway = useRef(false);
  const base = source && source.mode !== "direct" ? source.base : 0;
  const duration = plan?.duration_ms != null ? plan.duration_ms / 1000 : null;
  const current = useRef({ base, duration, source });
  current.current = { base, duration, source };

  const releaseHold = useCallback((play: boolean) => {
    if (hold.current === null) return;
    window.clearInterval(hold.current);
    hold.current = null;
    if (play) void video.current?.play()?.catch(() => { /* The browser may require a click first. */ });
  }, []);

  useLayoutEffect(() => {
    position.current = () => {
      const v = video.current;
      if (!v) return undefined;
      return { time: v.currentTime + current.current.base, paused: v.paused && hold.current === null, volume: v.volume, muted: v.muted };
    };
    return () => { position.current = null; };
  }, [position]);
  useEffect(() => () => {
    seekGeneration.current++;
    window.clearTimeout(scrub.current);
    if (hold.current !== null) window.clearInterval(hold.current);
  }, []);
  // Every source gets a new element, so carry the sound settings over to it.
  const sound = useRef({ volume: initial?.volume ?? 1, muted: initial?.muted ?? false });
  useLayoutEffect(() => { if (video.current) Object.assign(video.current, sound.current); }, [source]);

  const failed = status === "unsupported" || status === "unavailable" || status === "blocked" || status === "failed";
  // A removed element keeps its connection and asks for the rest of its stream, so make it let go.
  useLayoutEffect(() => {
    const v = video.current;
    if (!v || !source) return;
    // StrictMode replays this effect on the same element.
    if (!v.hasAttribute("src")) v.src = source.url;
    return () => { v.removeAttribute("src"); v.load(); };
  }, [source, failed]);

  const openGenerated = useCallback(async (mode: "remux" | "transcode", seconds: number, size: PictureSize | null) => {
    const generation = ++seekGeneration.current;
    releaseHold(false);
    setStatus(seconds > 0 ? "seeking" : "preparing"); setTarget(seconds);
    try {
      // A copied stream can only start on a keyframe, so ask where it will really begin.
      const actual = seconds > 0 ? (await client.planSeek(file.file_id, supportedCodecs(), Math.round(seconds * 1000), picture.current)).actual_ms / 1000 : 0;
      if (generation !== seekGeneration.current || !live.current) return;
      open({ mode, size, base: actual, url: client.playbackStreamUrl(file.file_id, supportedCodecs(), Math.round(actual * 1000), picture.current) });
    } catch (err) {
      if (generation !== seekGeneration.current || !live.current) return;
      setTarget(null); setStatus("failed"); setNote(errorText(err, "Could not move to that position."));
    }
  }, [client, file.file_id, live, open, releaseHold]);

  const choosePlan = useCallback(async (directFailed: boolean) => {
    const generation = ++seekGeneration.current;
    directHasFailed.current ||= directFailed;
    setBusy(true);
    try {
      const ask = () => client.getPlaybackPlan(file.file_id, supportedCodecs(), directHasFailed.current, picture.current);
      let next = await ask();
      if (generation === seekGeneration.current && next.status === "unsupported" && picture.current !== "auto") {
        // The choice was made for another video, or conversion was switched off since.
        picture.current = "auto";
        if (live.current) { setChoice("auto"); setStepped(null); }
        next = await ask();
      }
      if (generation !== seekGeneration.current || !live.current) return;
      setPlan(next); setNote(next.reason ?? "");
      if (next.status !== "ready") { setSource(null); setStatus(next.status); return; }
      const { source: active } = current.current;
      // The choice may lead to what is playing already.
      if (active && active.mode === next.mode && (active.mode === "direct" || active.size === next.converted_to)) {
        setTarget(null); setStatus(video.current?.paused === false ? "playing" : "paused");
        return;
      }
      if (next.mode === "direct") open({ mode: "direct", url: client.mediaUrl(file.file_id) });
      else void openGenerated(next.mode, wanted.current.time, next.converted_to);
    } catch (err) {
      if (generation !== seekGeneration.current || !live.current) return;
      setSource(null);
      setStatus(err instanceof ApiError && err.status === 403 ? "blocked" : "unavailable");
      setNote(err instanceof ApiError ? err.message : "");
    } finally { if (live.current) setBusy(false); }
  }, [client, file.file_id, live, open, openGenerated]);
  useEffect(() => { if (!startsDirect) void choosePlan(false); }, [choosePlan, startsDirect]);

  function show(next: PictureChoice) {
    const v = video.current;
    if (v && !v.paused) wanted.current.playing = true;
    picture.current = next;
    stalls.current.reset(); fillRate.current = null; setStruggling(false);
    void choosePlan(false);
  }
  function chooseQuality(next: PictureChoice) {
    savePicture(next); setChoice(next); setStepped(null);
    show(next);
  }
  /** After repeated stalls: a smaller picture helps when the whole video is on the server, but not when that still fetches it. */
  async function stepDown() {
    const { source: active } = current.current;
    if (choice !== "auto" || !mayStep || !active) { setStruggling(true); return; }
    try {
      let now = plan;
      if (active.mode === "direct") {
        if (!(await client.getSubtitles(file.file_id)).local) { if (live.current) setStruggling(true); return; }
        now = await client.getPlaybackPlan(file.file_id, supportedCodecs());
      }
      if (!live.current || current.current.source !== active) return;
      setPlan(now);
      const smaller = now?.transcode_enabled ? smallerSize(now.sizes, active.mode === "direct" ? null : active.size) : null;
      if (!smaller) { setStruggling(true); return; }
      setStepped(smaller); show(smaller);
    } catch { if (live.current) setStruggling(true); }
  }
  /** The menu needs to know the picture. A video that plays directly has not been looked at. */
  async function lookAtVideo() {
    if (plan || lookingAtVideo) return;
    setLookingAtVideo(true);
    try {
      const next = await client.getPlaybackPlan(file.file_id, supportedCodecs());
      if (live.current) setPlan(known => known ?? next);
    } catch { /* The menu keeps the choices that need no look. */ } finally { if (live.current) setLookingAtVideo(false); }
  }
  const subtitles = useSubtitles(client, file.file_id, !!source);
  const subtitleStart = source && source.mode !== "direct" ? Math.round(source.base * 1000) : 0;

  function startHold() {
    const v = video.current;
    if (!v || !underway.current || hold.current !== null || v.seeking || v.ended) return;
    if (stalls.current.record(performance.now(), fillRate.current !== null && fillRate.current < 1)) void stepDown();
    v.pause();
    const since = performance.now();
    const from = bufferedAhead(v.buffered, v.currentTime);
    let last = { ahead: from, at: since };
    const check = () => {
      const ahead = bufferedAhead(v.buffered, v.currentTime);
      const elapsed = performance.now() - since;
      const total = Number.isFinite(v.duration) ? v.duration : current.current.duration === null ? Infinity : current.current.duration - current.current.base;
      const rate = elapsed > 500 ? (ahead - from) / (elapsed / 1000) : null;
      if (rate !== null) fillRate.current = rate;
      if (ahead > last.ahead) last = { ahead, at: performance.now() };
      // A paused player may stop loading before the target. It says that it has enough, so believe it.
      const settled = v.readyState === HTMLMediaElement.HAVE_ENOUGH_DATA && performance.now() - last.at > SETTLED_MS;
      if (settled || ahead >= resumeTarget(rate, Math.max(0, total - v.currentTime - 0.5)) || elapsed >= MAX_HOLD_MS) releaseHold(true);
    };
    hold.current = window.setInterval(check, 250);
    setStatus("buffering");
  }

  function seekGenerated(seconds: number) {
    const v = video.current;
    const { source: active, base: from } = current.current;
    if (!active || active.mode === "direct") return;
    const bounded = Math.max(0, duration === null ? seconds : Math.min(seconds, Math.max(0, duration - 1)));
    wanted.current.time = bounded;
    // Reuse what this stream already holds before asking for a new one.
    if (v && bounded >= from && bufferedAhead(v.buffered, bounded - from) > 0) {
      // An answer to an earlier seek must not take over any more.
      seekGeneration.current++;
      window.clearTimeout(scrub.current); setTarget(null); v.currentTime = bounded - from; return;
    }
    if (v && !v.paused) wanted.current.playing = true;
    setTarget(bounded); setStatus("seeking");
    window.clearTimeout(scrub.current);
    scrub.current = window.setTimeout(() => void openGenerated(active.mode, bounded, active.size), SCRUB_DELAY_MS);
  }

  /** Continues a generated stream that stopped, once in a while. A stream that keeps stopping has failed. */
  function reopen() {
    const active = current.current.source;
    const at = performance.now();
    if (active && active.mode !== "direct" && (reopened.current === null || at - reopened.current > REOPEN_AFTER_MS)) {
      reopened.current = at;
      void openGenerated(active.mode, wanted.current.time, active.size);
    } else { setStatus("failed"); setNote("The converted stream stopped. Retry, or download the file."); }
  }

  const canConvert = plan?.transcode_available && !plan.transcode_enabled;
  async function allowConversion() {
    setBusy(true);
    try {
      const settings = await client.getPlaybackSettings();
      await client.savePlaybackSettings({ ...settings.policy, transcode: true });
      if (!live.current) return;
      setStruggling(false);
      if (source && !failed) {
        // The video plays, so only offer the sizes now.
        setPlan(known => known && { ...known, transcode_enabled: true }); setBusy(false);
      } else { setStatus("preparing"); void choosePlan(true); }
    } catch (err) {
      if (live.current) { setNote(errorText(err, "Could not turn on conversion.")); setBusy(false); }
    }
  }
  function retry() {
    setStatus("preparing"); setNote("");
    if (startsDirect && !plan) open({ mode: "direct", url: client.mediaUrl(file.file_id) });
    else { setSource(null); void choosePlan(!!plan); }
  }
  useReconnected(() => {
    if (!failed || status === "blocked" || busy) return;
    // The outage stopped the file, so nothing is known against playing it as it is.
    directHasFailed.current = false;
    setStatus("preparing"); setNote(""); setSource(null);
    void choosePlan(false);
  });
  const menus = subtitles.list && subtitles.list.inside !== "not_installed" && <>
    <SubtitleMenu list={subtitles.list} looking={subtitles.looking} selected={subtitles.selected} state={subtitles.state}
      onSelect={subtitles.select} onOpen={subtitles.open} />
    <QualityMenu plan={plan} looking={lookingAtVideo} choice={choice} current={source && source.mode !== "direct" ? source.size : null} busy={busy}
      onChoose={chooseQuality} onOpen={() => void lookAtVideo()} onAllow={() => void allowConversion()} /></>;
  const offerConversion = struggling && choice === "auto" && mayStep && !!plan?.sizes.length && !plan.transcode_enabled;
  return <div className="video-player">
    {source && !failed && <video ref={video} key={source.id} src={source.url} poster={client.storedThumbnailUrl(file.file_id, 512, false)} aria-label={fileName(file)} preload={source.mode === "direct" ? "metadata" : "auto"}
      controls={source.mode === "direct"} playsInline
      onLoadedMetadata={e => {
        const v = e.currentTarget;
        underway.current = false;
        if (source.mode === "direct" && wanted.current.time > 0) v.currentTime = wanted.current.time;
        setStatus(v.paused ? "paused" : "playing");
        if (wanted.current.playing) void v.play()?.catch(() => { /* The browser may require a click first. */ });
      }}
      onLoadedData={e => { setTarget(null); setNow(e.currentTarget.currentTime + base); }}
      onTimeUpdate={e => { const time = e.currentTarget.currentTime + base; if (target === null) { wanted.current.time = time; setNow(time); } }}
      onSeeking={() => { underway.current = false; setStatus("seeking"); }}
      onSeeked={e => { setNow(e.currentTarget.currentTime + base); setStatus(e.currentTarget.paused ? "paused" : "playing"); }}
      onPlaying={() => { underway.current = true; releaseHold(false); setTarget(null); setPlaying(true); setStatus("playing"); wanted.current.playing = true; }}
      onPause={e => {
        setPlaying(false);
        if (hold.current !== null) return;
        setStatus("paused");
        // The browser also pauses at the end, before it says so, and a stream that was cut off goes on after that.
        if (!e.currentTarget.ended) wanted.current.playing = false;
      }}
      onWaiting={startHold}
      onVolumeChange={e => { sound.current = { volume: e.currentTarget.volume, muted: e.currentTarget.muted }; }}
      onEnded={e => {
        releaseHold(false);
        // A generated stream has no length of its own, so an early end means that it was cut off.
        if (source.mode !== "direct" && duration !== null && e.currentTarget.currentTime + base < duration - CUT_OFF_SECS) reopen();
        else { setStatus("paused"); wanted.current.playing = false; onEnded?.(); }
      }}
      onError={() => {
        releaseHold(false); onSessionCheck();
        if (source.mode === "direct") { setStatus("preparing"); void choosePlan(true); }
        else reopen();
      }}>
      {subtitles.track && <SubtitleTrack key={subtitles.track.id + ":" + subtitleStart} url={client.subtitleUrl(file.file_id, subtitles.track.id, subtitleStart)}
        label={trackLabel(subtitles.track)} language={languageCode(subtitles.track.language)} onState={subtitles.setState} />}
    </video>}
    {source && !failed && source.mode !== "direct" && <GeneratedControls {...{ playing, now: target ?? now, duration }}
      onToggle={() => {
        const v = video.current;
        if (!v) return;
        releaseHold(false);
        if (v.paused) void v.play()?.catch(() => {}); else v.pause();
      }} onSeek={seekGenerated} video={video}>{menus}</GeneratedControls>}
    {source?.mode === "direct" && !failed && menus && <div className="player-options">{menus}</div>}
    {failed ? <div role="alert" className="media-failure"><p>Media unavailable.</p>
      <p>{!(status === "unavailable" && note) && <strong>{STATUS_LABELS[status]}{note && " · "}</strong>}{note}</p>
      <div className="row-inline"><button type="button" disabled={busy} onClick={retry}>Retry media</button>
        {status === "unsupported" && canConvert && <button type="button" className="primary-btn" disabled={busy} onClick={allowConversion}>Allow video conversion</button>}</div>
    </div> : <StatusLine status={status} note={status === "seeking" && target !== null ? "Moving to " + formatTime(target) : undefined} />}
    {stepped && !struggling && !failed && <p className="playback-notice" role="status">Switched to {stepped} because the video kept stopping.
      <button type="button" onClick={() => { setMayStep(false); setStepped(null); show("auto"); }}>Go back</button></p>}
    {struggling && !failed && <p className="playback-notice" role="status">{offerConversion
      ? "The video keeps stopping. A smaller picture may help, but converting videos is off."
      : "This source is slower than the video. You can wait, or download the file and watch it afterwards."}
      {offerConversion && <button type="button" disabled={busy} onClick={() => void allowConversion()}>Allow video conversion</button>}
      <button type="button" onClick={() => { stalls.current.reset(); setStruggling(false); }}>Dismiss</button></p>}
    {source && <details><summary>Playback details</summary><dl className="stat-grid">{[
      ["Method", source.mode === "direct" ? "Direct" : source.mode === "remux" ? "Repackaged, not re-encoded" : "Converted while playing"],
      ["Container", plan?.container], ["Video", plan?.video_codec], ["Audio", plan?.audio_codec],
      ["Converted to", source.mode === "direct" ? null : source.size],
      ["Size", plan?.width && plan.height ? `${plan.width} × ${plan.height}` : null],
    ].map(([label, value]) => value && <div className="stat-row" key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl></details>}
  </div>;
}

function GeneratedControls({ playing, now, duration, onToggle, onSeek, video, children }: {
  playing: boolean; now: number; duration: number | null; onToggle: () => void; onSeek: (seconds: number) => void;
  video: RefObject<HTMLVideoElement | null>; children?: ReactNode;
}) {
  const [volume, setVolume] = useState(() => video.current?.volume ?? 1);
  const seekNote = useId();
  return <div className="generated-controls" role="group" aria-label="Playback controls">
    <button type="button" className="icon-button" aria-label={playing ? "Pause" : "Play"} onClick={onToggle}>{playing ? <PauseIcon /> : <PlayIcon />}</button>
    <span className="playback-time">{formatTime(now)} / {formatTime(duration)}</span>
    <input type="range" className="grow" aria-label="Seek" min={0} max={duration ?? 0} step={1} disabled={duration === null}
      aria-valuetext={formatTime(now)} aria-describedby={duration === null ? seekNote : undefined}
      value={Math.min(now, duration ?? 0)} onChange={e => onSeek(e.target.valueAsNumber)} />
    {duration === null && <small id={seekNote}>The length is unknown, so seeking is off.</small>}
    <input type="range" aria-label="Volume" min={0} max={1} step={0.05} value={volume} onChange={e => {
      const next = e.target.valueAsNumber;
      setVolume(next);
      if (video.current) { video.current.volume = next; video.current.muted = next === 0; }
    }} />
    {children && <div className="player-options">{children}</div>}
  </div>;
}

/** React does not report whether a track could be read, and a track shows nothing until its mode says so. */
function SubtitleTrack({ url, label, language, onState }: {
  url: string; label: string; language: string | null; onState: (state: "loading" | "shown" | "failed") => void;
}) {
  const track = useRef<HTMLTrackElement>(null);
  useLayoutEffect(() => {
    const element = track.current!;
    const loaded = () => onState("shown");
    const failed = () => onState("failed");
    onState("loading");
    element.addEventListener("load", loaded);
    element.addEventListener("error", failed);
    if (element.track) element.track.mode = "showing";
    return () => { element.removeEventListener("load", loaded); element.removeEventListener("error", failed); };
  }, [onState]);
  return <track ref={track} kind="subtitles" src={url} label={label} srcLang={language ?? undefined} />;
}
