import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ApiClient } from "../api";
import type { AboutDto } from "../contracts";
import { about } from "../test-fixtures";
import { AboutView } from "./AboutView";

let root: Root, host: HTMLDivElement;
beforeEach(() => { host = document.createElement("div"); document.body.append(host); root = createRoot(host); });
afterEach(() => { act(() => root.unmount()); host.remove(); vi.unstubAllGlobals(); });

const link = (name: string) => [...host.querySelectorAll("a")].find(a => a.textContent!.startsWith(name));
const button = (name: string) => [...host.querySelectorAll("button")].find(b => b.textContent === name)!;
async function show(answer: AboutDto) {
  await act(async () => root.render(<AboutView client={{ getAbout: async () => answer } as unknown as ApiClient} />));
}

describe("About page", () => {
  it("names the version and the build, and copies them for a report", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await show(about);
    const facts = host.querySelector("dl")!.textContent!;
    for (const part of ["1.2.3", "77ffd84", "2026", "Windows x86_64"]) expect(facts).toContain(part);
    await act(async () => button("Copy version details").click());
    expect(writeText).toHaveBeenCalledWith(`BinDiggity 1.2.3, build ${about.build!.commit} from 2026-12-25T10:49:03+00:00, Windows x86_64`);
    expect(button("Copied")).toBeTruthy();
  });

  it("opens every link outside the page", async () => {
    await show(about);
    expect(link("Source code")?.href).toBe(about.links.source);
    expect(link("Report a problem")?.href).toBe(about.links.issues);
    for (const a of host.querySelectorAll("a")) {
      expect(Object.values(about.links)).toContain(a.getAttribute("href"));
      expect([a.target, a.rel]).toEqual(["_blank", "noreferrer"]);
    }
  });

  it("offers a cup of coffee only when there is a page for it", async () => {
    await show(about);
    expect(link("Buy me a cup of coffee")).toBeUndefined();
    act(() => root.unmount()); root = createRoot(host);
    await show({ ...about, links: { ...about.links, support: "https://example.test/coffee" } });
    expect(link("Buy me a cup of coffee")?.href).toBe("https://example.test/coffee");
  });

  it("says so when the build is unknown, or when the details cannot be read", async () => {
    await show({ ...about, build: null });
    expect(host.querySelector("dl")!.textContent).toContain("Not recorded");
    act(() => root.unmount()); root = createRoot(host);
    await show({} as AboutDto);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("Version details unavailable");
    expect(host.textContent).toContain("GNU General Public License");
  });
});
