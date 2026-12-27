import { useEffect, useId, useRef, useState } from "react";
import type { ApiClient } from "../api";
import type { DirectoryGroupEntryDto, ProviderDto } from "../contracts";
import { shortCount } from "./format";
import { ignoreKey } from "./interaction";
import { marked, useBelow } from "./suggestions";

const LEAST_TYPED = 2;
const MOST_SHOWN = 8;
const PAUSE_MS = 120;

/**
 * The name of a newsgroup, with suggestions from the lists of the providers in use. Any other name can be typed too,
 * so no suggestion is chosen until the reader chooses one.
 */
export function GroupNameInput({ client, providers, value, invalid, describedBy, onChange, onInvalid, onPick }: {
  client: ApiClient;
  /** The providers that are in use. */
  providers: readonly ProviderDto[];
  value: string; invalid: boolean; describedBy?: string;
  onChange: (name: string) => void;
  onInvalid: (message: string) => void;
  onPick: (group: DirectoryGroupEntryDto) => void;
}) {
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  /** The text that the reader typed. It is empty after a choice, so that the choice does not open the list again. */
  const [typed, setTyped] = useState("");
  const [answer, setAnswer] = useState<{ words: string[]; groups: DirectoryGroupEntryDto[] } | null>(null);
  const [active, setActive] = useState(-1);
  const wanted = typed.trim();
  const usable = providers.map(p => p.endpoint_id).join(" ");
  useEffect(() => {
    if (wanted.length < LEAST_TYPED) { setAnswer(null); return; }
    let current = true;
    const timer = window.setTimeout(() => {
      const ids = usable.split(" ");
      // A provider that is switched off keeps its list, so a few more are asked for than are shown.
      client.searchGroupDirectory({ q: wanted, sort: "best_match", limit: MOST_SHOWN * 3 }).then(({ items }) => {
        if (!current) return;
        setActive(-1);
        setAnswer({ words: wanted.toLowerCase().split(/\s+/),
          groups: items.filter(g => g.endpoint_ids.some(endpoint => ids.includes(endpoint))).slice(0, MOST_SHOWN) });
      // Typing the whole name works without suggestions.
      }).catch(() => { if (current) setAnswer(null); });
    }, PAUSE_MS);
    return () => { current = false; window.clearTimeout(timer); };
  }, [client, wanted, usable]);
  const open = answer !== null;
  const groups = answer?.groups ?? [];
  useBelow(input, popup, open);
  useEffect(() => { if (active >= 0) document.getElementById(`${id}-${active}`)?.scrollIntoView?.({ block: "nearest" }); }, [active, id]);
  function close() { setTyped(""); setAnswer(null); setActive(-1); }
  function pick(group: DirectoryGroupEntryDto) {
    onChange(group.group_name);
    onPick(group);
    close();
    input.current?.focus();
  }
  return <div className="group-name-field">
    <label htmlFor={id}>Newsgroup name</label>
    <input ref={input} id={id} name="group" value={value} required pattern="\s*\S+\s*" placeholder="alt.binaries.example" autoComplete="off" autoCapitalize="none" spellCheck={false}
      role="combobox" aria-autocomplete="list" aria-expanded={groups.length > 0} aria-controls={groups.length ? id + "-list" : undefined}
      aria-activedescendant={active >= 0 ? `${id}-${active}` : undefined} aria-invalid={invalid || undefined} aria-describedby={describedBy}
      onInvalid={e => onInvalid(e.currentTarget.validity.patternMismatch ? "A newsgroup name has no spaces. Choose one from the list, or enter the full name." : e.currentTarget.validationMessage)}
      onChange={e => { onChange(e.target.value); setTyped(e.target.value); }} onBlur={close}
      onKeyDown={e => {
        const arrow = e.key === "ArrowDown" || e.key === "ArrowUp";
        if (ignoreKey(e.nativeEvent, arrow) || e.ctrlKey || e.altKey || e.shiftKey) return;
        if (arrow) {
          e.preventDefault();
          // One place more than there are suggestions: the reader's own text.
          if (groups.length) setActive((active + 1 + (e.key === "ArrowDown" ? 1 : groups.length)) % (groups.length + 1) - 1);
          else if (!open) setTyped(value);
        } else if (e.key === "Enter" && active >= 0) { e.preventDefault(); pick(groups[active]); }
        else if (e.key === "Escape" && open) { e.preventDefault(); e.stopPropagation(); close(); }
      }} />
    <span role="status" className="visually-hidden">{open && (groups.length === 1 ? "1 suggestion" : `${groups.length || "No"} suggestions`)}</span>
    {open && <div ref={popup} popover="manual" className="panel group-suggestions" onMouseDown={e => e.preventDefault()}>
      {groups.length ? <ul role="listbox" id={id + "-list"} aria-label="Suggested newsgroups">{groups.map((g, i) => {
        const carriers = providers.filter(p => g.endpoint_ids.includes(p.endpoint_id));
        return <li key={g.group_name} role="option" id={`${id}-${i}`} aria-selected={i === active} onClick={() => pick(g)}>
          <span className="group-suggestion-name">{marked(g.group_name, answer!.words)}{g.description?.trim() && <small>{g.description}</small>}</span>
          <small>{[g.followed && "Followed", carriers.length < providers.length && `Only on ${carriers.map(p => p.name).join(", ")}`, shortCount(g.estimated_articles) + " headers"].filter(Boolean).join(" · ")}</small></li>;
      })}</ul> : <p>No match in the lists of your providers. Update the list below, or enter the full name.</p>}
    </div>}
  </div>;
}
