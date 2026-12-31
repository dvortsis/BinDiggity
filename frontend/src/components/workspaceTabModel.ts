import { buildDefaultQueryAst, type ContentType, type DecimalId, type NewsgroupDto, type Presentation } from "../contracts";
import { isBrowseSection, WORKSPACE_SECTIONS, type WorkspaceSection } from "./AppShell";
import type { BrowseQuery, ListStart } from "./BrowseView";
import type { InspectorItem } from "./InspectorDrawer";
import { openedPath } from "./openedPart";
import type { SettingsTab } from "./SettingsView";
import type { TransferTab } from "./useTransfers";

export const MAX_TABS = 16;

export interface WorkspaceTab {
  id: string;
  section: WorkspaceSection;
  query: BrowseQuery;
  borrowedViews: Partial<Record<ContentType, Presentation>>;
  jobClutter: BrowseQuery["clutter"] | null;
  skipClutter: boolean;
  listStart?: ListStart;
  settingsTab: SettingsTab;
  transferTab: TransferTab;
  groupDraft: string;
  groupProvider?: DecimalId;
  providerSetup: boolean;
  focusJob: DecimalId | null;
  inspectorOpen: boolean;
  item: InspectorItem | null;
  selection: { snapshot: string; ids: readonly DecimalId[] } | null;
  customTitle?: string;
}

let nextTabNumber = 1;
export function newTabId(): string {
  return `tab-${nextTabNumber++}`;
}

export function createDefaultTab(
  pageSize: number,
  collapseArchives: boolean,
  section: WorkspaceSection = "discover",
  id: string = newTabId(),
): WorkspaceTab {
  return {
    id,
    section,
    query: {
      ast: { ...buildDefaultQueryAst(), page_size: pageSize },
      phrase: "",
      branch: null,
      ...(collapseArchives && { collapse_archives: true }),
    },
    borrowedViews: {},
    jobClutter: null,
    skipClutter: false,
    settingsTab: "Appearance",
    transferTab: "Downloads",
    groupDraft: "",
    providerSetup: false,
    focusJob: null,
    inspectorOpen: false,
    item: null,
    selection: null,
  };
}

export function duplicateTab(tab: WorkspaceTab, patch: Partial<WorkspaceTab> = {}): WorkspaceTab {
  return {
    ...tab,
    ...patch,
    id: newTabId(),
    borrowedViews: patch.borrowedViews ? { ...patch.borrowedViews } : { ...tab.borrowedViews },
    selection: patch.selection !== undefined ? patch.selection : null,
  };
}

export function tabTitle(tab: WorkspaceTab, groups: readonly NewsgroupDto[]): string {
  if (tab.customTitle) return tab.customTitle;
  const def = WORKSPACE_SECTIONS.find(s => s.id === tab.section);
  if (isBrowseSection(tab.section)) {
    const opened = openedPath(tab.query).at(-1);
    if (opened?.title) return opened.title;
    const phrase = tab.query.phrase.trim();
    if (phrase) return `“${phrase}”`;
    const scope = tab.query.ast.scope;
    if (scope.scope === "group") {
      return groups.find(g => g.group_id === scope.value)?.group_name ?? def?.label ?? "Group";
    }
    if (scope.scope === "set") return `Set ${scope.value}`;
  }
  return def?.label ?? "Tab";
}

export function tabIcon(tab: WorkspaceTab) {
  return WORKSPACE_SECTIONS.find(s => s.id === tab.section)?.icon ?? WORKSPACE_SECTIONS[1].icon;
}
