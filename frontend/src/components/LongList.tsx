import { useEffect, useLayoutEffect, useMemo, useReducer, useRef, type CSSProperties, type ReactNode } from "react";

/** Shorter lists are drawn whole. */
const WINDOW_ABOVE = 120;
const BLOCK_ITEMS = 40;
/** Redraws in a row, without scrolling, after which the list is left as it is. */
const MAX_SETTLING = 12;
/** Screens kept drawn above and below the visible one. */
const MARGIN = 1.5;
/** Screens ahead of the visible one for which the rows are asked for. */
const AHEAD = 4;

export interface Block { start: number; end: number; rows: number }

/** Splits items into blocks that each begin on a new row of a grid with this many columns. A wide item has a row to itself. */
export function splitBlocks(count: number, columns: number, isWide: (index: number) => boolean): Block[] {
  const blocks: Block[] = [];
  let block: Block | null = null;
  let column = 0;
  for (let index = 0; index < count; index++) {
    const wide = isWide(index);
    if (wide) column = 0;
    if (!block || (column === 0 && block.end - block.start >= BLOCK_ITEMS)) {
      block = { start: index, end: index, rows: 0 };
      blocks.push(block);
    }
    if (column === 0) block.rows++;
    block.end = index + 1;
    column = wide ? 0 : (column + 1) % columns;
  }
  return blocks;
}

/** Calls `check` after every render, and with `moved` when anything scrolls or the window changes size. */
export function useViewportCheck(check: (moved: boolean) => void) {
  const latest = useRef(check);
  useLayoutEffect(() => { latest.current = check; check(false); });
  useEffect(() => {
    let frame = 0;
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(() => { frame = 0; latest.current(true); });
    };
    document.addEventListener("scroll", schedule, { capture: true, passive: true });
    window.addEventListener("resize", schedule);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener("scroll", schedule, { capture: true });
      window.removeEventListener("resize", schedule);
    };
  }, []);
}

/** The height of a row for each kind of list, so that a reloaded list keeps its scroll position. */
const rowHeights = new Map<string, number>();

const NONE = () => false;

/**
 * Draws only the rows near the screen, and empty space of the same height for the others, so that
 * a page of thousands of files stays as quick as a short one. `pinned` is always drawn, because it
 * holds the keyboard focus.
 */
