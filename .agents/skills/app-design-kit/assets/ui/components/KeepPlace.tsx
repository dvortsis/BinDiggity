import { Component, type RefObject } from "react";

/** A long list measures its rows as it draws them, so its heights settle over some frames. */
const SETTLE_FRAMES = 20;
/** The reader moves the list, so it is no longer held. */
const TAKEOVER = ["wheel", "pointerdown", "keydown"] as const;

interface KeepPlaceProps {
  scroller: RefObject<HTMLElement | null>;
  /** The result is held in place when this changes. */
  open: boolean;
}
interface Anchor { key: string; top: number; below: number; atStart: boolean }
/** Under a bar that got taller, a result still shows this much below it, past the heading of a table. */
const CLEAR = 56;

const rowOf = (scroller: HTMLElement, key: string) =>
  [...scroller.querySelectorAll<HTMLElement>("[data-row-key]")].find(row => row.dataset.rowKey === key);

/** Where the results begin to show, below the fixed menu bar. */
const edgeOf = (scroller: HTMLElement) => Math.max(scroller.getBoundingClientRect().top,
  scroller.querySelector(".page-bar[data-fixed]")?.getBoundingClientRect().bottom ?? -Infinity);

/** The result that the reader works with, or else the first one in view. */
function anchorIn(scroller: HTMLElement): Anchor | null {
  const { bottom } = scroller.getBoundingClientRect(), from = edgeOf(scroller);
  const inView = (row: HTMLElement) => { const box = row.getBoundingClientRect(); return box.bottom > from && box.top < bottom; };
  const rows = [...scroller.querySelectorAll<HTMLElement>("[data-row-key]")].filter(inView);
  const row = rows.find(row => row.tabIndex === 0) ?? rows[0];
  if (!row) return null;
  const { top } = row.getBoundingClientRect();
  return { key: row.dataset.rowKey!, top, below: top - from, atStart: scroller.scrollTop === 0 };
}

/**
 * Keeps a result at its height on the screen while the pane beside the list opens or closes. The list
 * gets another number of columns then, and the items would move by several rows.
 * A class, because only a class can read the page just before React changes it.
 */
export class KeepPlace extends Component<KeepPlaceProps> {
  #frame = 0;

  getSnapshotBeforeUpdate(before: KeepPlaceProps): Anchor | null {
    const scroller = this.props.scroller.current;
    return scroller && before.open !== this.props.open ? anchorIn(scroller) : null;
  }

  componentDidUpdate(_: KeepPlaceProps, __: unknown, anchor: Anchor | null) {
    const scroller = this.props.scroller.current;
    if (!anchor || !scroller) return;
    this.#release();
    let frames = SETTLE_FRAMES;
    const hold = () => {
      const row = rowOf(scroller, anchor.key);
      const top = Math.max(anchor.top, edgeOf(scroller) + Math.min(anchor.below, CLEAR));
      const box = row?.getBoundingClientRect();
      // At the start of the list there is no need to hide what stands above a result that still shows.
      const stays = anchor.atStart && scroller.scrollTop === 0 && !!box && box.bottom <= scroller.getBoundingClientRect().bottom;
      const moved = box && !stays ? box.top - top : 0;
      if (Math.abs(moved) > 1) scroller.scrollTop += moved;
      this.#frame = --frames > 0 ? requestAnimationFrame(hold) : 0;
      if (!this.#frame) this.#release();
    };
    for (const type of TAKEOVER) scroller.addEventListener(type, this.#release, { passive: true });
    hold();
  }

  componentWillUnmount() { this.#release(); }

  #release = () => {
    cancelAnimationFrame(this.#frame);
    this.#frame = 0;
    for (const type of TAKEOVER) this.props.scroller.current?.removeEventListener(type, this.#release);
  };

  render() { return null; }
}
