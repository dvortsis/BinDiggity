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
