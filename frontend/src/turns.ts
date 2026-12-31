/** What several queues may have under way together. */
interface Shared { parallel: number; running: number; next: (() => void)[] }

/**
 * Makes a queue that runs `parallel` loads at a time. Aborting gives the place, or the turn, to the next one.
 * Queues can share a limit. A free place then goes to the queue that was made first.
 */
export function takeTurns(parallel: number, shared: Shared = { parallel: Infinity, running: 0, next: [] }) {
  const waiting: (() => void)[] = [];
  let running = 0;
  const startNext = () => {
    while (running < parallel && shared.running < shared.parallel && waiting.length) { running++; shared.running++; waiting.shift()!(); }
  };
  shared.next.push(startNext);
  return async <T>(load: () => Promise<T>, signal?: AbortSignal): Promise<T> => {
    await new Promise<void>((resolve, reject) => {
      waiting.push(resolve);
      signal?.addEventListener("abort", () => {
        const at = waiting.indexOf(resolve);
        if (at >= 0) { waiting.splice(at, 1); reject(signal.reason); }
      });
      startNext();
    });
    try {
      signal?.throwIfAborted();
      return await load();
    } finally { running--; shared.running--; for (const next of shared.next) next(); }
  };
}

/**
 * The browser has six connections to the server, and live updates hold one. What can take seconds shares four of them, so
 * that one stays free for what is quick, such as a page that the user opens. Photo GETs have their own limit.
 */
const slow: Shared = { parallel: 4, running: 0, next: [] };
export const loadList = takeTurns(2, slow);
export const loadPhoto = takeTurns(4);
/** The server makes two at a time. More requests would only hold connections. */
export const loadStill = takeTurns(2, slow);

/** The pause before a request for something that the server is still making. */
export function askAgain(turn: number): Promise<void> {
  return new Promise(done => setTimeout(done, Math.min(250 * 2 ** turn, 4000)));
}
