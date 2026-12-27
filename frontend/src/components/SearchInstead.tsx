import type { BrowseQuery } from "./BrowseQueryControls";
import { addCondition, containsText, MAX_TEXT, type TextField } from "./filterSyntax";

const PLACES: readonly (readonly [TextField, string])[] = [["sender", "Senders"], ["filename", "File names"], ["subject", "Subjects"]];

/** The search finds whole words. When it finds none, a part of a word may still be in a name. */
export function SearchInstead({ query, onQueryChange }: { query: BrowseQuery; onQueryChange: (query: BrowseQuery) => void }) {
  const text = query.phrase.trim();
  if (!text || text.length > MAX_TEXT) return null;
  return <div className="search-instead"><p>The search looks for whole words. Look for “{text}” inside words too?</p>
    <div className="row-inline">{PLACES.map(([field, label]) => <button type="button" key={field} onClick={() => onQueryChange({ ...query, phrase: "",
      ast: { ...query.ast, member_selector: addCondition(query.ast.member_selector, containsText(field, text)) } })}>{label}</button>)}</div></div>;
}
