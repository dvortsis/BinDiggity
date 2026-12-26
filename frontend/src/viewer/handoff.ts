import type { DecimalId, FileRowDto, SetRowDto } from "../contracts";

/** Moves a viewer between the main window and a separate one without starting over (MRC-023). */
export interface PlaybackPosition { time: number; paused: boolean; volume: number; muted: boolean }
export type EndBehavior = "stop" | "next_set" | "loop";
export interface ViewerState {
  sequence: readonly FileRowDto[];
  index: number;
  setId?: DecimalId;
  sets?: readonly SetRowDto[];
  end: EndBehavior;
  position?: PlaybackPosition;
}
export type ViewerMessage = { id: string } & (
  | { type: "ready" } | { type: "adopted" } | { type: "returned" } | { type: "closed" }
  | { type: "state" | "position" | "return"; state: ViewerState }
  | { type: "protect"; file: FileRowDto } | { type: "job"; jobId: DecimalId } | { type: "refresh" }
);

const CHANNEL = "bindiggity-viewer";
/** The main window keeps its viewer until the new window has adopted it, or this lease runs out. */
export const HANDOFF_LEASE_MS = 8_000;

export function canDetach() {
  return typeof BroadcastChannel !== "undefined" && typeof window.open === "function";
}
export function openChannel(receive: (message: ViewerMessage) => void) {
  const channel = new BroadcastChannel(CHANNEL);
  channel.onmessage = event => receive(event.data as ViewerMessage);
  return { send: (message: ViewerMessage) => channel.postMessage(message), close: () => channel.close() };
}

/** crypto.randomUUID needs a secure context, which a plain-HTTP LAN address is not. */
export function newViewerId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
}
/** The address carries only a random id, so no filename or catalog id reaches the browser history. */
export const viewerUrl = (id: string) => "/viewer#" + id;
export function viewerIdFromLocation(location: Pick<Location, "pathname" | "hash">) {
  if (location.pathname !== "/viewer") return null;
  return /^#[0-9a-f]{32}$/.test(location.hash) ? location.hash.slice(1) : "";
}

/** The video that plays in the preview pane. There is one pane. */
let pane: { fileId: DecimalId; position: () => PlaybackPosition | undefined; stop: () => void } | null = null;
export function holdPane(player: NonNullable<typeof pane>) {
  pane = player;
  return () => { if (pane === player) pane = null; };
}
/** Stops the video in the preview pane, because a viewer opens. Returns where it was if it is this file. */
export function takeOverPane(fileId: DecimalId): PlaybackPosition | undefined {
  const player = pane;
  pane = null;
  const at = player?.fileId === fileId ? player.position() : undefined;
  player?.stop();
  return at;
}
