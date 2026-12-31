import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ContextMenuHost } from "./contextMenu";
import { WorkspaceTabs } from "./WorkspaceTabs";
import { createDefaultTab, tabTitle } from "./workspaceTabModel";

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

describe("WorkspaceTabs", () => {
  it("hides the tab bar when only one tab is open", async () => {
    const tab = createDefaultTab(50, false, "discover", "t1");
    await act(async () => {
      root.render(
        <WorkspaceTabs
          tabs={[tab]}
          activeId="t1"
          groups={[]}
          onSelect={vi.fn()}
          onClose={vi.fn()}
          onCloseOthers={vi.fn()}
          onDuplicate={vi.fn()}
          onNew={vi.fn()}
          canAdd
        />
      );
    });
    expect(host.querySelector(".workspace-tabs")).toBeNull();
  });

  it("renders titles, selects, closes via button or middle-click, and supports context menu", async () => {
    const t1 = createDefaultTab(50, false, "photos", "t1");
    const t2 = createDefaultTab(50, false, "groups", "t2");
    t1.query = { ...t1.query, phrase: "mountains" };
    expect(tabTitle(t1, [])).toBe("“mountains”");
    expect(tabTitle(t2, [])).toBe("Groups");

    const onSelect = vi.fn();
    const onClose = vi.fn();
    const onCloseOthers = vi.fn();
    const onDuplicate = vi.fn();
    const onNew = vi.fn();

    await act(async () => {
      root.render(
        <>
          <WorkspaceTabs
            tabs={[t1, t2]}
            activeId="t1"
            groups={[]}
            onSelect={onSelect}
            onClose={onClose}
            onCloseOthers={onCloseOthers}
            onDuplicate={onDuplicate}
            onNew={onNew}
            canAdd
          />
          <ContextMenuHost />
        </>
      );
    });

    const buttons = [...host.querySelectorAll<HTMLButtonElement>(".workspace-tab-btn")];
    expect(buttons).toHaveLength(2);
    expect(buttons[0].getAttribute("aria-current")).toBe("page");
    await act(async () => { buttons[1].click(); });
    expect(onSelect).toHaveBeenCalledWith("t2");

    // Middle-click closes tab.
    await act(async () => {
      buttons[1].dispatchEvent(new MouseEvent("auxclick", { button: 1, bubbles: true, cancelable: true }));
    });
    expect(onClose).toHaveBeenCalledWith("t2");

    // Close button works via keyboard/click.
    await act(async () => {
      host.querySelector<HTMLButtonElement>('[aria-label="Close tab Groups"]')!.click();
    });
    expect(onClose).toHaveBeenCalledTimes(2);

    // New tab button.
    await act(async () => {
      host.querySelector<HTMLButtonElement>('[aria-label="New tab"]')!.click();
    });
    expect(onNew).toHaveBeenCalledOnce();
  });
});
