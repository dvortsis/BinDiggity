import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { ApiClient, ApiError } from "../api";
import { App } from "../App";
import type { FileRowDto, ProviderDto } from "../contracts";
import { MediaPlayer } from "../viewer/MediaPlayer";
import { announceReconnected, lostProviders, outageText } from "./connection";
import { PhotoThumbnail } from "./FileDetails";

const provider = (name: string, unreachable_since_utc: number | null, role = "primary") =>
  ({ endpoint_id: name, name, role, unreachable_since_utc }) as ProviderDto;
const photo = { file_id: "7", content_type: "photos", display_filename: "beach.jpg", extension: "jpg" } as FileRowDto;

function mount(element: React.ReactNode) {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  act(() => root.render(element));
  onTestFinished(() => { act(() => root.unmount()); host.remove(); });
  return host;
}

/** Live updates that the test sends itself. */
class FakeEvents extends EventTarget {
  static readonly CLOSED = 2;
  static opened: FakeEvents[] = [];
  readyState = 1;
  constructor() { super(); FakeEvents.opened.push(this); }
  close() { this.readyState = FakeEvents.CLOSED; }
}

async function openApp(more: Record<string, unknown> = {}) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const providers = [provider("One", null), provider("Two", null)];
  const asked: string[] = [];
  const replies: Record<string, unknown> = {
    "/api/v1/auth/status": { authenticated: true, mode: "loopback" }, "/api/v1/providers": { providers },
    "/api/v1/automation/switches": { switches: ["offline_mode", "pause_all"].map(switch_key => ({ switch_key, enabled: false })) },
    "/api/v1/groups": { groups: [] }, "/api/v1/jobs": { jobs: [] }, "/api/v1/downloads": { jobs: [], local_copies: [] },
    "/api/v1/files/hidden": { files: [] }, "/api/v1/watches": { watches: [] }, ...more,
  };
  vi.stubGlobal("fetch", async (url: string) => { asked.push(url); return Response.json(replies[url.split("?")[0]] ?? {}); });
  FakeEvents.opened = [];
  vi.stubGlobal("EventSource", FakeEvents);
  const host = mount(<App />);
  await act(async () => { await new Promise(done => setTimeout(done, 20)); });
  return { host, providers, asked };
}

HTMLElement.prototype.showPopover ??= function (this: HTMLElement) { this.removeAttribute("popover"); };

