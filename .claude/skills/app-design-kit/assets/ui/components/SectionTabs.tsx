import { useId, type ReactNode } from "react";
import { ignoreKey } from "./interaction";

/** Tabs with arrow keys, Home and End. `vertical` puts them beside the panel. */
export function SectionTabs<T extends string>({ label, tabs, value, change, children, labels, icons, vertical = false }: {
  label: string; tabs: readonly T[]; value: T; change: (value: T) => void; children: ReactNode;
  labels?: Partial<Record<T, ReactNode>>; icons?: Partial<Record<T, ReactNode>>; vertical?: boolean;
}) {
  const id = useId();
  return <div className="workspace-section" data-orientation={vertical ? "vertical" : undefined}>
    <div className="tablist section-tabs" role="tablist" aria-label={label} aria-orientation={vertical ? "vertical" : undefined}>
      {tabs.map((tab, i) => <button type="button" key={tab} id={id + i} role="tab" aria-selected={tab === value}
        tabIndex={tab === value ? 0 : -1} aria-controls={id + "-panel"} onClick={() => change(tab)}
        onKeyDown={e => {
          if (ignoreKey(e.nativeEvent) || e.ctrlKey || e.shiftKey || e.altKey) return;
          const keys: Record<string, number> = vertical ? { ArrowUp: i - 1, ArrowDown: i + 1, Home: 0, End: tabs.length - 1 }
            : { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: tabs.length - 1 };
          const index = keys[e.key] as number | undefined;
          if (index === undefined) return;
          e.preventDefault();
          const next = (index + tabs.length) % tabs.length;
          change(tabs[next]); document.getElementById(id + next)?.focus();
        }}>{icons?.[tab]}{labels?.[tab] ?? tab}</button>)}
    </div>
    <div tabIndex={0} role="tabpanel" id={id + "-panel"} aria-labelledby={id + tabs.indexOf(value)}>{children}</div>
  </div>;
}
