import { useId } from "react";
import type { ThreadGroupKey, ThreadLevelSpec } from "../contracts";
import { ChevronDownIcon, SortIcon } from "./Icons";
import { GROUP_LABELS, GROUP_ORDERS, orderOf, withOrder } from "./grouping";
import { PillSelect } from "./PillSelect";

const orders = GROUP_ORDERS.map(({ id, label }) => <option key={id} value={id}>{label}</option>);
const nameOf = (level: ThreadLevelSpec) => GROUP_ORDERS.find(order => order.id === orderOf(level))!.label;

/** The order of the groups. The files inside them have a sort of their own. */
export function GroupSort({ levels, labels = GROUP_LABELS, onChange }: {
  levels: readonly ThreadLevelSpec[]; labels?: Record<ThreadGroupKey, string>; onChange: (levels: ThreadLevelSpec[]) => void;
}) {
  const id = useId();
  if (!levels.length) return null;
  const same = levels.every(level => orderOf(level) === orderOf(levels[0]));
  const setAll = (order: string) => onChange(levels.map(level => withOrder(level, order)));
  if (levels.length === 1) return <PillSelect label="Sort groups" text="Sort groups" icon={<SortIcon size={16} />} value={orderOf(levels[0])} onChange={setAll}>{orders}</PillSelect>;
  return <><button type="button" className="pill pill-menu" popoverTarget={id} aria-label="Sort groups"
      title={levels.map(level => `${labels[level.key]}: ${nameOf(level)}`).join("\n")}><SortIcon size={16} />
      <span className="pill-label">Sort groups</span><span className="pill-text">{same ? nameOf(levels[0]) : "By level"}</span><ChevronDownIcon size={16} /></button>
    <section id={id} popover="auto" className="panel browse-popover sort-popover" aria-label="Sort groups"><h3>Sort groups</h3><div className="sort-levels">
      <label><span className="sort-position">All levels</span><select value={same ? orderOf(levels[0]) : ""} onChange={e => setAll(e.target.value)}>
        {!same && <option value="" disabled>Different orders</option>}{orders}</select></label>
      {levels.map((level, index) => <label key={index}><span className="sort-position">{labels[level.key]}</span><select value={orderOf(level)}
        onChange={e => onChange(levels.map((old, i) => i === index ? withOrder(old, e.target.value) : old))}>{orders}</select></label>)}
    </div></section></>;
}
