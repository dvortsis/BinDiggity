import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { ApiClient, type VideoStillData } from "../api";
import type { FileRowDto } from "../contracts";
import { VideoStill } from "./VideoStill";

const video = (id: string) => ({ file_id: id, content_type: "videos", display_filename: "clip.mkv", extension: "mkv" }) as FileRowDto;

interface Request { id: string; edge: number; signal: AbortSignal; answer: (still: VideoStillData) => void; fail: (reason: unknown) => void }
let requests: Request[];
/** Reports each observed tile as visible or not. */
let look: Map<Element, (visible: boolean) => void>;
let revoked: ReturnType<typeof vi.fn>;

beforeEach(() => {
  vi.useFakeTimers();
  requests = [];
  look = new Map();
  revoked = vi.fn();
  vi.stubGlobal("URL", Object.assign(URL, { revokeObjectURL: revoked }));
  vi.stubGlobal("IntersectionObserver", class {
    constructor(private readonly report: (entries: { isIntersecting: boolean }[]) => void) {}
    observe(element: Element) { look.set(element, isIntersecting => this.report([{ isIntersecting }])); }
    disconnect() {}
  });
});
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

function show(...ids: string[]) {
  const client = new ApiClient();
  vi.spyOn(client, "getVideoStill").mockImplementation((id, edge, signal) => new Promise((answer, fail) => {
    requests.push({ id, edge, signal, answer, fail });
    signal.addEventListener("abort", () => fail(signal.reason));
  }));
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const render = (next: string[], width = 236) => act(() => root.render(<>{next.map((id, i) =>
    <VideoStill key={i} client={client} file={video(id)} width={width}><b>MKV</b></VideoStill>)}</>));
  render(ids);
  onTestFinished(() => { act(() => root.unmount()); host.remove(); });
  const tiles = () => [...host.querySelectorAll(".media-tile")];
  const see = (index: number, visible = true) => act(() => look.get(tiles()[index])!(visible));
  const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
  return { host, render, tiles, see, wait };
}

describe("video stills", () => {
  it("load once the tile has been in view for a moment, and show the length", async () => {
    const { host, tiles, see, wait } = show("7");
    see(0); await wait(200); see(0, false); await wait(1000);
    expect(requests).toHaveLength(0);
    see(0); await wait(300);
    expect(requests).toMatchObject([{ id: "7", edge: 512 }]);
    expect(host.querySelector("img")).toBeNull();
    await act(async () => requests[0].answer({ url: "blob:one", durationMs: 754_000 }));
    expect(tiles()[0].querySelector("img")!.getAttribute("src")).toBe("blob:one");
    expect(tiles()[0].querySelector(".tile-length")!.textContent).toBe("12:34");
  });

  it("keeps the same 512 still across resizes during and after loading", async () => {
    const { render, see, wait, host } = show("7");
    see(0); await wait(300);
    render(["7"], 400);
    expect(requests[0].signal.aborted).toBe(false);
    await act(async () => requests[0].answer({ url: "blob:still", durationMs: null }));
    render(["7"], 150);
    await wait(300);
    expect(requests).toMatchObject([{ id: "7", edge: 512 }]);
    expect(host.querySelector("img")!.getAttribute("src")).toBe("blob:still");
  });

  it("load two at a time, and a tile out of view gives up its turn", async () => {
    const { see, wait } = show("1", "2", "3", "4");
    [0, 1, 2, 3].forEach(index => see(index));
    await wait(300);
    expect(requests.map(r => r.id)).toEqual(["1", "2"]);
    see(2, false);
    see(0, false);
    await wait(0);
    expect(requests[0].signal.aborted).toBe(true);
    expect(requests.map(r => r.id)).toEqual(["1", "2", "4"]);
    await act(async () => requests[1].fail(new Error("no picture")));
    see(2); await wait(300);
    expect(requests.map(r => r.id)).toEqual(["1", "2", "4", "3"]);
  });

  it("keep the placeholder without a picture, and never show another video's", async () => {
    const { host, render, see, wait } = show("1");
    see(0); await wait(300);
    await act(async () => requests[0].fail(new Error("no picture")));
    expect(host.textContent).toBe("MKV");
    see(0); await wait(300);
    await act(async () => requests[1].answer({ url: "blob:one", durationMs: null }));
    expect(host.querySelector(".tile-length")).toBeNull();
    render(["2"]);
    expect(host.querySelector("img")).toBeNull();
    see(0); await wait(300);
    await act(async () => requests[2].answer({ url: "blob:two", durationMs: null }));
    expect(revoked).toHaveBeenCalledWith("blob:one");
    render([]);
    expect(revoked).toHaveBeenCalledWith("blob:two");
  });
});
