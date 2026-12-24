/** Makes a queue that runs `parallel` loads at a time. Aborting gives the place, or the turn, to the next one. */
export function takeTurns(parallel: number) {
  const waiting: (() => void)[] = [];
  let running = 0;
  const startNext = () => { while (running < parallel && waiting.length) { running++; waiting.shift()!(); } };
  return async <T>(load: () => Promise<T>, signal: AbortSignal): Promise<T> => {
    await new Promise<void>((resolve, reject) => {
      waiting.push(resolve);
      signal.addEventListener("abort", () => {
        const at = waiting.indexOf(resolve);
        if (at >= 0) { waiting.splice(at, 1); reject(signal.reason); }
      });
      startNext();
    });
    try {
      signal.throwIfAborted();
      return await load();
    } finally { running--; startNext(); }
  };
}

/** The list scrolls inside the page, where only `scrollMargin` counts. Browsers without it load no further than the view. */
function margins(ahead: number): IntersectionObserverInit & { scrollMargin: string } {
  const margin = `${ahead}px 0px`;
  return { rootMargin: margin, scrollMargin: margin };
}

/**
 * Calls `load` each time the element has been in view for `settleMs`, until `load` says that it is done.
 * Tiles that scroll past quickly ask for nothing. The signal aborts when the element leaves the view. Returns the clean-up.
 * `ahead` counts elements up to that many pixels above or below the view as in it.
 */
export function loadInView(element: Element, settleMs: number, load: (signal: AbortSignal, done: () => void) => void, ahead = 0): () => void {
  let request: AbortController | null = null;
  let settle: number | undefined;
  const stop = () => { window.clearTimeout(settle); request?.abort(); request = null; };
  const observer = new IntersectionObserver(entries => {
    stop();
    if (!entries.at(-1)!.isIntersecting) return;
    settle = window.setTimeout(() => {
      request = new AbortController();
      load(request.signal, () => observer.disconnect());
    }, settleMs);
  }, margins(ahead));
  observer.observe(element);
  return () => { stop(); observer.disconnect(); };
}
