import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { ApiClient } from "../api";
import type { FileRowDto } from "../contracts";
import { PhotoThumbnail, thumbnailEdge } from "./FileDetails";

const photo = { file_id: "7", content_type: "photos", display_filename: "beach.jpg", extension: "jpg" } as FileRowDto;

const roots = new Map<Element, Root>();
const leave = (host: Element) => act(() => roots.get(host)!.render(null));
function show(file: FileRowDto, width = 236) {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  roots.set(host, root);
  const render = (next: FileRowDto, nextWidth = width) =>
    act(() => root.render(<PhotoThumbnail client={new ApiClient()} file={next} width={nextWidth} />));
  render(file);
  onTestFinished(() => { act(() => root.unmount()); host.remove(); });
  return { host, render, image: () => host.querySelector("img")! };
}

describe("photo thumbnails", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("asks for the larger size only when the screen shows more pixels than the smaller one has", () => {
    expect(thumbnailEdge(236, 1)).toBe(256);
    expect(thumbnailEdge(256, 1)).toBe(256);
    expect(thumbnailEdge(342, 1)).toBe(512);
    expect(thumbnailEdge(236, 1.25)).toBe(512);
    expect(thumbnailEdge(40, 3)).toBe(256);
    vi.stubGlobal("devicePixelRatio", 2);
    expect(show(photo).image().getAttribute("src")).toBe("/api/v1/media/7/thumbnail?edge=512&include_duration=false");
  });

  it("marks GIFs and nothing else", () => {
    const { host, render } = show(photo);
    expect(host.textContent).toBe("");
    for (const extension of ["gif", ".GIF"]) {
      render({ ...photo, extension });
      expect(host.textContent).toBe("GIF");
    }
  });

  it("appears once loaded, stays while a sharper one loads, and starts over for another file", () => {
    const { host, image, render } = show(photo);
    expect(image().hasAttribute("data-loaded")).toBe(false);
    act(() => image().dispatchEvent(new Event("load")));
    expect(image().hasAttribute("data-loaded")).toBe(true);
    render(photo, 400);
    expect(image().getAttribute("src")).toContain("edge=256");
    expect(host.querySelectorAll("img")[1].src).toContain("edge=512");
    expect(image().hasAttribute("data-loaded")).toBe(true);
    render({ ...photo, file_id: "8" });
    expect(image().hasAttribute("data-loaded")).toBe(false);
  });

  it("shows a placeholder for a picture that cannot be made", () => {
    const { host, image } = show({ ...photo, extension: "gif" });
    act(() => image().dispatchEvent(new Event("error")));
    expect(host.querySelector("img")).toBeNull();
    expect(host.textContent).toBe("Thumbnail unavailable");
  });
  it("falls back to the stored smaller size when the sharp one cannot be loaded", () => {
    const { host, image } = show(photo, 400);
    act(() => image().dispatchEvent(new Event("error")));
    expect(image().getAttribute("src")).toBe("/api/v1/media/7/thumbnail?edge=256&include_duration=false&stored=true");
    act(() => image().dispatchEvent(new Event("error")));
    expect(host.textContent).toBe("Thumbnail unavailable");
  });

  it("stops loading when it is taken off the page, and leaves a finished picture alone", async () => {
    for (const complete of [false, true]) {
      const { host, image } = show(photo);
      const picture = image();
      vi.spyOn(picture, "complete", "get").mockReturnValue(complete);
      leave(host);
      await Promise.resolve();
      expect(picture.hasAttribute("src")).toBe(complete);
    }
  });

  it("queues resizes behind four loads and swaps images only after the replacement loads", async () => {
    vi.useFakeTimers();
    onTestFinished(() => { vi.useRealTimers(); });
    vi.stubGlobal("IntersectionObserver", class {
      constructor(private readonly report: (entries: { isIntersecting: boolean }[]) => void) {}
      observe() { this.report([{ isIntersecting: true }]); }
      disconnect() {}
    });
    const wait = () => act(() => vi.advanceTimersByTimeAsync(100));
    const { host, image, render } = show(photo);
    await wait();
    const small = image();
    act(() => small.dispatchEvent(new Event("load")));
    const others = Array.from({ length: 4 }, (_, i) => show({ ...photo, file_id: String(i) }));
    await wait();
    expect(others.every(tile => tile.image().hasAttribute("src"))).toBe(true);
    render(photo, 400); await wait();
    expect(host.querySelectorAll("img")).toHaveLength(1);
    expect(image()).toBe(small);
    expect(small.src).toContain("edge=256");
    act(() => others[0].image().dispatchEvent(new Event("load"))); await wait();
    const large = host.querySelectorAll("img")[1];
    expect(large.src).toContain("edge=512");
    expect(image()).toBe(small);
    expect(small.dataset.loaded).toBe("true");
    act(() => large.dispatchEvent(new Event("load")));
    render(photo, 420); await wait();
    expect(host.querySelectorAll("img")).toHaveLength(1);
    expect(image()).toBe(large);
    expect(large.dataset.loaded).toBe("true");
  });

  it("loads four at a time while in view, and gives up a request that is scrolled past", async () => {
    vi.useFakeTimers();
    onTestFinished(() => { vi.useRealTimers(); });
    const look = new Map<Element, (visible: boolean) => void>();
    vi.stubGlobal("IntersectionObserver", class {
      constructor(private readonly report: (entries: { isIntersecting: boolean }[]) => void) {}
      observe(element: Element) { look.set(element, isIntersecting => this.report([{ isIntersecting }])); }
      disconnect() {}
    });
    const tiles = Array.from({ length: 6 }, (_, i) => show({ ...photo, file_id: String(i + 1) }));
    const see = (index: number, visible = true) => act(() => look.get(tiles[index].host.firstElementChild!)!(visible));
    const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
    const asked = () => tiles.flatMap((tile, i) => tile.image().hasAttribute("src") ? [i] : []);
    see(0); await wait(50); see(0, false); await wait(500);
    expect(asked()).toEqual([]);
    tiles.forEach((_, i) => see(i));
    await wait(100);
    expect(asked()).toEqual([0, 1, 2, 3]);
    see(0, false); await wait(0);
    expect(asked()).toEqual([1, 2, 3, 4]);
    act(() => tiles[1].image().dispatchEvent(new Event("load"))); await wait(0);
    expect(asked()).toEqual([1, 2, 3, 4, 5]);
    see(0); await wait(100);
    expect(asked()).toEqual([1, 2, 3, 4, 5]);
    // A picture that cannot be made gives its place away too.
    act(() => tiles[2].image().dispatchEvent(new Event("error"))); await wait(0);
    expect(tiles[0].image().hasAttribute("src")).toBe(true);
    // A shown tile that gets another file asks for it at once.
    [3, 4].forEach(i => act(() => tiles[i].image().dispatchEvent(new Event("load"))));
    tiles[1].render({ ...photo, file_id: "9" });
    see(1); await wait(0);
    expect(tiles[1].image().getAttribute("src")).toContain("/media/9/");
  });
});
