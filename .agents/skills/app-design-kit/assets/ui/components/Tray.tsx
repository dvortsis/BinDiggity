import type { ReactNode } from "react";

/** A row between the page and the footer for something that goes on while the page is used. */
export function TrayRow({ label, phase, title, children, done, total, note, actions }: {
  label: string; phase: "running" | "done" | "failed" | "question"; title: ReactNode;
  children?: ReactNode; done?: number; total?: number | null;
  /** Progress in words. It changes too often to be read out each time. */
  note?: ReactNode; actions: ReactNode;
}) {
  const share = total ? Math.min(100, Math.floor((done ?? 0) / total * 100)) : null;
  return <section className="tray-row" aria-label={label} data-phase={phase}>
    <div className="tray-text"><div role={phase === "failed" ? "alert" : "status"}><p><strong>{title}</strong>{children && <> {children}</>}</p></div>
      {note && <p className="tray-note">{note}</p>}</div>
    <div className="row-inline">{actions}</div>
    {phase === "running" && (share === null ? <span className="tray-bar" aria-hidden="true" />
      : <span className="tray-bar" role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={share} style={{ inlineSize: share + "%" }} />)}
  </section>;
}

/** Holds the rows. More of them than fit scroll. */
export function Tray({ children }: { children: ReactNode }) {
  return <div className="tray">{children}</div>;
}
