import { useId, useRef, type KeyboardEvent, type ReactNode } from "react";
import type { PictureChoice, PictureSize, PlaybackPlanDto, SubtitleListDto } from "../contracts";
import { CheckIcon, ChevronDownIcon, QualityIcon, SubtitlesIcon } from "../components/Icons";
import { trackLabel } from "./subtitles";

interface Option { value: string; label: string; hint?: string; disabled?: boolean }

/** A button that opens a menu of choices. A choice that cannot be used stays in reach, so that its reason can be read. */
function OptionMenu({ label, icon, value, active, checked, options, onChoose, onOpen, children }: {
  label: string; icon: ReactNode; value?: string; active?: boolean; checked: string; options: readonly Option[];
  onChoose: (value: string) => void; onOpen?: () => void; children?: ReactNode;
}) {
  const id = useId();
  const menu = useRef<HTMLDivElement>(null);
  const items = () => Array.from(menu.current?.querySelectorAll<HTMLElement>('[role="menuitemradio"], [role="menuitem"]') ?? []);
  function onKeyDown(event: KeyboardEvent) {
    // The viewer around this menu moves to another file with the arrow keys.
    if (event.key.startsWith("Arrow") || event.key === "Home" || event.key === "End") event.stopPropagation();
    const all = items();
    const at = all.indexOf(document.activeElement as HTMLElement);
    const next = event.key === "ArrowDown" ? (at + 1) % all.length : event.key === "ArrowUp" ? (at - 1 + all.length) % all.length :
      event.key === "Home" ? 0 : event.key === "End" ? all.length - 1 : null;
    if (next === null) return;
    event.preventDefault();
    all[next]?.focus();
  }
  return <>
    <button type="button" className="pill pill-menu player-menu-button" popoverTarget={id} aria-haspopup="menu"
      aria-label={value ? `${label}: ${value}` : label} title={label} data-active={active || undefined}>
      {icon}<span className="player-menu-label">{label}{value && <span className="player-menu-value">{value}</span>}</span><ChevronDownIcon size={16} />
    </button>
    <div id={id} ref={menu} role="menu" aria-label={label} popover="auto" className="panel browse-popover menu-popover player-menu" onKeyDown={onKeyDown}
      onToggle={event => {
        if (event.newState !== "open") return;
        (items().find(item => item.ariaChecked === "true") ?? items()[0])?.focus();
        onOpen?.();
      }}>
      {options.map(option => <button key={option.value} type="button" role="menuitemradio" aria-checked={option.value === checked} tabIndex={-1}
        aria-disabled={option.disabled || undefined} onClick={() => {
          if (option.disabled) return;
          menu.current?.hidePopover?.();
          onChoose(option.value);
        }}>
        <span className="player-menu-mark">{option.value === checked && <CheckIcon size={16} />}</span>
        <span>{option.label}{option.hint && <small>{option.hint}</small>}</span></button>)}
      {children}
    </div>
  </>;
}

const LOOK_FAILED: Partial<Record<SubtitleListDto["inside"], string>> = {
  too_large: "Download the video to use its subtitles.",
  unavailable: "Couldn't look inside this video.",
};

export function SubtitleMenu({ list, looking, selected, state, onSelect, onOpen }: {
  list: SubtitleListDto; looking: boolean; selected: string | null; state: "loading" | "shown" | "failed";
  onSelect: (track: string | null) => void; onOpen: () => void;
}) {
  const options: Option[] = [{ value: "", label: "Off" }, ...list.tracks.map(track => ({
    value: track.id, label: trackLabel(track), disabled: !track.playable,
    hint: !track.playable ? "Picture subtitles can't be shown." : track.id !== selected ? undefined :
      state === "loading" ? "Reading subtitles…" : state === "failed" ? "Couldn't read this track." : undefined,
  }))];
  const note = looking ? "Looking for subtitles…" : LOOK_FAILED[list.inside] ?? (list.tracks.length ? null : "No subtitles found.");
  return <OptionMenu label="Subtitles" icon={<SubtitlesIcon size={16} />} active={selected !== null} checked={selected ?? ""}
    options={options} onChoose={value => onSelect(value || null)} onOpen={onOpen}>
    {note && <p className="player-menu-note" role="status">{note}</p>}
  </OptionMenu>;
}

const SIZES: readonly PictureSize[] = ["720p", "480p", "360p"];

export function QualityMenu({ plan, looking, choice, current, busy, onChoose, onOpen, onAllow }: {
  /** Null until the video was looked into. */
  plan: PlaybackPlanDto | null; looking: boolean; choice: PictureChoice; current: PictureSize | null; busy: boolean;
  onChoose: (choice: PictureChoice) => void; onOpen: () => void; onAllow: () => void;
}) {
  const known = !!plan && plan.height !== null;
  const off = known && !plan.transcode_enabled;
  const sizes = known ? plan.sizes : [];
  const options: Option[] = [
    { value: "auto", label: "Auto", hint: choice === "auto" && current ? `Now ${current}` : undefined },
    { value: "original", label: "Original", disabled: known && !plan.original_plays,
      hint: known && !plan.original_plays ? "This browser can't show it." : undefined },
    ...SIZES.filter(size => sizes.includes(size)).map(size => ({ value: size, label: size, disabled: off })),
  ];
  const note = looking ? "Looking at the video…" : !plan ? null : !known ? "Download the video to use a smaller picture." :
    !sizes.length ? "This picture can't be made smaller." : off ? "Smaller sizes are converted while you watch, which is off in Settings." : null;
  return <OptionMenu label="Quality" icon={<QualityIcon size={16} />} active={choice !== "auto"} checked={choice} options={options}
    value={choice === "auto" ? "Auto" : choice === "original" ? "Original" : choice}
    onChoose={value => onChoose(value as PictureChoice)} onOpen={onOpen}>
    {note && <p className="player-menu-note" role="status">{note}</p>}
    {off && sizes.length > 0 && !looking && <button type="button" role="menuitem" tabIndex={-1} disabled={busy} onClick={onAllow}>Allow video conversion</button>}
  </OptionMenu>;
}
