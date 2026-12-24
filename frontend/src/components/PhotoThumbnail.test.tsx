import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { ApiClient } from "../api";
import type { FileRowDto } from "../contracts";
import { PhotoThumbnail, thumbnailEdge } from "./FileDetails";

const photo = { file_id: "7", content_type: "photos", display_filename: "beach.jpg", extension: "jpg" } as FileRowDto;

function show(file: FileRowDto, width = 236) {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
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
    expect(show(photo).image().getAttribute("src")).toBe("/api/v1/media/7/thumbnail?edge=512");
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
    const { image, render } = show(photo);
    expect(image().hasAttribute("data-loaded")).toBe(false);
    act(() => image().dispatchEvent(new Event("load")));
    expect(image().hasAttribute("data-loaded")).toBe(true);
    render(photo, 400);
    expect(image().getAttribute("src")).toContain("edge=512");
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
    expect(image().getAttribute("src")).toBe("/api/v1/media/7/thumbnail?edge=256&stored=true");
    act(() => image().dispatchEvent(new Event("error")));
    expect(host.textContent).toBe("Thumbnail unavailable");
  });
});