describe("a lost connection", () => {
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it("is shown at the top until the provider answers", async () => {
    const { host, providers, asked } = await openApp();
    const send = (regained: boolean) => act(async () => {
      FakeEvents.opened.at(-1)!.dispatchEvent(new MessageEvent("connection_updated", { data: JSON.stringify({ regained }) }));
      await new Promise(done => setTimeout(done, 20));
    });
    const notice = () => host.querySelector(".connection-notice");
    expect(notice()).toBeNull();
    providers[0].unreachable_since_utc = 1_798_000_000;
    await send(false);
    expect(notice()!.textContent).toContain("No connection to One since");
    expect(host.querySelector('[aria-label="Providers: No connection to One"]')).not.toBeNull();
    await act(async () => { notice()!.querySelector("button")!.click(); });
    expect(asked).toContain("/api/v1/providers/reconnect");
    providers[0].unreachable_since_utc = null;
    const back = vi.fn();
    window.addEventListener("bindiggity:reconnected", back, { once: true });
    await send(true);
    expect(notice()).toBeNull();
    expect(back).toHaveBeenCalled();
  });

  it("shows a crawl that stands still, and refreshes the providers", async () => {
    const { host, asked } = await openApp({
      "/api/v1/jobs": { now_utc: 1000, jobs: [{ job_id: "1", kind: "header_crawl", state: "running", progress_done: 5, progress_total: 10, updated_at_utc: 700,
        payload_json: JSON.stringify({ group_name: "alt.binaries.example" }) }] },
      "/api/v1/providers/refresh": { restarted_jobs: 1, resumed_jobs: 2 },
    });
    expect(host.querySelector(".crawl-widget")!.getAttribute("aria-label")).toContain("No news for 5 min");
    const notice = host.querySelector(".connection-notice")!;
    expect(notice.textContent).toContain("no news for 5 minutes");
    expect(notice.textContent).toContain("after 10 minutes");
    await act(async () => { notice.querySelector("button")!.click(); await new Promise(done => setTimeout(done, 20)); });
    expect(asked).toContain("/api/v1/providers/refresh");
    expect(host.querySelector(".footer-status")!.textContent).toBe("Refreshed the providers. Restarted 1 job. Queued 2 jobs again that had failed.");
    // Beside the button too, because the footer is far away from it.
    expect(host.querySelector('.connection-notice[data-tone="calm"]')!.textContent).toContain("Restarted 1 job.");
  });

  it("says what a crawl waits for when one write holds up everything", async () => {
    const { host } = await openApp({
      "/api/v1/jobs": { now_utc: 1000, writing_secs: 290, jobs: [{ job_id: "1", kind: "header_crawl", state: "running", progress_done: 5, progress_total: 10, updated_at_utc: 700,
        payload_json: JSON.stringify({ group_name: "alt.binaries.example" }) }] },
    });
    const notice = host.querySelector(".connection-notice")!;
    expect(notice.textContent).toContain("one long write, for 4 minutes so far");
    // It would not help.
    expect(notice.querySelector("button")).toBeNull();
  });

  it("refreshes the providers from the right-click menu of their status", async () => {
    const { host, asked } = await openApp({ "/api/v1/providers/refresh": { waiting: true } });
    await act(async () => { host.querySelector(".top-bar .status-widget")!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 })); });
    const entry = [...document.querySelectorAll<HTMLElement>('[data-context-menu] [role^="menuitem"]')].find(item => item.textContent === "Refresh providers")!;
    await act(async () => { entry.click(); await new Promise(done => setTimeout(done, 20)); });
    expect(asked).toContain("/api/v1/providers/refresh");
    expect(host.querySelector(".connection-notice")!.textContent).toContain("as soon as the catalog is free");
  });

  it("does not end live updates when the browser gives up on them", async () => {
    const { asked } = await openApp();
    vi.useFakeTimers();
    const first = FakeEvents.opened.at(-1)!;
    const count = FakeEvents.opened.length;
    first.close();
    await act(async () => { first.dispatchEvent(new Event("error")); await vi.advanceTimersByTimeAsync(6000); });
    expect(FakeEvents.opened).toHaveLength(count + 1);
    asked.length = 0;
    await act(async () => { FakeEvents.opened.at(-1)!.dispatchEvent(new Event("open")); await vi.advanceTimersByTimeAsync(50); });
    expect(asked).toEqual(expect.arrayContaining(["/api/v1/providers", "/api/v1/groups"]));
  });

  it("names the providers and since when", () => {
    const now = new Date(2026, 11, 25, 15, 0);
    const at = (hours: number, day = 25) => new Date(2026, 11, day, hours, 2).getTime() / 1000;
    const lost = lostProviders([provider("One", at(14)), provider("Two", null), provider("Three", at(13)), provider("Four", at(9), "disabled")]);
    expect(lost.map(p => p.name)).toEqual(["One", "Three"]);
    expect(outageText(lost, now)).toMatch(/^No connection to One and Three since 0?1(:|3:)02.*\.$/);
    expect(outageText([provider("One", at(14, 24))], now)).toContain("24");
  });

  it("loads thumbnails again that failed, and leaves the others alone", () => {
    const host = mount(<><PhotoThumbnail client={new ApiClient()} file={photo} width={200} /><PhotoThumbnail client={new ApiClient()} file={{ ...photo, file_id: "8" }} width={200} /></>);
    const [failing, fine] = host.querySelectorAll("img");
    act(() => { failing.dispatchEvent(new Event("error")); fine.dispatchEvent(new Event("load")); });
    expect(host.textContent).toContain("Thumbnail unavailable");
    act(announceReconnected);
    expect(host.textContent).toBe("");
    expect(host.querySelectorAll("img")).toHaveLength(2);
    expect(host.querySelector("img[data-loaded]")).toBe(fine);
  });

  it("opens a photo again that failed, but not one that is blocked", async () => {
    const client = new ApiClient();
    const check = vi.spyOn(client, "checkMedia").mockRejectedValue(new ApiError(503, "Your provider could not be reached."));
    const host = mount(<MediaPlayer client={client} file={photo} details={false} position={{ current: null }} onSessionCheck={() => {}} />);
    const fail = () => act(async () => { host.querySelector("img")!.dispatchEvent(new Event("error")); });
    await fail();
    expect(host.textContent).toContain("could not be reached");
    act(announceReconnected);
    expect(host.querySelector("img")).not.toBeNull();
    check.mockRejectedValue(new ApiError(403, "You blocked this file."));
    await fail();
    act(announceReconnected);
    expect(host.querySelector("img")).toBeNull();
  });
});
