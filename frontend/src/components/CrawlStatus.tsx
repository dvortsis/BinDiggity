import { useId, useRef } from "react";
import type { CrawlFind, FindKind } from "./crawlProgress";
import type { CrawlSpeed } from "./crawlSpeed";
import { shortCount } from "./format";
import { ArchiveIcon, FileIcon, ImageIcon, LayersIcon, TagIcon, VideoIcon, NzbIcon } from "./Icons";

const WIDTH = 120, HEIGHT = 30, EDGE = 3.5;

const STEPS = [1, 1.25, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10];
/** The next round number, so that the height of the line does not follow every small change of its peak. */
function roundUp(peak: number) {
  const unit = 10 ** Math.floor(Math.log10(peak));
  return STEPS.find(step => step * unit >= peak * .999)! * unit;
}
/** The top of the scale is lowered only when the line stayed below this part of it for so many drawings. */
const LOW = .6, LOW_DRAWINGS = 6;

/** The top of the scale. It rises at once and falls with a delay, so that a steady speed looks steady. */
function useTop(points: CrawlSpeed["points"]) {
  const scale = useRef<{ top: number; low: number; points: CrawlSpeed["points"] | null }>({ top: 0, low: 0, points: null });
  const now = scale.current;
  if (now.points !== points) {
    const peak = Math.max(1, ...points.map(point => point.rate));
    now.low = peak < now.top * LOW ? now.low + 1 : 0;
    if (peak > now.top || now.low >= LOW_DRAWINGS) { now.top = roundUp(peak); now.low = 0; }
    now.points = points;
  }
  return now.top;
}

/** A curve through all points that never swings above or below them. */
function curve(at: readonly (readonly [number, number])[]) {
  const text = (...numbers: number[]) => numbers.map(n => n.toFixed(1)).join(" ");
  if (at.length < 3) return "M" + at.map(point => text(...point)).join("L");
  const slopes = at.slice(1).map(([x, y], i) => (y - at[i][1]) / (x - at[i][0] || 1));
  const lean = at.map((_, i) => {
    const before = slopes[i - 1] ?? slopes[0], after = slopes[i] ?? slopes.at(-1)!;
    return before * after <= 0 ? 0 : 2 * before * after / (before + after);
  });
  return `M${text(...at[0])}` + at.slice(1).map(([x, y], i) => {
    const [fromX, fromY] = at[i], third = (x - fromX) / 3;
    return `C${text(fromX + third, fromY + lean[i] * third, x - third, y - lean[i + 1] * third, x, y)}`;
  }).join("");
}

/** A small line of a speed, from zero to a steady top. A narrower style shows the latest part of it.
 *  It is hidden from screen readers, so the speed must also stand beside it in words. */
export function SpeedLine({ points }: Pick<CrawlSpeed, "points">) {
  const fill = useId();
  const top = useTop(points);
  const place = points.map(({ x, rate }) =>
    [EDGE + Math.max(0, x) * (WIDTH - 2 * EDGE), HEIGHT - 1 - rate / top * (HEIGHT - 1 - EDGE)] as const);
  const line = place.length > 1 ? curve(place) : "";
  const end = place.at(-1);
  return <svg className="speed-line" aria-hidden="true" focusable="false" width={WIDTH} height={HEIGHT}
    viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="xMaxYMid slice">
    <defs><linearGradient id={fill} x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stopColor="currentColor" stopOpacity=".38" /><stop offset="1" stopColor="currentColor" stopOpacity="0" /></linearGradient></defs>
    <path className="speed-line-base" d={`M0 ${HEIGHT - .5}H${WIDTH}`} />
    {line && <><path d={`${line}V${HEIGHT - 1}H${place[0][0].toFixed(1)}Z`} fill={`url(#${fill})`} />
      <path className="speed-line-stroke" d={line} /></>}
    {end && <circle cx={end[0].toFixed(1)} cy={end[1].toFixed(1)} r="2.75" />}
  </svg>;
}

const FIND_ICONS: Record<FindKind, typeof ImageIcon> = {
  photos: ImageIcon, videos: VideoIcon, archives: ArchiveIcon, nzb: NzbIcon, unidentified: FileIcon, parts: LayersIcon, identified: TagIcon,
};

/** Counts of new files, each with the icon of its kind. */
export function FindCounts({ finds }: { finds: readonly CrawlFind[] }) {
  return finds.map(({ kind, count, name }) => {
    const Icon = FIND_ICONS[kind];
    return <span key={kind} className="crawl-find" title={`${count.toLocaleString()} ${name}`}>
      <Icon size={16} />{shortCount(count)}<span className="visually-hidden"> {name}</span></span>;
  });
}

/** What the running crawls found, for the bottom bar. Each icon has its words in a tooltip and for screen readers. */
export function CrawlFinds({ finds, empty, onOpen }: { finds: readonly CrawlFind[]; empty: string; onOpen: () => void }) {
  if (!finds.length && !empty) return null;
  return <a className="footer-item crawl-finds" href="#groups" onClick={e => { e.preventDefault(); onOpen(); }}>
    {finds.length ? <span className="crawl-finds-label">Found<span className="visually-hidden"> by the running crawls:</span></span> : empty}
    <FindCounts finds={finds} /></a>;
}
