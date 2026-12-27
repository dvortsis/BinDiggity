import { useEffect, useId, useState, type KeyboardEvent } from "react";
import type { ApiClient } from "../api";
import type { ContentType, MemberExpr } from "../contracts";
import { containsText, FilterSyntaxError, MAX_TEXT, parseFilter, readFilter } from "./filterSyntax";
import { senderName, typeWords } from "./format";
import { Working } from "./Working";
import { off } from "./tip";

const PAUSE_MS = 200;
const isSender = (sender: string): MemberExpr => ({ node: "leaf", value: { op: "eq", field: "sender", value: sender } });

/** The senders that a condition stands for, in words for the button of the filter. Null for any other condition. */
export function describeSender(expr: MemberExpr): string | null {
  if (expr.node === "leaf" && expr.value.op === "eq" && expr.value.field === "sender") return "Sender: " + senderName(expr.value.value);
  const filter = readFilter(expr);
  return filter?.field === "sender" && !filter.exclude ? "Sender contains " + filter.text : null;
}

/** All senders with this text in their name or address. `*` and `?` work as in the other filters. */
function senderContains(text: string): MemberExpr {
  if (/[*?]/.test(text)) {
    try { return parseFilter({ exclude: false, field: "sender", text }); }
    catch (error) { if (!(error instanceof FilterSyntaxError)) throw error; }
  }
  return containsText("sender", text);
}

/** Finds files by a part of the sender's name or address, and names the senders that fit while it is typed. */
export function SenderFilter({ client, contentType, common, applied, onChoose }: {
  client?: Pick<ApiClient, "findSenders">; contentType: ContentType;
  /** Senders to offer before anything is typed. */
  common: readonly string[];
  applied: boolean;
  /** Null for any sender. */
  onChoose: (expr: MemberExpr | null) => void;
}) {
  const id = useId();
  const [draft, setDraft] = useState("");
  const [found, setFound] = useState<{ text: string; senders: string[]; failed?: boolean }>();
  const text = draft.trim();
  const wild = /[*?]/.test(text);
  const canFind = typeof client?.findSenders === "function";
  useEffect(() => {
    if (!text || wild || !canFind) return;
    const stop = new AbortController();
    const timer = window.setTimeout(() => {
      client!.findSenders(text, contentType, stop.signal).then(senders => { if (!stop.signal.aborted) setFound({ text, senders }); },
        () => { if (!stop.signal.aborted) setFound({ text, senders: [], failed: true }); });
    }, PAUSE_MS);
    return () => { window.clearTimeout(timer); stop.abort(); };
  }, [client, canFind, contentType, text, wild]);
  function choose(expr: MemberExpr | null) { setDraft(""); setFound(undefined); onChoose(expr); }
  /** The arrow keys go through the names. */
  function move(event: KeyboardEvent<HTMLElement>) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (!step || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const stops = [...event.currentTarget.querySelectorAll<HTMLElement>("input, .sender-choice")];
    const to = stops[stops.indexOf(event.target as HTMLElement) + step];
    if (!to) return;
    event.preventDefault(); event.stopPropagation();
    to.focus();
  }
  // The names from before stay while the next ones are read.
  const senders = !text ? common : wild ? [] : found?.senders ?? [];
  const waiting = !!text && !wild && canFind && found?.text !== text;
  return <form className="sender-filter" onKeyDown={move} onSubmit={event => { event.preventDefault(); if (text) choose(senderContains(text)); }}>
    <label htmlFor={id}>Part of a name or address</label>
    <div className="sender-search"><input id={id} type="search" maxLength={MAX_TEXT} autoComplete="off" spellCheck={false} value={draft} onChange={event => setDraft(event.target.value)} />
      <button type="submit" className="primary-btn" disabled={!text} {...off(!text && "Enter a part of the name or address first")}>Find files</button></div>
    {waiting && !senders.length ? <Working>Looking for senders…</Working>
      : text && !wild && canFind && !waiting && !senders.length && <p className="muted" role="status">{found?.failed ? "Could not look for senders. Find files still works." : `No sender of ${contentType === "unidentified" ? "files" : typeWords(contentType)} contains “${text}”.`}</p>}
    {senders.length > 0 && <div className="sender-choices" role="group" aria-label={text ? "Senders found" : "Senders in this list"} aria-busy={waiting || undefined}>
      <small>{text ? "Or choose one sender" : "Senders in this list"}</small>
      {senders.map(sender => { const name = senderName(sender);
        return <button type="button" key={sender} className="sender-choice" title={sender} onClick={() => choose(isSender(sender))}><span>{name}</span>{name !== sender.trim() && <small>{sender}</small>}</button>; })}</div>}
    {applied && <button type="button" className="quiet-btn" onClick={() => choose(null)}>Any sender</button>}
  </form>;
}
