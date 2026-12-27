import { useId, useState, type ComponentType, type KeyboardEvent, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from "react";
import type { ApiClient } from "../api";
import type { AttributeKey, NewsgroupDto } from "../contracts";
import { openMenu, openMenuBelow, type MenuEntries } from "./contextMenu";
import { senderName } from "./format";
import { ArchiveIcon, ArrowDownIcon, ArrowUpIcon, CalendarIcon, CheckCircleIcon, ClockIcon, CloseIcon, DatabaseIcon, FileTextIcon, GaugeIcon, GripIcon, LayersIcon,
  MaximizeIcon, MoreIcon, NewsgroupsIcon, PlusIcon, SubtitlesIcon, TagIcon, UserIcon, VideoIcon } from "./Icons";
import { editableTarget, ignoreKey } from "./interaction";
import type { Dragged } from "./ruleDrag";
import { asText, FIELDS, MATCHES, opLabel, opsFor, takesMany, takesValue, valueText, wordsOf, type Condition, type Group, type Match, type Op, type RuleNode, type Slot } from "./ruleModel";
import { partsFor, useSenders, useValues, type Part } from "./ruleParts";
import { SuggestField, type Suggestion } from "./suggestions";

const ICONS: Partial<Record<AttributeKey, ComponentType<{ size?: number }>>> = { sender: UserIcon, subject: SubtitlesIcon, group_name: NewsgroupsIcon, post_date_utc: CalendarIcon, filename: FileTextIcon,
  extension: TagIcon, content_type: ArchiveIcon, size_bytes: DatabaseIcon, completeness: CheckCircleIcon, duration_ms: ClockIcon, width: MaximizeIcon, height: MaximizeIcon, pixel_count: MaximizeIcon,
  video_codec: VideoIcon, audio_codec: VideoIcon };
export const partIcon = ({ field }: Pick<Part, "field">) => field ? ICONS[field] ?? GaugeIcon : LayersIcon;
/** What a part is called when it is moved or removed. */
export const nameOf = (node: RuleNode) => node.kind === "group" ? `group “${MATCHES[node.match].label.toLowerCase()}”` : asText(wordsOf(node));

/** What the parts of the flow can ask for. */
export interface FlowActions {
  client: ApiClient; groups: readonly NewsgroupDto[];
  /** `key` names what is typed in, so that one undo takes back a whole word and not a letter. */
  change: (id: number, change: (node: RuleNode) => RuleNode, key?: string) => void;
  add: (part: Pick<Part, "make" | "label">, to?: Slot) => void;
  remove: (id: number) => void;
  step: (id: number, by: -1 | 1) => void;
  menu: (id: number) => MenuEntries;
  begin: (event: ReactPointerEvent<HTMLElement>, item: Dragged) => void;
  held: Dragged | null; over: Slot | null;
  problem: { id: number; message: string } | null;
}

function Problem({ actions: { problem }, id, name }: { actions: FlowActions; id: number; name: string }) {
  return problem?.id === id ? <p className="rule-problem" id={name} role="alert">{problem.message}</p> : null;
}

/** One value, or several of which one is enough. The last one can still be in the field. */
function TextValues({ condition, actions, describedBy }: { condition: Condition; actions: FlowActions; describedBy?: string }) {
  const { id, field, op, values, draft } = condition, info = FIELDS[field];
  const { values: known, waiting } = useValues(actions.client, actions.groups, condition);
  const change = (patch: Partial<Condition>, key?: string) => actions.change(id, node => ({ ...node, ...patch }) as RuleNode, key);
  const keep = (value: string, more: Partial<Condition> = {}) => change({ values: values.includes(value) ? values : [...values, value], draft: "", ...more });
  const suggestions = known.map(({ value, label, detail }): Suggestion => ({ key: value, label, detail,
    // A sender from the list is that sender, and not everything with the name in it.
    choose: () => keep(value, (field === "sender" || field === "group_name") && !values.length && (op === "contains" || op === "not_contains") ? { op: op === "contains" ? "is" : "is_not" } : {}) }));
  return <span className="rule-values">
    {values.map((value, i) => { const text = field === "sender" ? senderName(value) : valueText(condition, value).replace(/^“|”$/g, "");
      return <span className="rule-value" key={value}>{i > 0 && <i>or</i>}<span className="chip" title={value === text ? undefined : value}><span>{text}</span>
        <button type="button" aria-label={"Remove " + text} title="Remove" onClick={() => change({ values: values.filter(other => other !== value) })}><CloseIcon size={14} /></button></span></span>; })}
    <span className="rule-value rule-typed" data-more={values.length > 0 || undefined}>{values.length > 0 && <i>or</i>}
      <SuggestField label={`${info.label} ${opLabel(field, op)}`} value={draft} suggestions={suggestions} waiting={waiting} describedBy={describedBy} invalid={!!describedBy}
        placeholder={values.length ? "add another" : info.placeholder} onChange={text => change({ draft: text }, "typed" + id)}
        onEnter={() => { const typed = draft.trim(); if (typed) keep(typed); }}
        onEmptyBackspace={() => { if (values.length) change({ values: values.slice(0, -1) }); }} /></span>
  </span>;
}

function Values({ condition, actions, describedBy }: { condition: Condition; actions: FlowActions; describedBy?: string }) {
  const { id, field, op, values, unit } = condition, info = FIELDS[field], label = `${info.label} ${opLabel(field, op)}`;
  if (!takesValue(op)) return null;
  const change = (patch: Partial<Condition>, key?: string) => actions.change(id, node => ({ ...node, ...patch }) as RuleNode, key);
  const wrong = { "aria-invalid": !!describedBy || undefined, "aria-describedby": describedBy };
  if (info.input === "choice") return <span className="rule-choices" role="group" aria-label={label} aria-describedby={describedBy}>{info.choices!.map(([value, name]) =>
    <button type="button" key={value} aria-pressed={values.includes(value)} onClick={() => change({ values: values.includes(value) ? values.filter(other => other !== value) : [...values, value] })}>{name}</button>)}</span>;
  if (takesMany(condition)) return <TextValues {...{ condition, actions, describedBy }} />;
  const value = values[0] ?? "", typed = (text: string) => change({ values: text ? [text] : [] }, "typed" + id);
  if (info.input === "date") return <input {...wrong} aria-label={label} type={value.includes("T") ? "datetime-local" : "date"} step={value.includes("T") ? 1 : undefined} value={value} onChange={e => typed(e.target.value)} />;
  const units = info.units!;
  return <span className="rule-number"><input {...wrong} aria-label={label} type="number" inputMode="decimal" min={0} step="any" placeholder={info.placeholder} value={value} onChange={e => typed(e.target.value)} />
    {units.length > 1 ? <select aria-label={`Unit of ${info.noun}`} value={unit} onChange={e => change({ unit: Number(e.target.value) })}>{units.map(([name], i) => <option key={name} value={i}>{name}</option>)}</select> : <span>{units[0][0]}</span>}</span>;
}

function Grip({ node, actions }: { node: RuleNode; actions: FlowActions }) {
  const name = nameOf(node);
  return <button type="button" className="icon-button rule-grip" aria-label={"Move " + name} aria-description="Arrow up and down move it, Delete removes it" title={"Drag to move\nOr use the arrow keys"}
    onPointerDown={event => { event.stopPropagation(); actions.begin(event, { label: name, id: node.id }); }}
    onKeyDown={(event: KeyboardEvent) => {
      const by = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
      if (ignoreKey(event.nativeEvent, !!by) || event.ctrlKey || event.altKey || event.shiftKey) return;
      if (by) { event.preventDefault(); actions.step(node.id, by); } else if (event.key === "Delete" || event.key === "Backspace") { event.preventDefault(); actions.remove(node.id); }
    }}><GripIcon size={16} /></button>;
}
function Tools({ node, actions }: { node: RuleNode; actions: FlowActions }) {
  const name = nameOf(node);
  return <span className="rule-tools"><button type="button" className="icon-button" aria-label={"More for " + name} aria-haspopup="menu" title="More" onClick={openMenuBelow}><MoreIcon size={16} /></button>
    <button type="button" className="icon-button" aria-label={"Remove " + name} title="Remove" onClick={() => actions.remove(node.id)}><CloseIcon size={16} /></button></span>;
}
/** A part can be taken anywhere with the mouse. A finger scrolls the page there, so it has to use the handle. */
const takeAnywhere = (node: RuleNode, actions: FlowActions) => ({
  "data-node": node.id, "data-held": (actions.held && "id" in actions.held && actions.held.id === node.id) || undefined, "data-problem": actions.problem?.id === node.id || undefined,
  onContextMenu: (event: ReactMouseEvent) => openMenu(event, () => actions.menu(node.id), nameOf(node)),
  onPointerDown: (event: ReactPointerEvent<HTMLElement>) => {
    if (event.pointerType !== "mouse" || editableTarget(event.target) || (event.target as Element).closest("button, a, [popover]")) return;
    event.stopPropagation();
    actions.begin(event, { label: nameOf(node), id: node.id });
  },
});

function ConditionPart({ condition, actions }: { condition: Condition; actions: FlowActions }) {
  const { id, field, op } = condition, info = FIELDS[field], Icon = partIcon({ field }), name = useId();
  const wrong = actions.problem?.id === id ? name : undefined;
  return <div className="rule-part" role="group" aria-label={nameOf(condition)} {...takeAnywhere(condition, actions)}>
    <Grip node={condition} actions={actions} />
    <div className="rule-part-body"><span className="rule-part-name" title={info.hint}><Icon size={16} />{info.label}</span>
    <select aria-label={`How to compare the ${info.noun}`} value={op} onChange={e => actions.change(id, node => ({ ...node, op: e.target.value as Op }) as RuleNode)}>
      {opsFor(condition).map(one => <option key={one} value={one}>{opLabel(field, one)}</option>)}</select>
    <Values condition={condition} actions={actions} describedBy={wrong} /></div>
    <Tools node={condition} actions={actions} />
    <Problem actions={actions} id={id} name={name} />
  </div>;
}

/** Adds parts by typing: the name of a part, or what to look for. */
function QuickAdd({ group, actions, first }: { group: Group; actions: FlowActions; first: boolean }) {
  const [text, setText] = useState("");
  const { senders, waiting } = useSenders(actions.client, text.trim().length > 1 ? text.trim().toLowerCase() : "");
  const parts = partsFor(text, actions.groups, senders);
  const add = (part: Part) => { setText(""); actions.add(part, { group: group.id, index: group.children.length }); };
  return <div className="rule-add"><PlusIcon size={16} /><SuggestField label={first ? "Add a part" : `Add a part to the group “${MATCHES[group.match].label.toLowerCase()}”`} value={text} onChange={setText} waiting={waiting}
    placeholder={first ? "Type to add: jpg, 500 MB, 2024, a sender…" : "Type to add to this group"}
    suggestions={parts.map(part => ({ key: part.key, label: part.label, detail: text.trim() ? undefined : part.detail, icon: partIcon(part), choose: () => add(part) }))}
    onEnter={() => { if (text.trim() && parts.length) add(parts[0]); }} /></div>;
}

function Matching({ group, actions }: { group: Group; actions: FlowActions }) {
  const choices: readonly Match[] = group.match === "not_all" ? ["all", "any", "none", "not_all"] : ["all", "any", "none"];
  return <span className="segmented-control rule-match" role="group" aria-label="How many parts must fit">{choices.map(match =>
    <button type="button" key={match} aria-pressed={group.match === match} title={MATCHES[match].help} onClick={() => actions.change(group.id, node => ({ ...node, match }) as RuleNode)}>{MATCHES[match].label.replace(" of these", "")}</button>)}</span>;
}

/** The parts of a group from top to bottom, with a place to drop another one before, between and after them. */
function Parts({ group, actions, root = false }: { group: Group; actions: FlowActions; root?: boolean }) {
  const { match, children } = group, switches = match === "all" || match === "any", { over, held } = actions;
  const slot = (index: number) => <div className="rule-slot" data-slot data-over={(over?.group === group.id && over.index === index) || undefined} key={"slot" + index}>
    {index > 0 && index < children.length && (switches ? <button type="button" className="rule-joint" aria-label={`${MATCHES[match].joint}, change to ${match === "all" ? "or" : "and"}`}
      title={match === "all" ? "Every part must fit\nClick for “or”" : "One part is enough\nClick for “and”"}
      onClick={() => actions.change(group.id, node => ({ ...node, match: match === "all" ? "any" : "all" }) as RuleNode)}>{MATCHES[match].joint}</button> : <span className="rule-joint">{MATCHES[match].joint}</span>)}</div>;
  const name = useId();
  return <div className="rule-parts" data-group={group.id} data-empty={!children.length || undefined} data-match={match} data-aim={(held && over?.group === group.id) || undefined}>
    {slot(0)}
    {children.length ? children.flatMap((child, i) => [child.kind === "group" ? <GroupPart key={child.id} group={child} actions={actions} /> : <ConditionPart key={child.id} condition={child} actions={actions} />, slot(i + 1)])
      : <p className="rule-drop">{root ? "Drag a part here, or type below what to look for." : "Drag parts into this group."}</p>}
    {root && <Problem actions={actions} id={group.id} name={name} />}
    <QuickAdd group={group} actions={actions} first={root} />
  </div>;
}

function GroupPart({ group, actions }: { group: Group; actions: FlowActions }) {
  const name = useId();
  return <div className="rule-group" role="group" aria-label={nameOf(group)} {...takeAnywhere(group, actions)}>
    <div className="rule-group-head"><Grip node={group} actions={actions} /><div className="rule-part-body"><Matching group={group} actions={actions} /><span className="rule-group-help">{MATCHES[group.match].help}</span></div><Tools node={group} actions={actions} /></div>
    <Problem actions={actions} id={group.id} name={name} />
    <Parts group={group} actions={actions} />
  </div>;
}

/** The outermost group. With one part there is nothing to choose between. */
export function Canvas({ root, actions }: { root: Group; actions: FlowActions }) {
  return <>{(root.children.length > 1 || root.match !== "all") && <div className="rule-group-head"><Matching group={root} actions={actions} /><span className="rule-group-help">{MATCHES[root.match].help}</span></div>}
    <Parts group={root} actions={actions} root /></>;
}

export const moveEntries = (canUp: boolean, canDown: boolean, step: (by: -1 | 1) => void): MenuEntries => [
  { label: "Move up", icon: ArrowUpIcon, disabled: !canUp, why: !canUp && "It is the first one", run: () => step(-1) },
  { label: "Move down", icon: ArrowDownIcon, disabled: !canDown, why: !canDown && "It is the last one", run: () => step(1) }];
