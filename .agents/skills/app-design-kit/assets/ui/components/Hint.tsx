import { useId } from "react";
import { InfoIcon } from "./Icons";
import { tip } from "./tip";

/** Details that are good to know and not needed to go on, behind an (i). The pointer shows them, and a press or a tap keeps them open.
 *  Never for a warning, or for what happens to someone's files: that stays on the page. */
export function Hint({ about, lines }: { about: string; lines: readonly string[] }) {
  const id = useId();
  return <span className="hint"><button type="button" className="hint-button" popoverTarget={id} aria-label={"More about " + about} title={tip(...lines)}><InfoIcon size={16} /></button>
    <span id={id} popover="auto" className="panel browse-popover hint-popover">{lines.map(line => <span key={line}>{line}</span>)}</span></span>;
}
