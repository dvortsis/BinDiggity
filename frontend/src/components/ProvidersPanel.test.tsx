import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiClient } from "../api";
import type { ConnectionReportDto, DraftTestResponse, ProviderDto } from "../contracts";
import { ProvidersPanel } from "./ProvidersPanel";

const stage = (name: string, status: "passed" | "failed" | "skipped", detail = "") => ({ stage: name, status, elapsed_ms: 5, detail });
const report = (ok: boolean, stages: ReturnType<typeof stage>[], capabilities: string[] = []) =>
  ({ ok, stages, capabilities }) as unknown as ConnectionReportDto;
const passed = report(true, [stage("local_limits", "passed", "The limit is 1."), stage("dns", "passed"), stage("sign_in", "passed"), stage("group", "skipped")]);
const saved: ProviderDto = { endpoint_id: "7", name: "Primary", host: "news.example.org", port: 563, tls_mode: "implicit_tls",
  role: "primary", max_connections: 4, has_credentials: true, credentials_locked: false };

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.body.appendChild(document.createElement("div")); root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

async function mount(providers: ProviderDto[] = []) {
  const client = new ApiClient();
  const test = vi.spyOn(client, "testProviderDraft");
  const create = vi.spyOn(client, "createProvider");
  const update = vi.spyOn(client, "updateProvider");
  const refresh = vi.spyOn(client, "refreshProviders");
  await act(async () => root.render(<ProvidersPanel client={client} providers={providers} onChanged={async () => {}} />));
  return { test, create, update, refresh };
}
function button(name: string) {
  const found = [...host.querySelectorAll("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent?.trim()) === name);
  if (!found) throw new Error("Missing button " + name);
  return found;
}
const click = (name: string) => act(async () => button(name).click());
async function type(name: string, value: string) {
  const input = host.querySelector<HTMLInputElement>(`form [name="${name}"]`)!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const result = () => host.querySelector(".connection-report");

describe("CFW-003 testing a provider before it is saved", () => {
  it("tests the entered settings without saving them", async () => {
    const { test, create } = await mount();
    test.mockResolvedValue({ report: passed, credentials: "entered" } satisfies DraftTestResponse);
    await type("host", "news.example.org");
    await type("username", "reader");
    await type("password", "secret");
    await click("Test connection");
    expect(test.mock.calls[0][0]).toMatchObject({ endpoint_id: undefined, host: "news.example.org", port: 563,
      tls_mode: "implicit_tls", username: "reader", password: "secret" });
    expect(create).not.toHaveBeenCalled();
    expect(result()?.textContent).toContain("The connection works.");
    expect(result()?.textContent).toContain("They are not saved yet.");
    expect(result()?.textContent).not.toContain("secret");
    // Steps that did not run, and the free slot of the test's own connection, are not results.
    expect(result()?.querySelectorAll("tbody tr")).toHaveLength(2);
  });

  it("says which step failed and what to check, and drops the result when the settings change", async () => {
    const { test } = await mount();
    test.mockResolvedValue({ report: report(false, [stage("dns", "passed"), stage("sign_in", "failed", "Refused.")]), credentials: "entered" });
    await type("host", "news.example.org");
    await type("username", "reader");
    await type("password", "wrong");
    await click("Test connection");
    expect(result()?.textContent).toContain("The connection test failed.");
    expect(result()?.textContent).toContain("Check the user name and password.");
    await type("password", "right");
    expect(result()).toBeNull();
  });

  it("needs a host and a complete login before it contacts anything", async () => {
    const { test } = await mount();
    await click("Test connection");
    await type("host", "news.example.org");
    await type("username", "reader");
    await click("Test connection");
    expect(test).not.toHaveBeenCalled();
    expect(host.querySelector('[role="alert"]')?.textContent).toBe("Enter both a user name and a password.");
  });

  it("does not claim a sign-in that was not tested", async () => {
    const { test } = await mount();
    test.mockResolvedValue({ report: report(true, [stage("dns", "passed")], ["AUTHINFO"]), credentials: "none" });
    await type("host", "news.example.org");
    await click("Test connection");
    expect(result()?.textContent).toContain("sign-in was not tested");
    expect(result()?.textContent).not.toContain("The connection works.");
  });

  it("refreshes the providers and says what that started", async () => {
    await mount([]);
    expect(host.textContent).not.toContain("Refresh providers");
    act(() => root.unmount());
    root = createRoot(host);
    const { refresh } = await mount([saved]);
    refresh.mockResolvedValueOnce({ restarted_jobs: 2, resumed_jobs: 0 });
    await click("Refresh providers");
    expect(host.textContent).toContain("Refreshed the providers. Restarted 2 jobs.");
    refresh.mockRejectedValueOnce(new Error("offline"));
    await click("Refresh providers");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
  });

  it("explains that a stored login stays with its server when the host changes", async () => {
    const { test, update } = await mount([saved]);
    test.mockResolvedValue({ report: passed, credentials: "none" });
    await click("Edit Primary");
    await type("host", "other.example.org");
    await click("Test connection");
    expect(test.mock.calls[0][0]).toMatchObject({ endpoint_id: "7", host: "other.example.org" });
    expect(result()?.textContent).toContain("belong to the earlier host");
    expect(update).not.toHaveBeenCalled();
  });

  it("stops a running test without showing an error", async () => {
    const { test } = await mount();
    test.mockImplementation((_draft, signal) => new Promise((_, reject) =>
      signal!.addEventListener("abort", () => reject(new DOMException("Stopped", "AbortError")))));
    await type("host", "news.example.org");
    await click("Test connection");
    expect(host.textContent).toContain("Testing the connection.");
    await click("Stop test");
    expect(button("Test connection")).toBeTruthy();
    expect(result()).toBeNull();
    expect(host.querySelector('[role="alert"]')).toBeNull();
  });
});

it("opens the form on request, and returns focus to the button that opened it", async () => {
  await mount([saved]);
  expect(host.querySelector("form")).toBeNull();
  button("Add provider").focus();
  await click("Add provider");
  expect(document.activeElement).toBe(host.querySelector('[name="name"]'));
  await click("Cancel");
  expect(host.querySelector("form")).toBeNull();
  expect(document.activeElement?.textContent).toBe("Add provider");
});
