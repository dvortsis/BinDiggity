import type { ReactNode } from "react";
import type { DirectoryGroupEntryDto, NewsgroupDto, ProviderDto } from "../contracts";

const fileTypes = [["photos", "photo"], ["videos", "video"], ["archives", "archive"], ["unidentified", ""]] as const;

const compactHeaders = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });

export function formatHeaderCount(count: number) {
  return count >= 1000 ? compactHeaders.format(count) : count.toLocaleString();
}

/** What the provider says about a newsgroup. Many only repeat its name, which says nothing. */
export function groupDescription({ group_name, description }: Pick<NewsgroupDto, "group_name" | "description">) {
  const plain = (text: string) => text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();
  const text = description?.trim() ?? "";
  // Without its name, for "alt.example: alt.example" and the like.
  return plain(text).split(plain(group_name)).join("").trim() ? text : "";
}

/** What a newsgroup is and what it holds. A click on it opens its files. */
export function GroupHead({ group, providers, place, onBrowse, children }: {
  group: NewsgroupDto | DirectoryGroupEntryDto; providers?: ProviderDto[] | null; /** Its number in the crawl order. */ place?: number;
  onBrowse?: () => void; children?: ReactNode;
}) {
  const stats = group.catalog_stats;
  const description = groupDescription(group);
  const count = group.estimated_articles;
  const carriers = providers?.filter(p => group.endpoint_ids?.includes(p.endpoint_id));
  return <div className="group-head">
    <div className="group-identity">
      <div className="group-name">{place !== undefined && <span className="group-place" title="Place in the crawl order">{place}</span>}
        {onBrowse ? <button type="button" className="link-button group-open" title="Browse this newsgroup" onClick={onBrowse}><span className="visually-hidden">Browse </span>{group.group_name}</button>
          : <strong>{group.group_name}</strong>}
        {!group.followed && providers && <span className="badge">Not followed</span>}{group.followed && !providers && <span className="badge badge-success">Followed</span>}</div>
      {description && <p className="group-description">{description}</p>}
    </div>
    <div className="group-facts">
      {count != null && <span className="item-count" title={count.toLocaleString() + " headers"}><b>{formatHeaderCount(count)}</b> headers</span>}
      {stats && fileTypes.filter(([key]) => stats[key] > 0).map(([key, label]) =>
        <span key={key} className="item-count"><b>{stats[key].toLocaleString()}</b> {stats[key] === 1 && label ? label : key}</span>)}
      {!!carriers?.length && <span>On {carriers.map(p => p.name).join(", ")}</span>}
    </div>
    {children}
  </div>;
}
