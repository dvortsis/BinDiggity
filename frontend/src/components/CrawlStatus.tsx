import { useId } from "react";
import type { CrawlFind, FindKind } from "./crawlProgress";
import type { CrawlSpeed } from "./crawlSpeed";
import { ArchiveIcon, FileIcon, ImageIcon, LayersIcon, TagIcon, VideoIcon } from "./Icons";

const WIDTH = 120, HEIGHT = 30, EDGE = 3.5;

/** A small line of a speed, from zero to its peak. A narrower style shows the latest part of it.
 *  It is hidden from screen readers, so the speed must also stand beside it in words. */
export function SpeedLine({ points }: Pick<CrawlSpeed, "points">) {
  const fill = useId();
  const peak = Math.max(1, ...points.map(point => point.rate));
  const place = points.map(({ x, rate }) =>
    [EDGE + Math.max(0, x) * (WIDTH - 2 * EDGE), HEIGHT - 1 - rate / peak * (HEIGHT - 1 - EDGE)].map(n => n.toFixed(1)));
  const line = place.map(at => at.join(" ")).join("L");
  const end = place.at(-1);
  return <svg className="speed-line" aria-hidden="true" focusable="false" width={WIDTH} height={HEIGHT}
    viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="xMaxYMid slice">
    <defs><linearGradient id={fill} x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stopColor="currentColor" stopOpacity=".38" /><stop offset="1" stopColor="currentColor" stopOpacity="0" /></linearGradient></defs>
    <path className="speed-line-base" d={`M0 ${HEIGHT - .5}H${WIDTH}`} />
    {place.length > 1 && <><path d={`M${place[0][0]} ${HEIGHT - 1}L${line}V${HEIGHT - 1}Z`} fill={`url(#${fill})`} />
      <path className="speed-line-stroke" d={"M" + line} /></>}
    {end && <circle cx={end[0]} cy={end[1]} r="2.75" />}
  </svg>;
}

const FIND_ICONS: Record<FindKind, typeof ImageIcon> = {
  photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, unidentified: FileIcon, parts: LayersIcon, identified: TagIcon,
};

/** Counts of new files, each with the icon of its kind. */
export function FindCounts({ finds }: { finds: readonly CrawlFind[] }) {
  return finds.map(({ kind, count, name }) => {
    const Icon = FIND_ICONS[kind];
    return <span key={kind} className="crawl-find" title={`${count.toLocaleString()} ${name}`}>
      <Icon size={16} />{count.toLocaleString()}<span className="visually-hidden"> {name}</span></span>;
  });
}

/** What the running crawls found, for the bottom bar. Each icon has its words in a tooltip and for screen readers. */
export function CrawlFinds({ finds, empty, onOpen }: { finds: readonly CrawlFind[]; empty: string; onOpen: () => void }) {
  if (!finds.length && !empty) return null;
  return <a className="footer-item crawl-finds" href="#groups" onClick={e => { e.preventDefault(); onOpen(); }}>
    {finds.length ? <span className="crawl-finds-label">Found<span className="visually-hidden"> by the running crawls:</span></span> : empty}
    <FindCounts finds={finds} /></a>;
}
