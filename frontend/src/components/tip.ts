/** One line of a tooltip: a sentence, or a label with its value. What does not apply can be left as false, null or empty. */
export type TipLine = string | readonly [label: string, value: string | number] | false | null | undefined;

const SPLIT = "\t";

/** Writes a tooltip for a `title`. The page draws labels and values in two columns, see `Tooltips`. */
export function tip(...lines: readonly TipLine[]): string | undefined {
  return lines.flatMap(line => !line ? [] : typeof line === "string" ? [line]
    : [line[0] + SPLIT + (typeof line[1] === "number" ? line[1].toLocaleString() : line[1])]).join("\n") || undefined;
}

/**
 * Why a control is off, for its tooltip and for screen readers: `<button disabled={!text} {...off(!text && "Enter a name first")}>`.
 * The first reason that applies counts. Without one, the tooltip of a control that is off says that something is still loading or being saved.
 */
export function off(...reasons: readonly (string | false | null | undefined)[]) {
  const why = reasons.find(Boolean);
  return why ? { "data-why": why, "aria-description": why } : {};
}

/** The lines of a `title`, with the value apart where there is one. */
export const tipLines = (title: string) => title.split("\n").map(line => line.split(SPLIT) as [string, string?]);
