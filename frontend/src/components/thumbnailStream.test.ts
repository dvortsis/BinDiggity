import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient, type ThumbnailStreamFrame } from "../api";
import { refreshAllThumbnails, revokeAllThumbnails, revokeThumbnailFile, subscribeThumbnail } from "./thumbnailStream";

function encodeFrame(header: Record<string, unknown>, body: Uint8Array = new Uint8Array()): Uint8Array {
  const json = new TextEncoder().encode(JSON.stringify({ ...header, body_len: body.byteLength }));
  const frame = new Uint8Array(4 + json.byteLength + body.byteLength);
  new DataView(frame.buffer).setUint32(0, json.byteLength, false);
  frame.set(json, 4);
  frame.set(body, 4 + json.byteLength);
  return frame;
}

describe("thumbnail stream", () => {
  const created: string[] = [];
  const revoked: string[] = [];
  let nextId = 1;

  beforeEach(() => {
    vi.useFakeTimers();
    created.length = 0;
    revoked.length = 0;
    nextId = 1;
    vi.stubGlobal("URL", {
      ...URL,
      createObjectURL: vi.fn(() => {
        const url = `blob:test/${nextId++}`;
        created.push(url);
        return url;
      }),
      revokeObjectURL: vi.fn((url: string) => { revoked.push(url); }),
    });
  });

  afterEach(() => {
    revokeAllThumbnails();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("parses binary length-prefixed frames split across arbitrary chunks", async () => {
    const first = encodeFrame({ file_id: "10", edge: 256, ok: true, content_type: "image/jpeg", duration_ms: 4200 }, new Uint8Array([0xff, 0xd8, 0xff, 0x01]));
    const second = encodeFrame({ file_id: "11", edge: 256, ok: false, code: "forbidden", error: "blocked" });
    const merged = new Uint8Array(first.byteLength + second.byteLength);
    merged.set(first, 0);
    merged.set(second, first.byteLength);

    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        // Split every 3 bytes to cut across u32 prefix, JSON header, and raw image bytes.
        for (let i = 0; i < merged.byteLength; i += 3) {
          controller.enqueue(merged.subarray(i, i + 3));
        }
        controller.close();
      },
    });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(stream, { status: 200 })));

    const client = new ApiClient();
    const frames: ThumbnailStreamFrame[] = [];
    await client.streamThumbnails([{ file_id: "10", edge: 256 }, { file_id: "11", edge: 256 }], frame => frames.push(frame));

    expect(frames).toHaveLength(2);
    expect(frames[0].file_id).toBe("10");
    expect(frames[0].ok).toBe(true);
    expect(frames[0].duration_ms).toBe(4200);
    expect([...frames[0].body]).toEqual([0xff, 0xd8, 0xff, 0x01]);
    expect(frames[1].file_id).toBe("11");
    expect(frames[1].ok).toBe(false);
    expect(frames[1].code).toBe("forbidden");
    expect(frames[1].body.byteLength).toBe(0);
  });

  it("drops late frames after revocation and revokes blob URLs on mid-stream forbidden", async () => {
    let emitFrame!: (frame: ThumbnailStreamFrame) => void;
    let finishStream!: () => void;
    const client = {
      streamThumbnails: vi.fn((_items, onFrame: (frame: ThumbnailStreamFrame) => void, signal?: AbortSignal) => {
        emitFrame = onFrame;
        return new Promise<void>(resolve => {
          finishStream = resolve;
          signal?.addEventListener("abort", () => resolve());
        });
      }),
    } as unknown as ApiClient;

    const seen: unknown[] = [];
    const unsubscribe = subscribeThumbnail(client, { file_id: "20", edge: 256 }, value => seen.push(value));
    await vi.advanceTimersByTimeAsync(60);

    emitFrame({
      file_id: "20",
      edge: 256,
      ok: true,
      content_type: "image/jpeg",
      body_len: 4,
      body: new Uint8Array([255, 216, 255, 0]),
    });
    expect(created).toHaveLength(1);
    expect(seen.at(-1)).toMatchObject({ url: "blob:test/1", contentType: "image/jpeg" });

    revokeThumbnailFile("20");
    expect(revoked).toContain("blob:test/1");
    expect(seen.at(-1)).toBeNull();

    // A second late frame for a revoked file must be ignored.
    const seenAfterRevoke = seen.length;
    emitFrame({
      file_id: "20",
      edge: 256,
      ok: true,
      content_type: "image/jpeg",
      body_len: 4,
      body: new Uint8Array([255, 216, 255, 1]),
    });
    expect(seen).toHaveLength(seenAfterRevoke);
    expect(created).toHaveLength(1);

    finishStream();
    unsubscribe();
  });

  function imageClient() {
    return {
      streamThumbnails: vi.fn(async (items, emit) => {
        for (const item of items) emit({ ...item, ok: true, content_type: "image/jpeg",
          body_len: 3, body: new Uint8Array([255, 216, 255]) });
      }),
    } as unknown as ApiClient;
  }

  it("refreshes surviving tiles and stops requesting after session revocation", async () => {
    const client = imageClient();
    const seen: unknown[] = [];
    const unsub = subscribeThumbnail(client, { file_id: "1", edge: 256 }, value => seen.push(value));
    await vi.advanceTimersByTimeAsync(60);
    refreshAllThumbnails();
    expect(revoked).toEqual(["blob:test/1"]);
    expect(seen.at(-1)).toBeNull();
    await vi.advanceTimersByTimeAsync(60);
    expect(seen.at(-1)).toMatchObject({ url: "blob:test/2" });
    revokeAllThumbnails();
    await vi.advanceTimersByTimeAsync(100);
    expect(seen.at(-1)).toBeNull();
    expect(client.streamThumbnails).toHaveBeenCalledTimes(2);
    unsub();
  });

  it("evicts an inactive image before an older visible image", async () => {
    const client = imageClient();
    const unsubs = Array.from({ length: 128 }, (_, i) =>
      subscribeThumbnail(client, { file_id: String(i + 1), edge: 256 }, vi.fn()));
    await vi.advanceTimersByTimeAsync(120);
    unsubs[1]();
    unsubs.push(subscribeThumbnail(client, { file_id: "129", edge: 256 }, vi.fn()));
    await vi.advanceTimersByTimeAsync(60);
    expect(revoked).toEqual(["blob:test/2"]);
    for (const unsub of unsubs) unsub();
  });

  it("evicts the oldest blob URL past the 128-entry LRU cap and notifies listeners", async () => {
    const client = {
      streamThumbnails: vi.fn(async (items: readonly { file_id: string; edge: number }[], onFrame: (frame: ThumbnailStreamFrame) => void) => {
        for (const item of items) {
          onFrame({
            file_id: item.file_id,
            edge: item.edge,
            ok: true,
            content_type: "image/jpeg",
            body_len: 4,
            body: new Uint8Array([255, 216, 255, 2]),
          });
        }
      }),
    } as unknown as ApiClient;

    const firstEvents: unknown[] = [];
    const unsubs: (() => void)[] = [];
    for (let i = 1; i <= 129; i++) {
      unsubs.push(subscribeThumbnail(client, { file_id: String(i), edge: 256 }, value => {
        if (i === 1) firstEvents.push(value);
      }));
      if (i % 64 === 0 || i === 129) {
        await vi.advanceTimersByTimeAsync(60);
      }
    }

    expect(created).toHaveLength(129);
    expect(revoked).toContain("blob:test/1");
    expect(firstEvents.at(-1)).toBeNull();
    unsubs[1]();
    await vi.advanceTimersByTimeAsync(60);
    expect(firstEvents.at(-1)).toMatchObject({ url: "blob:test/130" });
    for (const unsub of unsubs) unsub();
  });

  it("handles mid-stream forbidden frames without creating a blob URL", async () => {
    const client = {
      streamThumbnails: vi.fn(async (_items, onFrame: (frame: ThumbnailStreamFrame) => void) => {
        onFrame({
          file_id: "55",
          edge: 256,
          ok: false,
          code: "forbidden",
          error: "blocked",
          body_len: 0,
          body: new Uint8Array(),
        });
      }),
    } as unknown as ApiClient;

    const events: unknown[] = [];
    const unsub = subscribeThumbnail(client, { file_id: "55", edge: 256 }, value => events.push(value));
    await vi.advanceTimersByTimeAsync(60);
    expect(created).toHaveLength(0);
    expect(events.at(-1)).toBeNull();
    unsub();
  });
});
