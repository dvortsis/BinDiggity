import { useEffect, useRef } from "react";
import type { NewsgroupDto } from "../contracts";
import { openMenu } from "./contextMenu";
import { CloseIcon, ExternalIcon, PlusIcon } from "./Icons";
import { tabIcon, tabTitle, type WorkspaceTab } from "./workspaceTabModel";

export interface WorkspaceTabsProps {
  tabs: readonly WorkspaceTab[];
  activeId: string;
  groups: readonly NewsgroupDto[];
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  onCloseOthers: (id: string) => void;
  onDuplicate: (id: string) => void;
  onNew: () => void;
  canAdd: boolean;
}

export function WorkspaceTabs({
  tabs, activeId, groups, onSelect, onClose, onCloseOthers, onDuplicate, onNew, canAdd,
}: WorkspaceTabsProps) {
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const active = listRef.current?.querySelector<HTMLElement>('[aria-current="page"]');
    active?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [activeId, tabs.length]);

  if (tabs.length <= 1) return null;

  return (
    <nav className="workspace-tabs" aria-label="Workspace tabs">
      <div className="workspace-tabs-scroll" ref={listRef}>
        {tabs.map(tab => {
          const active = tab.id === activeId;
          const title = tabTitle(tab, groups);
          const Icon = tabIcon(tab);
          return (
            <div
              key={tab.id}
              className="workspace-tab"
              data-active={active || undefined}
              onContextMenu={e => openMenu(e, () => [
                { label: "Duplicate tab", icon: ExternalIcon, disabled: !canAdd, run: () => onDuplicate(tab.id) },
                "separator",
                { label: "Close tab", icon: CloseIcon, run: () => onClose(tab.id) },
                { label: "Close other tabs", disabled: tabs.length <= 1, run: () => onCloseOthers(tab.id) },
              ], title)}
            >
              <button
                type="button"
                className="workspace-tab-btn"
                aria-current={active ? "page" : undefined}
                title={title}
                onClick={() => onSelect(tab.id)}
                onAuxClick={e => { if (e.button === 1) { e.preventDefault(); onClose(tab.id); } }}
              >
                <Icon size={15} />
                <span className="workspace-tab-label">{title}</span>
              </button>
              <button
                type="button"
                className="workspace-tab-close"
                aria-label={`Close tab ${title}`}
                title="Close tab"
                onClick={() => onClose(tab.id)}
              >
                <CloseIcon size={13} />
              </button>
            </div>
          );
        })}
      </div>
      <button
        type="button"
        className="icon-button workspace-tab-new"
        aria-label="New tab"
        title="New tab (Alt+T)"
        disabled={!canAdd}
        onClick={onNew}
      >
        <PlusIcon size={16} />
      </button>
    </nav>
  );
}
