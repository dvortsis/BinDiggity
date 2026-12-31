import type { ApiClient } from "../api";
import type { DecimalId } from "../contracts";

const MAX_ENTRIES = 128;
type Image = { url: string; contentType: string; durationMs?: number };
type Result = Image | "fallback" | "unavailable" | null;
type Listener = (value: Result) => void;
type Item = { file_id: DecimalId; edge: number };
const keyOf = (item: Item) => item.file_id + ":" + item.edge;
const cache = new Map<string, Image>();
const listeners = new Map<string, { item: Item; callbacks: Set<Listener> }>();
// If every slot is visible, wait for a tile to leave before retrying an eviction.
const deferred = new Set<string>();
const pending = new Map<string, Item>();
let timer: number | undefined;
let active: { controller: AbortController; keys: Set<string> } | undefined;
let source: ApiClient | undefined;

function publish(key: string, value: Result) {
  for (const notify of listeners.get(key)?.callbacks ?? []) notify(value);
}

function discard(key: string) {
  const image = cache.get(key);
  cache.delete(key);
  deferred.delete(key);
  pending.delete(key);
  if (image) URL.revokeObjectURL(image.url);
  publish(key, null);
}

function stop() {
  active?.controller.abort();
  active = undefined;
  window.clearTimeout(timer);
}

function clearThumbnails() {
  stop();
  pending.clear();
  deferred.clear();
  for (const key of new Set([...cache.keys(), ...listeners.keys()])) discard(key);
}

export function revokeAllThumbnails() {
  clearThumbnails();
  listeners.clear();
  source = undefined;
}

export function refreshAllThumbnails() {
  clearThumbnails();
  for (const [key, { item }] of listeners) pending.set(key, item);
  checkViewport();
}

export function revokeThumbnailFile(id: DecimalId) {
  for (const key of new Set([...cache.keys(), ...listeners.keys()])) {
    if (key.startsWith(id + ":")) discard(key);
  }
  checkViewport();
}

function checkViewport() {
  if (active && [...active.keys].some(key => !pending.has(key))) stop();
  if (pending.size && !active) {
    window.clearTimeout(timer);
    timer = window.setTimeout(flush, 50);
  }
}

async function flush() {
  if (!source || !pending.size || active) return;
  const items = [...pending.values()].slice(0, 64);
  const batch = { controller: new AbortController(), keys: new Set(items.map(keyOf)) };
  active = batch;
  const finish = (value: Result) => {
    if (active !== batch) return;
    active = undefined;
    batch.controller.abort();
    for (const key of batch.keys) {
      pending.delete(key);
      publish(key, value);
    }
    checkViewport();
  };
  const timeout = window.setTimeout(() => finish("fallback"), 30000);
  batch.controller.signal.addEventListener("abort", () => window.clearTimeout(timeout));
  try {
    await source.streamThumbnails(items, frame => {
      const key = keyOf(frame);
      if (active !== batch || !batch.keys.delete(key) || !pending.delete(key)) return;
      if (frame.code === "forbidden") {
        revokeThumbnailFile(frame.file_id);
        return;
      }
      if (!frame.ok || !frame.content_type?.startsWith("image/")) {
        publish(key, "unavailable");
        return;
      }
      const image = { url: URL.createObjectURL(new Blob([frame.body], { type: frame.content_type })),
        contentType: frame.content_type, durationMs: frame.duration_ms };
      cache.set(key, image);
      if (cache.size > MAX_ENTRIES) {
        const inactive = [...cache.keys()].find(candidate => !listeners.has(candidate));
        const victim = inactive ?? cache.keys().next().value!;
        discard(victim);
        if (listeners.has(victim)) deferred.add(victim);
      }
      publish(key, image);
    }, batch.controller.signal);
    finish("fallback");
  } catch (error) {
    const status = (error as { status?: number })?.status;
    if (active === batch && status === 401) revokeAllThumbnails();
    else finish(status === 403 ? "unavailable" : "fallback");
  }
}

/** A subscription lives only while its tile is visible. Shared tiles request one frame. */
export function subscribeThumbnail(client: ApiClient, item: Item, notify: Listener) {
  if (source && source !== client) revokeAllThumbnails();
  source = client;
  const key = keyOf(item);
  const group = listeners.get(key) ?? { item, callbacks: new Set<Listener>() };
  listeners.set(key, group);
  group.callbacks.add(notify);
  const hit = cache.get(key);
  if (hit) {
    cache.delete(key);
    cache.set(key, hit);
    notify(hit);
  } else {
    pending.set(key, item);
    checkViewport();
  }
  return () => {
    group.callbacks.delete(notify);
    if (group.callbacks.size || listeners.get(key) !== group) return;
    deferred.delete(key);
    listeners.delete(key);
    pending.delete(key);
    if (cache.has(key) && deferred.size) {
      const retry = deferred.values().next().value!;
      deferred.delete(retry);
      pending.set(retry, listeners.get(retry)!.item);
    }
    if (!listeners.size) revokeAllThumbnails();
    else checkViewport();
  };
}
