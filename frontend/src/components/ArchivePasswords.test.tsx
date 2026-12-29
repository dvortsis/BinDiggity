import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ApiClient } from "../api";
import type { ArchivePasswordDto, FilePasswordsDto } from "../contracts";
import { ArchivePasswords } from "./ArchivePasswords";
import { ArchiveMembers } from "./FileDetails";
(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLDivElement;
const writeText = vi.fn();
const password = (value: string, over: Partial<ArchivePasswordDto> = {}): ArchivePasswordDto =>
  ({ password_id: 1, value, source: "nzb", source_name: null, ...over });
const known = (...passwords: ArchivePasswordDto[]): FilePasswordsDto => ({ passwords, encrypted: false });

async function render(client: object, node?: (client: ApiClient) => React.ReactNode) {
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  const api = client as ApiClient;
  await act(async () => root.render(node ? node(api) : <ArchivePasswords client={api} fileId="7" />));
}
async function click(label: string) {
  const button = [...host.querySelectorAll("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent) === label);
  expect(button, label).toBeTruthy();
  await act(async () => { button!.click(); });
}
const text = () => host.textContent!;

beforeEach(() => {
  writeText.mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
});
afterEach(() => {
  act(() => root.unmount()); host.remove(); vi.resetAllMocks();
  Reflect.deleteProperty(navigator, "clipboard"); Reflect.deleteProperty(document, "execCommand");
});

describe("archive passwords", () => {
  it("shows where each password came from and offers Remove only for stored ones", async () => {
    await render({ listPasswords: vi.fn().mockResolvedValue(known(password("s3cret"), password("maybe", { password_id: null, source: "subject" }),
      password("x", { password_id: 3, source: "text_file", source_name: "readme.nfo" }))) });
    expect([...host.querySelectorAll("li .grow")].map(row => row.textContent)).toEqual([
      "s3cretfrom the NZB", "maybefrom the subject, not checked", "xfrom readme.nfo, not checked"]);
    expect([...host.querySelectorAll('button[aria-label^="Remove"]')]).toHaveLength(2);
  });

  it("copies a password, also without the clipboard interface", async () => {
    await render({ listPasswords: vi.fn().mockResolvedValue(known(password("s3cret"))) });
    await click("Copy password s3cret");
    expect(writeText).toHaveBeenCalledWith("s3cret");
    expect(host.querySelector('[role="status"]')!.textContent).toBe("Copied");
    Object.defineProperty(navigator, "clipboard", { value: undefined, configurable: true });
    const execCommand = vi.fn().mockReturnValue(true);
    Object.defineProperty(document, "execCommand", { value: execCommand, configurable: true });
    await click("Copy password s3cret");
    expect(execCommand).toHaveBeenCalledWith("copy");
    expect(window.getSelection()!.toString()).toBe("s3cret");
  });

  it("adds and removes a password", async () => {
    const client = { listPasswords: vi.fn().mockResolvedValue(known()), addPassword: vi.fn().mockResolvedValue(known(password("mine", { source: "user" }))),
      removePassword: vi.fn().mockResolvedValue(known()) };
    await render(client);
    expect(text()).toContain("No password is known.");
    await click("Add password");
    const input = host.querySelector("input")!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "mine");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => { host.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    expect(client.addPassword).toHaveBeenCalledWith("7", "mine");
    expect(text()).toContain("added by you");
    await click("Remove password mine");
    expect(client.removePassword).not.toHaveBeenCalled();
    await click("Confirm Remove password");
    expect(client.removePassword).toHaveBeenCalledWith("7", 1);
    expect(text()).toContain("No password is known.");
  });

  it("reads text files only when asked and says what they held", async () => {
    const searchPasswords = vi.fn().mockResolvedValueOnce({ ...known(), searched: [] })
      .mockResolvedValueOnce({ ...known(), searched: ["readme.nfo"] })
      .mockResolvedValueOnce({ ...known(password("s3cret", { source: "text_file", source_name: "readme.nfo" })), searched: ["readme.nfo"] })
      .mockRejectedValueOnce(new Error("Offline mode is on."));
    await render({ listPasswords: vi.fn().mockResolvedValue(known()), searchPasswords });
    expect(searchPasswords).not.toHaveBeenCalled();
    for (const expected of ["No text file was posted with this archive.", "No other password in readme.nfo.", "Found in readme.nfo.", "Offline mode is on."]) {
      await click("Look in this set’s text files");
      expect(text()).toContain(expected);
    }
    expect(text()).toContain("s3cret");
  });

  it("shows flagged archive paths from the list and replaces them after inspection", async () => {
    const entries = [{ entry_id: 2, member_path: "safe.txt", format: "zip", uncompressed_bytes: 4, compressed_bytes: 3 }];
    const inspectArchive = vi.fn().mockResolvedValueOnce({ entries, has_dangerous_entries: true, dangerous_entries: ["new.cmd"] })
      .mockResolvedValueOnce({ entries });
    await render({ listPasswords: vi.fn().mockResolvedValue(known()), inspectArchive,
      listArchiveEntries: vi.fn().mockResolvedValue({ entries, has_dangerous_entries: true, dangerous_entries: ["bin/a.exe", "b.scr"] }) },
      client => <ArchiveMembers client={client} fileId="7" />);
    await click("Show contents");
    expect(inspectArchive).not.toHaveBeenCalled();
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("bin/a.exe");
    expect(text()).toContain("b.scr");
    await click("Read again");
    expect(text()).toContain("new.cmd");
    expect(text()).not.toContain("b.scr");
    await click("Read again");
    expect(text()).not.toContain("Potentially dangerous files");
  });

  it("leads from an encrypted member to the password block", async () => {
    const entry = { entry_id: 1, file_id: "7", format: "rar5", member_path: "a.mkv", uncompressed_bytes: 1, compressed_bytes: 1, encrypted: true, observed_at_utc: 1 };
    await render({ listPasswords: vi.fn().mockResolvedValue(known()), listArchiveEntries: vi.fn().mockResolvedValue({ entries: [entry] }) },
      client => <ArchiveMembers client={client} fileId="7" />);
    await click("Show contents");
    expect(text()).toContain("This archive is encrypted. No password is known.");
    await click("a.mkv is encrypted. Go to the password");
    expect(document.activeElement?.className).toBe("archive-passwords");
  });
});
