import { act, createRef, type RefObject } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { PlaybackPlanDto, SubtitleListDto, SubtitleTrackDto } from "../contracts";
import { noSubtitles, playbackPlan, playbackSettings, videoFile } from "../test-fixtures";
import { HANDOFF_LEASE_MS, newViewerId, viewerIdFromLocation, viewerUrl, type PlaybackPosition, type ViewerMessage, type ViewerState } from "./handoff";
import { MediaPlayer } from "./MediaPlayer";
import { BUFFER_HIGH_SECS, BUFFER_TARGET_SECS, bufferedAhead, formatTime, prefersDirect, resumeTarget, smallerSize, StallTracker } from "./playback";
import { languageCode, trackFor, trackLabel } from "./subtitles";
import { useDetachedWindows } from "./useDetachedWindows";

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
  vi.spyOn(HTMLMediaElement.prototype, "canPlayType").mockReturnValue("probably");
  localStorage.clear(); sessionStorage.clear();
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const wait = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const video = () => host.querySelector("video")!;
const streamStart = () => new URL(video().src).searchParams.get("start_ms");
const fire = (name: string) => act(async () => { video().dispatchEvent(new Event(name)); });
function drag(seconds: number) {
  const slider = host.querySelector<HTMLInputElement>('[aria-label="Seek"]')!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(slider, String(seconds));
    slider.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function play(plan: Partial<PlaybackPlanDto> = {}, file = videoFile, subtitles: SubtitleListDto = noSubtitles) {
  const client = new ApiClient();
  vi.spyOn(client, "getFile").mockResolvedValue(file);
  const getPlan = vi.spyOn(client, "getPlaybackPlan").mockResolvedValue({ ...playbackPlan, ...plan });
  const seek = vi.spyOn(client, "planSeek").mockImplementation(async (_id, _codecs, at) => ({ requested_ms: at, actual_ms: at - at % 2000 }));
  const getSubtitles = vi.spyOn(client, "getSubtitles").mockResolvedValue(subtitles);
  const position = createRef() as RefObject<(() => PlaybackPosition | undefined) | null>;
  const onEnded = vi.fn();
  await act(async () => root.render(<MediaPlayer client={client} file={file} onSessionCheck={() => {}} position={position} onEnded={onEnded} />));
  return { client, getPlan, seek, position, onEnded, getSubtitles };
}

describe("buffer rules (MRC-021)", () => {
  const ranges = (...list: [number, number][]) => ({ length: list.length, start: (i: number) => list[i][0], end: (i: number) => list[i][1] });
  it("counts only what plays without a gap", () => {
    expect(bufferedAhead(ranges([0, 5], [8, 30]), 2)).toBe(3);
    expect(bufferedAhead(ranges([0, 5], [8, 30]), 6)).toBe(0);
  });
  it("waits longer for a slow source, within the high mark and the time left", () => {
    expect(resumeTarget(null, 600)).toBe(BUFFER_TARGET_SECS);
    expect(resumeTarget(2, 600)).toBe(BUFFER_TARGET_SECS);
    expect(resumeTarget(0.5, 600)).toBe(BUFFER_HIGH_SECS);
    expect(resumeTarget(0.5, 3)).toBe(3);
  });
  it("speaks up only after repeated stalls", () => {
    const stalls = new StallTracker();
    expect([0, 1000, 2000].map(at => stalls.record(at))).toEqual([false, false, true]);
    expect(stalls.record(200_000)).toBe(false);
    expect(stalls.record(201_000, true)).toBe(true);
  });
  it("formats unknown and long times", () => {
    expect([null, 65, 3661].map(formatTime)).toEqual(["–:––", "1:05", "1:01:01"]);
    expect([".MP4", "mkv", null].map(prefersDirect)).toEqual([true, false, true]);
  });
});

describe("generated streams (MRC-020, MRC-022)", () => {
  it("asks for one seek after a scrub and shows where it really starts", async () => {
    const { seek } = await play();
    expect(streamStart()).toBe("0");
    drag(10); drag(20); drag(31);
    expect(host.textContent).toContain("Moving to 0:31");
    await wait(300);
    expect(seek.mock.calls.map(call => call[2])).toEqual([31_000]);
    expect(streamStart()).toBe("30000");
    await fire("loadeddata"); await fire("timeupdate");
    expect(host.querySelector(".playback-time")!.textContent).toBe("0:30 / 1:00");
  });
  it("ignores the answer to a seek that was overtaken", async () => {
    const { seek } = await play();
    let answer!: (value: { requested_ms: number; actual_ms: number }) => void;
    seek.mockImplementationOnce(() => new Promise(resolve => { answer = resolve; }));
    drag(10); await wait(300);
    drag(41); await wait(300);
    await act(async () => answer({ requested_ms: 10_000, actual_ms: 10_000 }));
    expect(streamStart()).toBe("40000");
  });
  it("ignores the answer to a far seek after moving back to what is loaded", async () => {
    const { seek } = await play();
    let answer!: (value: { requested_ms: number; actual_ms: number }) => void;
    seek.mockImplementationOnce(() => new Promise(resolve => { answer = resolve; }));
    drag(41); await wait(300);
    Object.defineProperty(video(), "buffered", { value: { length: 1, start: () => 0, end: () => 15 }, configurable: true });
    drag(10);
    await act(async () => answer({ requested_ms: 41_000, actual_ms: 40_000 }));
    expect(streamStart()).toBe("0");
    expect(video().currentTime).toBe(10);
  });
  it("plays on after a cut-off, though the browser pauses at the end first", async () => {
    await play();
    const started = vi.mocked(HTMLMediaElement.prototype.play);
    Object.defineProperty(video(), "currentTime", { value: 20, configurable: true });
    await fire("loadeddata"); await fire("playing"); await fire("timeupdate");
    Object.defineProperty(video(), "ended", { value: true, configurable: true });
    await fire("pause"); await fire("ended");
    started.mockClear();
    await fire("loadedmetadata");
    expect(started).toHaveBeenCalled();
    await fire("playing"); await fire("pause");
    drag(41); await wait(300);
    started.mockClear();
    await fire("loadedmetadata");
    expect(started).not.toHaveBeenCalled();
  });
  it("switches seeking off when the length is unknown", async () => {
    await play({ duration_ms: null });
    expect(host.querySelector<HTMLInputElement>('[aria-label="Seek"]')!.disabled).toBe(true);
    expect(host.textContent).toContain("The length is unknown, so seeking is off.");
  });
  it("continues a stream that was cut off once, and then reports it", async () => {
    const { onEnded, seek } = await play();
    Object.defineProperty(video(), "currentTime", { value: 20, configurable: true });
    await fire("loadeddata"); await fire("timeupdate"); await fire("ended");
    expect(seek.mock.calls.at(-1)![2]).toBe(20_000);
    expect(streamStart()).toBe("20000");
    await fire("error");
    expect(host.querySelector('[role="alert"]')!.textContent).toContain("The converted stream stopped");
    expect(onEnded).not.toHaveBeenCalled();
  });
  it("makes the old element let go of its stream when another opens or the player closes", async () => {
    await play();
    const load = vi.mocked(HTMLMediaElement.prototype.load);
    const first = video();
    drag(31); await wait(300);
    const second = video();
    expect(second).not.toBe(first);
    expect(first.hasAttribute("src")).toBe(false);
    expect(load.mock.contexts).toEqual([first]);
    expect(streamStart()).toBe("30000");
    act(() => root.render(null));
    expect(second.hasAttribute("src")).toBe(false);
    expect(load.mock.contexts).toEqual([first, second]);
  });
  it("loads the same position again after an error and on retry", async () => {
    await play();
    const first = video();
    await fire("error");
    const second = video();
    expect(second).not.toBe(first);
    expect(streamStart()).toBe("0");
    await fire("error");
    expect(host.querySelector("video")).toBeNull();
    const retry = Array.from(host.querySelectorAll("button")).find(b => b.textContent === "Retry media")!;
    await act(async () => retry.click());
    expect(video()).not.toBe(second);
    expect(streamStart()).toBe("0");
  });
  it("holds playback after a stall, and not while a new position is opening (MRC-021)", async () => {
    await play();
    const pause = vi.mocked(HTMLMediaElement.prototype.pause);
    await fire("waiting");
    expect(pause).not.toHaveBeenCalled();
    await fire("playing"); await fire("waiting");
    expect(pause).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("Buffering");
    const resume = vi.mocked(HTMLMediaElement.prototype.play);
    resume.mockClear();
    await wait(3_000);
    expect(resume).not.toHaveBeenCalled();
    Object.defineProperty(video(), "readyState", { value: HTMLMediaElement.HAVE_ENOUGH_DATA, configurable: true });
    await wait(500);
    expect(resume).toHaveBeenCalledTimes(1);
  });
  it("offers conversion, and turns it on only when asked", async () => {
    const { client, getPlan } = await play({ status: "unsupported", mode: "transcode", transcode_available: true, reason: "Has to be converted." });
    vi.spyOn(client, "getPlaybackSettings").mockResolvedValue(playbackSettings);
    const save = vi.spyOn(client, "savePlaybackSettings").mockResolvedValue(playbackSettings);
    expect(save).not.toHaveBeenCalled();
    getPlan.mockResolvedValue({ ...playbackPlan, mode: "transcode", transcode_available: true, transcode_enabled: true });
    const allow = Array.from(host.querySelectorAll("button")).find(b => b.textContent === "Allow video conversion")!;
    await act(async () => allow.click());
    expect(save).toHaveBeenCalledWith({ remux: true, transcode: true });
    expect(video().src).toContain("/playback/9/stream");
  });
  it("tries the file itself first when the browser usually plays it", async () => {
    const { getPlan } = await play({}, { ...videoFile, extension: "mp4" });
    expect(video().src).toContain("/api/v1/media/9");
    expect(getPlan).not.toHaveBeenCalled();
    await fire("error");
    expect(getPlan.mock.calls[0][2]).toBe(true);
    expect(video().src).toContain("/playback/9/stream");
  });
});

const menu = (label: string) => host.querySelector(`[role="menu"][aria-label="${label}"]`)!;
const items = (label: string) => Array.from(menu(label).querySelectorAll<HTMLElement>('[role="menuitemradio"]'));
const item = (label: string, text: string) => items(label).find(i => i.textContent!.startsWith(text))!;
const choose = (label: string, text: string) => act(async () => item(label, text).click());
const checked = (label: string) => items(label).find(i => i.ariaChecked === "true")!.textContent;
const openMenu = (label: string) => act(async () => {
  // jsdom hides a popover, but cannot open one. Hidden elements take no focus.
  menu(label).removeAttribute("popover");
  menu(label).dispatchEvent(Object.assign(new Event("toggle"), { newState: "open" }));
});
const track = (id: string, more: Partial<SubtitleTrackDto> = {}): SubtitleTrackDto =>
  ({ id, language: null, title: null, default: false, forced: false, file: null, playable: true, ...more });

describe("subtitles (MRC-020)", () => {
  const tracks = [track("s2", { language: "eng" }), track("s3", { language: "ger", title: "Full" }), track("s4", { language: "eng", playable: false }),
    track("f7", { language: "nl", file: "holiday.nl.srt" })];
  const subtitles: SubtitleListDto = { inside: "ready", local: true, tracks };
  const shown = () => host.querySelector("track")?.getAttribute("src") ?? null;
  it("names and compares languages from any code", () => {
    expect(tracks.map(trackLabel)).toEqual(["English", "German, Full", "English", "From file: holiday.nl.srt"]);
    expect([trackLabel(track("s1", { forced: true })), trackLabel(track("s1", { title: "Songs" }))]).toEqual(["Track 1, forced", "Songs"]);
    expect(["eng", "en-US", "ger", "deu", "fre", null, "!"].map(languageCode)).toEqual(["en", "en", "de", "de", "fr", null, null]);
    expect(trackFor([track("s1", { language: "en", forced: true }), track("s2", { language: "eng" })], "en")!.id).toBe("s2");
    expect(trackFor([track("s1", { language: "en", playable: false })], "en")).toBeNull();
  });
  it("shows the chosen track, and moves it with the stream", async () => {
    await play({}, videoFile, subtitles);
    expect(shown()).toBeNull();
    expect(checked("Subtitles")).toBe("Off");
    await choose("Subtitles", "German");
    expect(shown()).toBe("/api/v1/playback/9/subtitles/s3.vtt?start_ms=0");
    expect(item("Subtitles", "German").textContent).toContain("Reading subtitles…");
    await act(async () => host.querySelector("track")!.dispatchEvent(new Event("load")));
    expect(item("Subtitles", "German").textContent).toBe("German, Full");
    drag(31); await wait(300);
    expect(shown()).toBe("/api/v1/playback/9/subtitles/s3.vtt?start_ms=30000");
    await act(async () => host.querySelector("track")!.dispatchEvent(new Event("error")));
    expect(item("Subtitles", "German").textContent).toContain("Couldn't read this track.");
    await choose("Subtitles", "Off");
    expect(shown()).toBeNull();
  });
  it("lists picture subtitles but does not choose them", async () => {
    await play({}, videoFile, { ...subtitles, tracks: [tracks[2]] });
    expect(item("Subtitles", "English").textContent).toContain("Picture subtitles can't be shown.");
    await choose("Subtitles", "English");
    expect(shown()).toBeNull();
  });
  it("chooses the last language again, until it is turned off", async () => {
    await play({}, videoFile, subtitles);
    await choose("Subtitles", "German");
    act(() => root.unmount()); root = createRoot(host);
    await play({}, videoFile, { ...subtitles, tracks: [track("s5", { language: "deu" })] });
    expect(shown()).toContain("/s5.vtt");
    await choose("Subtitles", "Off");
    act(() => root.unmount()); root = createRoot(host);
    await play({}, videoFile, subtitles);
    expect(shown()).toBeNull();
  });
  it("downloads a video to look inside it only when the menu opens", async () => {
    const { getSubtitles } = await play({}, { ...videoFile, extension: "mp4" }, { inside: "fetch", local: false, tracks: [] });
    expect(getSubtitles.mock.calls).toEqual([["9", false]]);
    getSubtitles.mockResolvedValue(subtitles);
    await openMenu("Subtitles");
    expect(getSubtitles.mock.calls.at(-1)).toEqual(["9", true]);
    expect(items("Subtitles")).toHaveLength(5);
  });
  it("says why there are none, and shows no menu without the converter", async () => {
    const { getSubtitles } = await play({}, videoFile, { inside: "too_large", local: false, tracks: [] });
    expect(menu("Subtitles").textContent).toContain("Download the video to use its subtitles.");
    act(() => root.unmount()); root = createRoot(host);
    await play({}, videoFile, { inside: "not_installed", local: false, tracks: [] });
    expect(menu("Subtitles")).toBeNull();
    expect(getSubtitles).toHaveBeenCalled();
  });
});

describe("picture quality (MRC-021, AID-025)", () => {
  const sizes: PlaybackPlanDto["sizes"] = ["720p", "480p", "360p"];
  const quality = () => new URL(video().src).searchParams.get("quality");
  /** Three stalls while the video plays, which is what a connection that is too slow looks like. */
  async function stall() {
    for (let i = 0; i < 3; i++) {
      await fire("playing"); await fire("waiting"); await fire("playing");
    }
  }
  /** Plans as the server makes them for a video that plays without conversion. */
  async function playSized(enabled: boolean, file = videoFile, subtitles = noSubtitles) {
    const base = { ...playbackPlan, sizes, transcode_enabled: enabled, mode: file.extension === "mp4" ? "direct" as const : "remux" as const };
    const player = await play(base, file, subtitles);
    player.getPlan.mockImplementation(async (_id, _codecs, _failed, picture = "auto") => picture === "auto" || picture === "original" ? base :
      enabled ? { ...base, mode: "transcode", converted_to: picture } : { ...base, status: "unsupported", mode: "transcode" });
    return player;
  }
  it("steps down one size at a time", () => {
    expect([null, "720p", "480p", "360p"].map(size => smallerSize(sizes, size as never))).toEqual(["720p", "480p", "360p", null]);
    expect(smallerSize([], null)).toBeNull();
  });
  it("converts to the chosen size at the current position, and keeps it for the session", async () => {
    const { seek } = await playSized(true);
    Object.defineProperty(video(), "currentTime", { value: 20, configurable: true });
    await fire("loadeddata"); await fire("timeupdate");
    await choose("Quality", "480p");
    expect(seek.mock.calls.at(-1)).toEqual(["9", expect.anything(), 20_000, "480p"]);
    expect([quality(), streamStart()]).toEqual(["480p", "20000"]);
    drag(41); await wait(300);
    expect([quality(), streamStart()]).toEqual(["480p", "40000"]);
    act(() => root.unmount()); root = createRoot(host);
    const { getPlan } = await play({ sizes, mode: "transcode", converted_to: "480p", transcode_enabled: true }, { ...videoFile, extension: "mp4" });
    expect(getPlan.mock.calls[0][3]).toBe("480p");
    expect(quality()).toBe("480p");
    await stall();
    expect(quality()).toBe("480p");
    expect(host.textContent).toContain("This source is slower than the video.");
  });
  it("keeps the open stream when the choice changes nothing", async () => {
    await playSized(true);
    const before = video();
    await choose("Quality", "Original");
    expect(video()).toBe(before);
    expect(checked("Quality")).toBe("Original");
  });
  it("does not convert while that is off, and offers to allow it", async () => {
    const { client } = await playSized(false);
    vi.spyOn(client, "getPlaybackSettings").mockResolvedValue(playbackSettings);
    const save = vi.spyOn(client, "savePlaybackSettings").mockResolvedValue(playbackSettings);
    await choose("Quality", "480p");
    expect(quality()).toBe("auto");
    await stall();
    expect(host.textContent).toContain("A smaller picture may help, but converting videos is off.");
    const before = video();
    const allow = Array.from(host.querySelectorAll<HTMLElement>(".playback-notice button")).find(b => b.textContent === "Allow video conversion")!;
    await act(async () => allow.click());
    expect(save).toHaveBeenCalledWith({ remux: true, transcode: true });
    expect(video()).toBe(before);
    expect(item("Quality", "480p").ariaDisabled).toBeNull();
  });
  it("falls back when a remembered choice does not fit this video", async () => {
    sessionStorage.setItem("bindiggity.picture", "original");
    const { getPlan } = await play({ status: "unsupported", original_plays: false }, videoFile);
    expect(getPlan.mock.calls.map(call => call[3])).toEqual(["original", "auto"]);
  });
  it("steps down after repeated stalls, says so, and goes back", async () => {
    await playSized(true);
    await stall();
    expect(quality()).toBe("720p");
    expect(host.textContent).toContain("Switched to 720p because the video kept stopping.");
    await stall();
    expect(quality()).toBe("480p");
    expect(checked("Quality")).toContain("Auto");
    const back = Array.from(host.querySelectorAll("button")).find(b => b.textContent === "Go back")!;
    await act(async () => back.click());
    expect(quality()).toBe("auto");
    await stall();
    expect(quality()).toBe("auto");
  });
  it("does not step down when the video itself still has to be fetched", async () => {
    const mp4 = { ...videoFile, extension: "mp4" };
    const { getSubtitles } = await playSized(true, mp4, { inside: "too_large", local: false, tracks: [] });
    await stall();
    expect(video().src).toContain("/api/v1/media/9");
    expect(host.textContent).toContain("This source is slower than the video.");
    getSubtitles.mockResolvedValue(noSubtitles);
    await act(async () => Array.from(host.querySelectorAll("button")).find(b => b.textContent === "Dismiss")!.click());
    await stall();
    expect(quality()).toBe("720p");
  });
  it("moves in the menu with the arrow keys", async () => {
    await playSized(true);
    await openMenu("Quality");
    expect(document.activeElement).toBe(item("Quality", "Auto"));
    const press = (key: string) => act(async () => {
      document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    });
    await press("ArrowDown");
    expect(document.activeElement).toBe(item("Quality", "Original"));
    await press("End");
    expect(document.activeElement).toBe(item("Quality", "360p"));
    await press("ArrowDown");
    expect(document.activeElement).toBe(item("Quality", "Auto"));
  });
  it("keeps the volume when another stream opens", async () => {
    await play();
    video().volume = 0.25;
    await fire("volumechange");
    drag(31); await wait(300);
    expect(video().volume).toBe(0.25);
  });
});

describe("separate windows (MRC-023)", () => {
  const state: ViewerState = { sequence: [videoFile], index: 0, end: "stop" };
  class Channel {
    static open = new Set<Channel>();
    onmessage: ((event: { data: ViewerMessage }) => void) | null = null;
    sent: ViewerMessage[] = [];
    constructor() { Channel.open.add(this); }
    postMessage(message: ViewerMessage) { this.sent.push(message); }
    close() { Channel.open.delete(this); }
  }
  function mount() {
    vi.stubGlobal("BroadcastChannel", Channel);
    const child = { close: vi.fn() };
    const open = vi.spyOn(window, "open").mockReturnValue(child as unknown as Window);
    const handlers = { onAdopted: vi.fn(), onReturned: vi.fn(), onProtect: vi.fn(), onViewJob: vi.fn(), onRefresh: vi.fn() };
    let detach!: (state: ViewerState) => Promise<boolean>;
    function Host() { detach = useDetachedWindows(handlers); return null; }
    act(() => root.render(<Host />));
    const channel = [...Channel.open].at(-1)!;
    return { child, open, handlers, detach: (s: ViewerState) => detach(s), channel, receive: (data: ViewerMessage) => channel.onmessage!({ data }) };
  }
  it("puts only a random id in the address", () => {
    const id = newViewerId();
    expect(viewerIdFromLocation(new URL(viewerUrl(id), "http://localhost"))).toBe(id);
    expect(viewerIdFromLocation({ pathname: "/", hash: "" })).toBeNull();
    expect(viewerIdFromLocation({ pathname: "/viewer", hash: "#x" })).toBe("");
  });
  it("keeps the main viewer until the new window has taken over, and takes its position back", async () => {
    const { open, handlers, detach, channel, receive } = mount();
    const done = detach(state);
    const id = String(open.mock.calls[0][0]).split("#")[1];
    receive({ id, type: "ready" });
    expect(channel.sent).toEqual([{ id, type: "state", state }]);
    expect(handlers.onAdopted).not.toHaveBeenCalled();
    receive({ id, type: "adopted" });
    expect(await done).toBe(true);
    const moved = { ...state, position: { time: 42, paused: false, volume: 1, muted: false } };
    receive({ id, type: "return", state: moved });
    expect(handlers.onReturned).toHaveBeenCalledWith(moved);
    receive({ id: "0".repeat(32), type: "return", state });
    expect(handlers.onReturned).toHaveBeenCalledTimes(1);
  });
  it("gives up on a window that never takes over", async () => {
    const { child, detach, handlers } = mount();
    const done = detach(state);
    await wait(HANDOFF_LEASE_MS);
    expect(await done).toBe(false);
    expect(child.close).toHaveBeenCalled();
    expect(handlers.onAdopted).not.toHaveBeenCalled();
  });
});

it("gives the server's reason when a photo cannot be loaded", async () => {
  const reason = "Offline mode is on, so nothing was requested from your provider.";
  vi.stubGlobal("fetch", vi.fn(async () => Response.json({ error: "media_unavailable", message: reason }, { status: 503 })));
  await play({}, { ...videoFile, content_type: "photos" });
  await act(async () => { host.querySelector("img")!.dispatchEvent(new Event("error")); });
  await wait(0);
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(reason);
});
