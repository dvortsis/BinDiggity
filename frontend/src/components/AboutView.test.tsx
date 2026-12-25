import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ApiClient } from "../api";
import type { AboutDto } from "../contracts";
import { about } from "../test-fixtures";
import { AboutView } from "./AboutView";

let root: Root, host: HTMLDivElement;
beforeEach(() => {
  // jsdom lacks the native dialog methods.
  Object.assign(HTMLDialogElement.prototype, { showModal(this: HTMLDialogElement) { this.open = true; }, close(this: HTMLDialogElement) { this.open = false; } });
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
});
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

  it("loads the tip form only after a click, and removes it again", async () => {
    await show(about);
    expect(host.querySelector("iframe")).toBeNull();
    await act(async () => button("Leave a tip on Ko-fi").click());
    const form = document.querySelector<HTMLIFrameElement>("dialog iframe")!;
    expect(form.src).toBe("https://example.test/tips/?hidefeed=true&widget=true&embed=true&preview=true");
    // It must never replace the application in this tab.
    expect(form.getAttribute("sandbox")).not.toContain("top-navigation");
    expect(form.getAttribute("sandbox")).toContain("allow-popups-to-escape-sandbox");
    await act(async () => document.querySelector<HTMLButtonElement>('dialog button[aria-label="Close"]')!.click());
    expect(document.querySelector("iframe")).toBeNull();
  });

  it("opens the tip page in the browser from the app window, which reaches no payment service", async () => {
    vi.stubGlobal("ipc", {});
    await show(about);
    expect(link("Leave a tip on Ko-fi")?.href).toBe(about.links.support);
    expect(button("Leave a tip on Ko-fi")).toBeUndefined();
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