export function LongList<T>({ kind, table = false, items, itemKey, isWide = NONE, render, pinned, onNear, className, style }: {
  /** Lists of one kind have rows of about the same height. */
  kind: string;
  /** Draws a table body, and not a list that may be a grid. */
  table?: boolean;
  items: readonly T[];
  itemKey: (item: T) => string;
  /** Items that take a whole row of a grid, such as headings. */
  isWide?: (item: T) => boolean;
  render: (item: T, index: number) => ReactNode;
  pinned: number;
  /** Told after each change which items are on the screen or a few screens away from it, so that they can be read in time. */
  onNear?: (first: number, last: number) => void;
  className?: string;
  style?: CSSProperties;
}) {
  const root = useRef<HTMLElement>(null);
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const layout = useRef({ columns: 1, width: 0, gap: 0, first: 0, last: 0, heights: new Map<string, number>(), row: 0, settling: 0 });
  // The values that this render draws with. The check below compares the page with them.
  const { columns, first: drawnFirst, last: drawnLast } = layout.current;
  const blocks = useMemo(() => splitBlocks(items.length, columns, index => isWide(items[index])), [items, isWide, columns]);
  const whole = items.length <= WINDOW_ABOVE;
  const rowHeight = layout.current.row || rowHeights.get(kind) || (table ? 53 : 300);
  const blockKey = (block: Block) => itemKey(items[block.start]) + "/" + (block.end - block.start) + "/" + block.rows;
  const heightOf = (block: Block) => layout.current.heights.get(blockKey(block)) ?? block.rows * rowHeight;
  const pinnedBlock = blocks.findIndex(block => pinned >= block.start && pinned < block.end);
  const drawn = (index: number) => whole || index === pinnedBlock || (index >= drawnFirst && index <= drawnLast);

  useViewportCheck(moved => {
    const element = root.current;
    if (!element) return;
    if (whole) { if (items.length) onNear?.(0, items.length - 1); return; }
    const state = layout.current;
    if (moved) state.settling = 0;
    let changed = false;
    const width = element.clientWidth;
    if (width !== state.width) { state.width = width; state.heights.clear(); }
    const css = getComputedStyle(element);
    const nextColumns = css.display === "grid" ? css.gridTemplateColumns.split(" ").length : 1;
    const gap = css.display === "grid" ? parseFloat(css.rowGap) || 0 : 0;
    if (nextColumns !== state.columns || gap !== state.gap) {
      state.columns = nextColumns; state.gap = gap; state.heights.clear();
      if (state.settling++ < MAX_SETTLING) redraw(); // The blocks begin on other rows now. Measure them after they are drawn again.
      return;
    }
    // Measure what is drawn. Each block has one element for each item; the others have one spacer for each run.
    let child = element.firstElementChild as HTMLElement | null;
    for (let i = 0; i < blocks.length && child;) {
      if (!drawn(i)) {
        while (i < blocks.length && !drawn(i)) i++;
        child = child.nextElementSibling as HTMLElement | null;
        continue;
      }
      const block = blocks[i];
      const top = child;
      let bottom = child;
      for (let n = block.end - block.start; n > 0 && child; n--) {
        bottom = child;
        child = child.nextElementSibling as HTMLElement | null;
      }
      const height = child ? child.offsetTop - top.offsetTop : bottom.offsetTop + bottom.offsetHeight - top.offsetTop + gap;
      if (height > 0) {
        const key = blockKey(block);
        if (Math.abs((state.heights.get(key) ?? 0) - height) > 1) { state.heights.set(key, height); changed = true; }
      }
      i++;
    }
    let measuredRows = 0, measuredHeight = 0;
    for (const block of blocks) {
      const height = state.heights.get(blockKey(block));
      if (height !== undefined) { measuredRows += block.rows; measuredHeight += height; }
    }
    if (measuredRows) { state.row = measuredHeight / measuredRows; rowHeights.set(kind, state.row); }
    // Find the blocks near the screen.
    const screen = window.innerHeight;
    const start = -element.getBoundingClientRect().top;
    let offset = 0, first = blocks.length - 1, last = 0, near = blocks.length - 1, far = 0;
    blocks.forEach((block, i) => {
      const end = offset + (state.heights.get(blockKey(block)) ?? block.rows * (state.row || rowHeight));
      if (end >= start - MARGIN * screen && offset <= start + (1 + MARGIN) * screen) { first = Math.min(first, i); last = Math.max(last, i); }
      if (end >= start - AHEAD * screen && offset <= start + (1 + AHEAD) * screen) { near = Math.min(near, i); far = Math.max(far, i); }
      offset = end;
    });
    // Past the end, for example when the list became shorter, the last block stays.
    if (last < first) last = first;
    onNear?.(blocks[near].start, blocks[Math.max(near, far)].end - 1);
    // Drawing a block can change its height and with it the blocks near the screen. Until the next
    // scroll the drawn part only grows, so that this comes to an end.
    if (!moved && first <= state.last && last >= state.first) { first = Math.min(first, state.first); last = Math.min(blocks.length - 1, Math.max(last, state.last)); }
    if (first !== state.first || last !== state.last) { state.first = first; state.last = last; changed = true; }
    if (!changed) state.settling = 0;
    else if (state.settling++ < MAX_SETTLING) redraw();
  });
  useEffect(() => {
    if (!root.current || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => redraw());
    observer.observe(root.current);
    return () => observer.disconnect();
  }, []);

  const content: ReactNode[] = [];
  for (let i = 0; i < blocks.length;) {
    if (drawn(i)) {
      for (let index = blocks[i].start; index < blocks[i].end; index++) content.push(render(items[index], index));
      i++;
      continue;
    }
    const from = i;
    let height = 0;
    while (i < blocks.length && !drawn(i)) height += heightOf(blocks[i++]);
    const key = "space-" + from, space = { height: Math.max(0, height - layout.current.gap) };
    // One cell: a cell that spans columns hidden in a narrow window takes their width from the names.
    content.push(table ? <tr key={key} className="list-space" aria-hidden="true"><td style={space} /></tr>
      : <div key={key} className="list-space" aria-hidden="true" style={space} />);
  }
  return table ? <tbody ref={root as React.RefObject<HTMLTableSectionElement>}>{content}</tbody>
    : <div ref={root as React.RefObject<HTMLDivElement>} className={className} style={style}>{content}</div>;
}

/** Reads the next part of a list, by itself when `auto` is set and the button comes near the screen. */
export function LoadMore({ auto, busy = false, onLoad, children }: { auto: boolean; busy?: boolean; onLoad: () => void; children: ReactNode }) {
  const button = useRef<HTMLButtonElement>(null);
  useViewportCheck(() => {
    if (auto && !busy && button.current && button.current.getBoundingClientRect().top < window.innerHeight * 3) onLoad();
  });
  return <button ref={button} type="button" disabled={busy} onClick={onLoad}>{children}</button>;
}
