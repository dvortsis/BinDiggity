import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useSingleOpening } from "./interaction";
import { ProgressBar, progressOf } from "./ProgressBar";
import { off, tip } from "./tip";
import { Tooltips } from "./Tooltips";

let host: HTMLElement, root: Root;
beforeEach(() => {
  vi.useFakeTimers();
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); });

const tooltip = () => document.querySelector(".tooltip");
const point = (element: Element, type = "pointerover") => element.dispatchEvent(new MouseEvent(type, { bubbles: true, clientX: 5 }));
const wait = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });
function show(title: string | undefined, text = "81.5%") {
  act(() => root.render(<><Tooltips /><button type="button" title={title}>{text}</button><p>Elsewhere</p></>));
  return host.querySelector("button")!;
}

it("draws the lines of a title, with labels and values apart, and gives the title back", () => {
  const title = tip("The whole newsgroup", ["Headers read", 142_000_000], null, false, ["Read", "81.5%"])!;
  const button = show(title);
  point(button);
  expect(tooltip()).toBeNull();
  wait(500);
  expect(Array.from(tooltip()!.children, line => line.textContent)).toEqual(["The whole newsgroup", "Headers read 142,000,000", "Read 81.5%"]);
  expect(tooltip()!.querySelectorAll(".tooltip-row > b")).toHaveLength(2);
  // Otherwise the browser would draw its own one too.
  expect(button.title).toBe("");
  point(host.querySelector("p")!);
  wait(200);
  expect(tooltip()).toBeNull();
  expect(button.title).toBe(title);
});

it("stays open while the pointer is on it, and closes with Escape", () => {
  const button = show("Pause this crawl");
  point(button);
  wait(500);
  point(host.querySelector("p")!);
  point(tooltip()!);
  wait(500);
  expect(tooltip()).not.toBeNull();
  act(() => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(tooltip()).toBeNull();
});

it("stays while the pointer goes over the parts of the element, and gives way to a tooltip inside it", () => {
  act(() => root.render(<><Tooltips /><button type="button" title="Your providers"><b>2 of 3</b><i title="No connection">!</i></button></>));
  point(host.querySelector("button")!);
  point(host.querySelector("b")!);
  wait(500);
  expect(tooltip()!.textContent).toBe("Your providers");
  point(host.querySelector("i")!);
  wait(500);
  expect(tooltip()!.textContent).toBe("No connection");
});

it("opens for the keyboard and describes the element, but not after a click", () => {
  const button = show("Pause this crawl");
  act(() => button.focus());
  wait(500);
  expect(tooltip()).toBeNull();
  act(() => button.blur());
  act(() => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true })); button.focus(); });
  wait(500);
  expect(button.getAttribute("aria-describedby")).toBe(tooltip()!.id);
  act(() => button.blur());
  wait(200);
  expect(tooltip()).toBeNull();
  expect(button.hasAttribute("aria-describedby")).toBe(false);
});

it("follows a title that changes or goes away, and says nothing that is there to read already", async () => {
  const button = show("4,225,000 headers");
  point(button);
  wait(500);
  show("4,401,647 headers");
  await act(async () => {});
  expect(tooltip()!.textContent).toBe("4,401,647 headers");
  show(undefined);
  await act(async () => {});
  expect(tooltip()).toBeNull();
  expect(button.hasAttribute("title")).toBe(false);
  show("81.5%");
  point(host.querySelector("p")!);
  point(button);
  wait(500);
  expect(tooltip()).toBeNull();
});

it("says why a control is off, until it can be used", async () => {
  const draw = (disabled: boolean, reason: string | false, title?: string) => act(() => root.render(<><Tooltips />
    <button type="button" title={title} disabled={disabled} {...off(false, reason)}>Save</button><p>Elsewhere</p></>));
  const lines = () => Array.from(tooltip()!.children, line => line.textContent);
  draw(true, "Enter a name first", "Keeps this search");
  const button = host.querySelector("button")!;
  expect(button.getAttribute("aria-description")).toBe("Enter a name first");
  point(button);
  wait(500);
  expect(lines()).toEqual(["Keeps this search", "Enter a name first"]);
  draw(false, false, "Keeps this search");
  await act(async () => { await Promise.resolve(); });
  expect(lines()).toEqual(["Keeps this search"]);
  // Without a reason of its own it waits for something, and nothing is left behind on it afterwards.
  draw(true, false);
  await act(async () => { await Promise.resolve(); });
  point(host.querySelector("p")!);
  wait(200);
  point(button);
  wait(500);
  expect(lines()).toEqual(["Something is still loading or being saved"]);
  point(host.querySelector("p")!);
  wait(200);
  expect(button.hasAttribute("title")).toBe(false);
});

it("moves a bar only while work goes on", () => {
  const states = (["running", "queued", "paused", "failed", "cancelled", "succeeded"] as const).map(progressOf);
  expect(states).toEqual(["active", "waiting", "paused", "failed", "stopped", "done"]);
  act(() => root.render(<ProgressBar value={3} max={4} state="paused" label="Crawl of alt.photos" />));
  const bar = host.querySelector<HTMLElement>(".progress")!;
  expect([bar.dataset.state, bar.style.getPropertyValue("--done")]).toEqual(["paused", "75%"]);
  expect(host.querySelector("progress")!.getAttribute("aria-label")).toBe("Crawl of alt.photos");
  // Nobody knows how much there is to do.
  act(() => root.render(<ProgressBar label="Crawl of alt.photos" />));
  expect(host.querySelector("progress")!.hasAttribute("value")).toBe(false);
  expect(host.querySelector(".progress-fill")).toBeNull();
});

it("takes a double click on a button that opens something for one", () => {
  const opened = vi.fn(), next = vi.fn();
  function Page() {
    useSingleOpening();
    return <><button type="button" aria-expanded={false} onClick={opened}><b>Settings</b></button><button type="button" onClick={next}>Next</button></>;
  }
  act(() => root.render(<Page />));
  const [settings, forward] = host.querySelectorAll("button");
  for (const detail of [1, 2]) act(() => {
    settings.firstElementChild!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail }));
    forward.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail }));
  });
  expect(opened).toHaveBeenCalledTimes(1);
  expect(next).toHaveBeenCalledTimes(2);
});
