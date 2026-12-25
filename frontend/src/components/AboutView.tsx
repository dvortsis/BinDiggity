import { useEffect, useState, type ReactNode } from "react";
import type { ApiClient } from "../api";
import type { AboutDto } from "../contracts";
import { copyText } from "./editMenu";
import { formatUtc } from "./format";
import { CodeIcon, CoffeeIcon, DownloadIcon, ExternalIcon, HistoryIcon, ReportIcon } from "./Icons";
import { ReadStatus, useResource } from "./WorkspacePanels";

const COPIED_MS = 2000;
const SYSTEMS: Record<string, string> = { windows: "Windows", linux: "Linux", macos: "macOS" };

function systemName(system: string) {
  const [os, ...rest] = system.split(" ");
  return [SYSTEMS[os] ?? os, ...rest].join(" ");
}

/** One line for a problem report. The time keeps its offset, so that it means the same to every reader. */
function reportLine({ version, build, system }: AboutDto) {
  return `BinDiggity ${version}, ${build ? `build ${build.commit} from ${build.committed_at}` : "unknown build"}, ${systemName(system)}`;
}

/** The app window hands these addresses to the web browser. It knows them from the server, so take none from elsewhere. */
function WebLink({ href, className, children }: { href: string; className?: string; children: ReactNode }) {
  return <a href={href} className={className} target="_blank" rel="noreferrer">{children}<span className="visually-hidden"> (opens in your browser)</span></a>;
}

function CopyDetails({ about }: { about: AboutDto }) {
  const [result, setResult] = useState("");
  useEffect(() => {
    if (!result) return;
    const timer = window.setTimeout(() => setResult(""), COPIED_MS);
    return () => window.clearTimeout(timer);
  }, [result]);
  return <><button type="button" onClick={() => copyText(reportLine(about)).then(() => setResult("Copied"), () => setResult("Could not copy"))}>
    {result || "Copy version details"}</button><span role="status" className="visually-hidden">{result}</span></>;
}

function Links({ links }: { links: AboutDto["links"] }) {
  const rows = [
    { href: links.source, icon: CodeIcon, name: "Source code", text: "The project on GitHub." },
    { href: links.changes, icon: HistoryIcon, name: "Latest changes", text: "Compare the newest entry with your build to see whether you are up to date." },
    { href: links.guide, icon: DownloadIcon, name: "Installation guide", text: "Windows, Docker, Unraid and Linux." },
    { href: links.issues, icon: ReportIcon, name: "Report a problem", text: "Copy the version details first and add them to your report. Everyone can read it." },
  ];
  return <ul className="member-list about-links">{rows.map(row => <li key={row.name}><row.icon />
    <div><WebLink href={row.href}>{row.name}<ExternalIcon size={14} /></WebLink><p>{row.text}</p></div></li>)}</ul>;
}

export function AboutView({ client }: { client: ApiClient }) {
  const read = useResource(async () => {
    const about = await client.getAbout();
    if (!about?.version || !about.links?.source) throw new Error("Version details unavailable.");
    return about;
  });
  const about = read.data;
  return <div className="settings-stack">
    <section className="panel about-panel"><img src="/branding/logos/about-logo.webp" alt="" width="420" height="420" />
      <div><h2>BinDiggity</h2><p className="about-tagline">No diggity. Just binaries.</p>
        <ReadStatus {...read} loading={!about && !read.error} retry={read.refresh} />
        {about && <><dl className="about-facts">
          <div><dt>Version</dt><dd>{about.version}</dd></div>
          <div><dt>Build</dt><dd>{about.build ? <><code title={about.build.commit}>{about.build.commit.slice(0, 7)}</code> from {formatUtc(Date.parse(about.build.committed_at) / 1000)}</>
            : "Not recorded. It was built without its Git history."}</dd></div>
          <div><dt>Runs on</dt><dd>{systemName(about.system)}</dd></div></dl>
          <div className="form-actions">
            {about.links.support && <WebLink href={about.links.support} className="primary-btn"><CoffeeIcon size={18} />Buy me a cup of coffee</WebLink>}
            <CopyDetails about={about} /></div></>}
      </div></section>
    <div className="section-columns">
      {about && <section className="panel"><h2>On the web</h2><Links links={about.links} /></section>}
      <section className="panel"><h2>Your data and the license</h2>
        <p>Your catalog, settings and downloads stay in your own data folder. BinDiggity contacts only the news servers that you add.
          It sends no usage data and does not look for new versions.</p>
        <p>It uses no AI or machine learning libraries, models or services.</p>
        <p>BinDiggity is free software under the {about ? <WebLink href={about.links.license}>GNU General Public License</WebLink> : "GNU General Public License"}, version 3 or later. It comes without any warranty.</p>
        <p>Videos are converted with FFmpeg, under the GNU Lesser General Public License. The licenses of all included software are in the <code>third-party</code> folder of the installation.</p>
      </section></div>
  </div>;
}
