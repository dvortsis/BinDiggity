import { act, createRef, type RefObject } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { PlaybackPlanDto } from "../contracts";
import { playbackPlan, playbackSettings, videoFile } from "../test-fixtures";
import { HANDOFF_LEASE_MS, newViewerId, viewerIdFromLocation, viewerUrl, type PlaybackPosition, type ViewerMessage, type ViewerState } from "./handoff";
import { MediaPlayer } from "./MediaPlayer";
import { BUFFER_HIGH_SECS, BUFFER_TARGET_SECS, bufferedAhead, formatTime, prefersDirect, resumeTarget, StallTracker } from "./playback";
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

async function play(plan: Partial<PlaybackPlanDto> = {}, file = videoFile) {
  const client = new ApiClient();
  vi.spyOn(client, "getFile").mockResolvedValue(file);
  const getPlan = vi.spyOn(client, "getPlaybackPlan").mockResolvedValue({ ...playbackPlan, ...plan });
  const seek = vi.spyOn(client, "planSeek").mockImplementation(async (_id, _codecs, at) => ({ requested_ms: at, actual_ms: at - at % 2000 }));
  const position = createRef() as RefObject<(() => PlaybackPosition | undefined) | null>;
  const onEnded = vi.fn();
  await act(async () => root.render(<MediaPlayer client={client} file={file} onSessionCheck={() => {}} position={position} onEnded={onEnded} />));
  return { client, getPlan, seek, position, onEnded };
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
