import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { ApiClient } from "../api";
import type { FileRowDto } from "../contracts";
import { takeOverPane } from "../viewer/handoff";
import { FilePreview } from "./PanePreview";
import { ResizeHandle } from "./ResizeHandle";
import { parseSize, useStored } from "./stored";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const photo = { file_id: "7", content_type: "photos", display_filename: "beach.jpg", extension: "jpg" } as FileRowDto;

function mount(node: React.ReactNode) {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const render = (next: React.ReactNode) => act(() => root.render(next));
  render(node);
  onTestFinished(() => { act(() => root.unmount()); host.remove(); });
  return { host, render, handle: () => host.querySelector<HTMLElement>('[role="separator"]')! };
}
const press = (target: HTMLElement, key: string, init: KeyboardEventInit = {}) =>
  act(() => { target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init })); });
const pointer = (target: HTMLElement, type: string, clientX: number) =>
  act(() => { target.dispatchEvent(new MouseEvent(type, { clientX, bubbles: true, button: 0 })); });

function Pane() {
  const [width, setWidth] = useStored("test.width", parseSize);
  return <ResizeHandle label="Width of the preview pane" orientation="vertical" direction={-1}
    measure={() => width ?? 400} limits={() => [300, 900]} onResize={setWidth} />;
}

describe("sizes that are changed by hand", () => {
  afterEach(() => { localStorage.clear(); vi.useRealTimers(); vi.unstubAllGlobals(); });

  it("follows the pointer and the keys within its limits, and returns to the automatic size", () => {
    const { handle } = mount(<Pane />);
    // The test sends plain events, which have no pointer to capture.
    handle().setPointerCapture = vi.fn();
    const now = () => Number(handle().getAttribute("aria-valuenow"));
    expect([now(), handle().getAttribute("aria-valuemin"), handle().getAttribute("aria-valuemax")]).toEqual([400, "300", "900"]);
    // The pane is at the right, so moving left makes it wider.
    pointer(handle(), "pointerdown", 1000);
    pointer(handle(), "pointermove", 850);
    expect(now()).toBe(550);
    pointer(handle(), "pointermove", -5000);
    expect(now()).toBe(900);
    pointer(handle(), "pointerup", -5000);
    pointer(handle(), "pointermove", 1000);
    expect(now()).toBe(900);
    press(handle(), "ArrowRight");
    expect(now()).toBe(884);
    press(handle(), "ArrowLeft", { shiftKey: true });
    expect(now()).toBe(900);
    press(handle(), "Home");
    expect(now()).toBe(300);
    expect(localStorage.getItem("test.width")).toBe("300");
    act(() => { handle().dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); });
    expect(now()).toBe(400);
    expect(localStorage.getItem("test.width")).toBeNull();
  });

  it("starts with the stored size and ignores one that makes no sense", () => {
    expect([parseSize("640"), parseSize("640.4"), parseSize(null), parseSize(""), parseSize("wide"), parseSize("-3")])
      .toEqual([640, 640, null, null, null, null]);
    localStorage.setItem("test.width", "640");
    expect(mount(<Pane />).handle().getAttribute("aria-valuenow")).toBe("640");
  });

  it("remembers the height of the preview for the next file", () => {
    localStorage.setItem("bindiggity.previewHeight", "480");
    const preview = (file: FileRowDto) => <FilePreview client={new ApiClient()} file={file} showIcons onOpen={vi.fn()} />;
    const { host, handle, render } = mount(preview(photo));
    const frame = () => host.querySelector<HTMLElement>(".pane-preview")!;
    expect(frame().style.getPropertyValue("--preview-height")).toBe("480px");
    render(preview({ ...photo, file_id: "8" }));
    expect(frame().style.getPropertyValue("--preview-height")).toBe("480px");
    press(handle(), "Enter");
    expect(frame().hasAttribute("data-sized")).toBe(false);
  });
});

describe("the preview of a file", () => {
  afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

  it("reads the whole photo only when the preview is larger than a thumbnail is sharp, and the file stays", () => {
    vi.useFakeTimers();
    vi.stubGlobal("devicePixelRatio", 2);
    const onOpen = vi.fn();
    const preview = (file: FileRowDto) => <FilePreview client={new ApiClient()} file={file} showIcons onOpen={onOpen} />;
    const { host, render } = mount(preview(photo));
    const sources = () => [...host.querySelectorAll("img")].map(image => image.getAttribute("src"));
    expect(sources()).toEqual(["/api/v1/media/7/thumbnail?edge=512&include_duration=false"]);
    act(() => { vi.advanceTimersByTime(200); });
    render(preview({ ...photo, file_id: "8" }));
    act(() => { vi.advanceTimersByTime(200); });
    expect(sources()).toEqual(["/api/v1/media/8/thumbnail?edge=512&include_duration=false"]);
    act(() => { vi.advanceTimersByTime(200); });
    expect(sources()).toEqual(["/api/v1/media/8/thumbnail?edge=512&include_duration=false", "/api/v1/media/8"]);
    // A photo that the browser cannot show leaves the thumbnail.
    act(() => { host.querySelectorAll("img")[1].dispatchEvent(new Event("error")); });
    expect(sources()).toEqual(["/api/v1/media/8/thumbnail?edge=512&include_duration=false"]);
    act(() => host.querySelector<HTMLElement>(".inspector-photo")!.click());
    expect(onOpen).toHaveBeenCalledOnce();
  });

  it("keeps to the thumbnail at the automatic size", () => {
    vi.useFakeTimers();
    vi.stubGlobal("devicePixelRatio", 1);
    const { host } = mount(<FilePreview client={new ApiClient()} file={photo} showIcons onOpen={vi.fn()} />);
    act(() => { vi.advanceTimersByTime(1000); });
    expect(host.querySelectorAll("img")).toHaveLength(1);
  });

  it("plays a video in place", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 404 })));
    const onOpen = vi.fn();
    const { host } = mount(<FilePreview client={new ApiClient()} file={{ ...photo, content_type: "videos", display_filename: "harbour.mp4", extension: "mp4" }} showIcons onOpen={onOpen} />);
    await act(async () => host.querySelector<HTMLElement>('[aria-label="Play harbour.mp4"]')!.click());
    expect(host.querySelector(".media-stage")).toBeTruthy();
    expect(host.querySelector(".inspector-photo")).toBeNull();
    expect(onOpen).not.toHaveBeenCalled();
    // The viewer opens and goes on with it.
    let at: ReturnType<typeof takeOverPane>;
    Object.defineProperty(host.querySelector("video")!, "currentTime", { value: 42 });
    act(() => { at = takeOverPane(photo.file_id); });
    expect(at!.time).toBe(42);
    expect(host.querySelector("video")).toBeNull();
    expect(takeOverPane(photo.file_id)).toBeUndefined();
  });
});
