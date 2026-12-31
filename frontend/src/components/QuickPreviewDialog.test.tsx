import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { FileRowDto } from "../contracts";
import { QuickPreviewDialog } from "./QuickPreviewDialog";

const sampleFile = (id: string, name: string): FileRowDto => ({
  file_id: id,
  display_filename: name,
  content_type: "photos",
  extension: "jpg",
  normalized_sender: "alice@example.com",
  normalized_subject: name,
  post_date_utc: 1_700_000_000,
  known_bytes: 2048,
  completeness: "structurally_complete",
  availability: "available",
});

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  HTMLDialogElement.prototype.showModal ??= function () { this.open = true; };
  HTMLDialogElement.prototype.close ??= function () { this.open = false; this.dispatchEvent(new Event("close")); };
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("QuickPreviewDialog", () => {
  it("loads preview tiles, opens clicked file, and exposes footer actions", async () => {
    const client = new ApiClient();
    const files = [sampleFile("1", "one.jpg"), sampleFile("2", "two.jpg")];
    const onOpenFile = vi.fn();
    const onOpenGrid = vi.fn();
    const onOpenNewTab = vi.fn();
    const onDownload = vi.fn();
    const onClose = vi.fn();
    await act(async () => {
      root.render(
        <QuickPreviewDialog
          client={client}
          title="Alice"
          subtitle="20 files"
          totalCount={20}
          showFileTypeIcons
          load={async () => ({ files, has_more: true })}
          onOpenFile={onOpenFile}
          onOpenGrid={onOpenGrid}
          onOpenNewTab={onOpenNewTab}
          onDownload={onDownload}
          onClose={onClose}
        />
      );
    });
    expect(host.textContent).toContain("Showing 2 of 20 newest files");
    const tiles = host.querySelectorAll<HTMLButtonElement>(".quick-preview-tile");
    expect(tiles).toHaveLength(2);
    await act(async () => { tiles[0].click(); });
    expect(onOpenFile).toHaveBeenCalledWith(files[0], files);
    expect(onClose).toHaveBeenCalled();

    const buttons = [...host.querySelectorAll("button")];
    expect(buttons.some(b => b.textContent?.includes("Open in grid view"))).toBe(true);
    expect(buttons.some(b => b.textContent?.includes("Open in new tab"))).toBe(true);
    expect(buttons.some(b => b.textContent?.includes("Download"))).toBe(true);
  });

  it("aborts in-flight preview request when unmounted", async () => {
    const client = new ApiClient();
    let seenSignal: AbortSignal | undefined;
    await act(async () => {
      root.render(
        <QuickPreviewDialog
          client={client}
          title="Slow Group"
          showFileTypeIcons
          load={signal => {
            seenSignal = signal;
            return new Promise(() => {});
          }}
          onOpenFile={vi.fn()}
          onClose={vi.fn()}
        />
      );
    });
    expect(seenSignal?.aborted).toBe(false);
    act(() => root.unmount());
    expect(seenSignal?.aborted).toBe(true);
  });
});
