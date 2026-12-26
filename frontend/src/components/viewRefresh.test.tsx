import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { useLiveRefresh } from "./liveRefresh";
import { useViewRefresh, type ViewRefresh } from "./viewRefresh";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const settle = () => act(async () => { await new Promise(done => setTimeout(done, 20)); });

it("does not wait for a list that is left while it is being read", async () => {
  const answers: (() => void)[] = [];
  const read = vi.fn(() => new Promise<boolean>(done => answers.push(() => done(true))));
  const status = vi.fn();
  let live!: ReturnType<typeof useLiveRefresh>, view!: ViewRefresh;
  function Page({ shown }: { shown: boolean }) {
    live = useLiveRefresh(read, shown);
    view = useViewRefresh(true, status);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Page shown />));
  // A read of a crawl is under way, so the one that Refresh asks for has to wait its turn.
  await act(async () => live.request()); await settle();
  expect(read).toHaveBeenCalledTimes(1);
  await act(async () => view.refresh());
  expect(view.busy).toBe(true);
  await act(async () => root.render(<Page shown={false} />)); await settle();
  expect(view.busy).toBe(false);
  await act(async () => answers[0]()); await settle();
  expect(read).toHaveBeenCalledTimes(1);
  // The list is shown again, and Refresh works as before.
  await act(async () => root.render(<Page shown />)); await settle();
  await act(async () => view.refresh());
  expect(view.busy).toBe(true);
  for (let i = 1; i < 4; i++) { await act(async () => answers[i]?.()); await settle(); }
  expect(view.busy).toBe(false);
  expect(status).toHaveBeenLastCalledWith("Refreshed.");
  act(() => root.unmount());
});

it("does not read a list that is left before its turn", async () => {
  const read = vi.fn(async () => true);
  let live!: ReturnType<typeof useLiveRefresh>;
  function Page({ shown }: { shown: boolean }) { live = useLiveRefresh(read, shown); return null; }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Page shown />));
  act(() => { live.request(); root.render(<Page shown={false} />); });
  await settle();
  expect(read).not.toHaveBeenCalled();
  act(() => root.unmount());
});
