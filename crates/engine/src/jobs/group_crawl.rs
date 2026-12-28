//! What a person chose for single newsgroups: settings that differ from the default refresh,
//! the order in which newsgroups are crawled, and crawls that were started by hand.
//!
//! All of it names newsgroups of this catalog, so settings backups leave it out.

use super::schedule::{
    HeaderLimit, ScheduleStore, UNLIMITED_PART, WorkSchedule, check_header_limit, read_setting,
    write_setting,
};
use super::{JobStore, persistence};
use bindiggity_contracts::{ContractError, GroupId, JobId, ProviderEndpointId};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const GROUP_CRAWL_KEY: &str = "group_crawl";
/// Removals that are under way, to go on with them after the next start.
pub(crate) const REMOVALS_KEY: &str = "group_removals";

/// What someone chose when they removed a newsgroup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupRemovalChoice {
    pub delete_local_copies: bool,
    pub override_protections: bool,
}

/// `None` follows the default in the settings, also when that changes later.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GroupRefresh {
    pub auto_refresh: Option<bool>,
    pub headers_per_refresh: Option<HeaderLimit>,
    pub read_older: Option<bool>,
    /// The providers to crawl it from. By default every one that has it.
    pub providers: Option<BTreeSet<ProviderEndpointId>>,
}

impl GroupRefresh {
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.providers.as_ref().is_some_and(BTreeSet::is_empty) {
            return Err(ContractError::InvalidQuery(
                "choose at least one account for this newsgroup".into(),
            ));
        }
        self.headers_per_refresh
            .map_or(Ok(()), |limit| check_header_limit(limit.most))
    }
}

/// What applies to one newsgroup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct EffectiveRefresh {
    pub auto_refresh: bool,
    /// `None` means no limit.
    pub headers_per_refresh: Option<u64>,
    pub read_older: bool,
}

impl EffectiveRefresh {
    /// The most headers that one crawl of a refresh reads.
    pub fn size(&self) -> u64 {
        self.headers_per_refresh.unwrap_or(UNLIMITED_PART)
    }
}

/// Providers that a crawl started by hand has still to read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Started {
    /// Not read since the start: due now.
    pub first: BTreeSet<ProviderEndpointId>,
    /// Read once, with older posts left. Only for a newsgroup that does not refresh by itself.
    pub more: BTreeSet<ProviderEndpointId>,
}

impl Started {
    fn is_over(&self) -> bool {
        self.first.is_empty() && self.more.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupCrawls {
    /// Crawled from first to last. Newsgroups that are not in it come after those that are, and
    /// take turns.
    pub order: Vec<GroupId>,
    pub settings: BTreeMap<GroupId, GroupRefresh>,
    pub started: BTreeMap<GroupId, Started>,
}

impl GroupCrawls {
    pub fn refresh(
        &self,
        group: GroupId,
        defaults: &WorkSchedule,
        auto_default: bool,
    ) -> EffectiveRefresh {
        let own = self.settings.get(&group).cloned().unwrap_or_default();
        EffectiveRefresh {
            auto_refresh: own.auto_refresh.unwrap_or(auto_default),
            headers_per_refresh: own
                .headers_per_refresh
                .map_or(defaults.headers_per_refresh, |limit| limit.most),
            read_older: own.read_older.unwrap_or(defaults.read_older),
        }
    }

    /// Whether a newsgroup is crawled from this provider.
    pub fn uses(&self, group: GroupId, provider: ProviderEndpointId) -> bool {
        self.settings
            .get(&group)
            .and_then(|own| own.providers.as_ref())
            .is_none_or(|chosen| chosen.contains(&provider))
    }

    /// The place in the crawl order. The lowest comes first.
    pub fn rank(&self, group: GroupId) -> usize {
        rank(&self.order, group)
    }

    pub fn start(&mut self, group: GroupId, providers: BTreeSet<ProviderEndpointId>) {
        let first = Started {
            first: providers,
            ..Default::default()
        };
        self.started.insert(group, first);
    }

    /// Notes that a provider was read. `more` says whether to come back for older posts.
    pub fn provider_read(&mut self, group: GroupId, provider: ProviderEndpointId, more: bool) {
        let Some(started) = self.started.get_mut(&group) else {
            return;
        };
        started.first.remove(&provider);
        started.more.remove(&provider);
        if more {
            started.more.insert(provider);
        }
        if started.is_over() {
            self.started.remove(&group);
        }
    }

    /// Forgets started work that can no longer be done.
    pub fn keep_started(&mut self, possible: impl Fn(GroupId, ProviderEndpointId) -> bool) {
        self.started.retain(|&group, started| {
            started.first.retain(|&id| possible(group, id));
            started.more.retain(|&id| possible(group, id));
            !started.is_over()
        });
    }
}

fn rank(order: &[GroupId], group: GroupId) -> usize {
    order
        .iter()
        .position(|&id| id == group)
        .unwrap_or(usize::MAX)
}

impl ScheduleStore<'_> {
    pub fn load_group_crawls(&self) -> Result<GroupCrawls, ContractError> {
        read_setting(self.0, GROUP_CRAWL_KEY)
    }

    pub fn save_group_crawls(&self, crawls: &GroupCrawls) -> Result<(), ContractError> {
        for own in crawls.settings.values() {
            own.validate()?;
        }
        write_setting(self.0, GROUP_CRAWL_KEY, crawls)
    }

    pub fn load_removals(&self) -> Result<BTreeMap<GroupId, GroupRemovalChoice>, ContractError> {
        read_setting(self.0, REMOVALS_KEY)
    }

    /// Notes that the removal of a newsgroup began, or with `None` that it is over.
    pub fn note_removal(
        &self,
        group: GroupId,
        choice: Option<GroupRemovalChoice>,
    ) -> Result<(), ContractError> {
        // Several can go on at once.
        static CHANGING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.load_removals()?;
        match choice {
            Some(choice) => all.insert(group, choice),
            None => all.remove(&group),
        };
        write_setting(self.0, REMOVALS_KEY, &all)
    }
}

impl JobStore<'_> {
    /// The queued crawls that have to wait: one newsgroup is crawled by one job at a time, and
    /// `groups_at_once` newsgroups side by side. Those in `held` can't start for another reason,
    /// and keep neither another crawl of their newsgroup nor another newsgroup waiting.
    pub fn crawls_without_a_place(
        &self,
        groups_at_once: usize,
        held: &[JobId],
    ) -> Result<Vec<JobId>, ContractError> {
        let reader = self.0.checkout_reader()?;
        let (_, without) = first_in_order(&reader, held, Some(groups_at_once))?;
        Ok(without)
    }
}

/// Select the next crawl and report those outside the parallelism limit. Claims use the
/// writer transaction so that new arrivals and reorders cannot bypass the slot check.
pub(super) fn first_in_order(
    conn: &Connection,
    held: &[JobId],
    places: Option<usize>,
) -> Result<(Option<JobId>, Vec<JobId>), ContractError> {
    let saved: Option<String> = conn
        .query_row(
            "SELECT effective_value_json FROM settings WHERE key=?1",
            [GROUP_CRAWL_KEY],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)?;
    let crawls = saved
        .as_deref()
        .map(serde_json::from_str::<GroupCrawls>)
        .transpose()
        .map_err(persistence)?
        .unwrap_or_default();
    let mut stmt = conn
        .prepare(&format!(
            "SELECT job_id, state='running', CAST(json_extract(payload_json,'$.group_id') AS INTEGER)
             FROM durable_jobs WHERE state IN ('queued','running') AND kind='header_crawl'
             ORDER BY {}",
            super::queue::QUEUE_ORDER
        ))
        .map_err(persistence)?;
    let mut groups = BTreeSet::new();
    let mut waiting = Vec::new();
    let mut rows = stmt.query([]).map_err(persistence)?;
    while let Some(row) = rows.next().map_err(persistence)? {
        let id = JobId(row.get(0).map_err(persistence)?);
        let group = row
            .get::<_, Option<i64>>(2)
            .map_err(persistence)?
            .map(GroupId);
        if row.get::<_, bool>(1).map_err(persistence)? {
            groups.insert(group);
        } else if !held.contains(&id) {
            waiting.push((id, group));
        }
    }
    // Stable: within a group and among unlisted groups keep priority, queue rank and job ID.
    waiting.sort_by_cached_key(|&(_, group)| group.map_or(usize::MAX, |g| crawls.rank(g)));
    let mut first = None;
    let mut without = Vec::new();
    for (id, group) in waiting {
        if places.is_some_and(|limit| groups.len() >= limit || !groups.insert(group)) {
            without.push(id);
        } else {
            first.get_or_insert(id);
        }
    }
    Ok((first, without))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: GroupId = GroupId(1);
    const B: GroupId = GroupId(2);
    const P: ProviderEndpointId = ProviderEndpointId(5);
    const Q: ProviderEndpointId = ProviderEndpointId(6);

    #[test]
    fn a_group_follows_the_defaults_until_it_has_its_own() {
        let mut crawls = GroupCrawls::default();
        let mut defaults = WorkSchedule::default();
        crawls.settings.insert(
            B,
            GroupRefresh {
                auto_refresh: Some(false),
                headers_per_refresh: Some(HeaderLimit { most: None }),
                ..Default::default()
            },
        );
        defaults.headers_per_refresh = Some(9_000);
        defaults.read_older = false;
        let a = crawls.refresh(A, &defaults, true);
        assert_eq!(
            (a.auto_refresh, a.headers_per_refresh, a.read_older),
            (true, Some(9_000), false)
        );
        let b = crawls.refresh(B, &defaults, true);
        assert_eq!(
            (b.auto_refresh, b.headers_per_refresh, b.read_older),
            (false, None, false)
        );
        assert_eq!(b.size(), UNLIMITED_PART);
        let small = GroupRefresh {
            headers_per_refresh: Some(HeaderLimit { most: Some(10) }),
            ..Default::default()
        };
        assert!(small.validate().is_err());
    }

    #[test]
    fn no_limit_and_the_default_are_told_apart_when_saved() {
        let own: GroupRefresh =
            serde_json::from_str(r#"{"headers_per_refresh":{"most":null}}"#).unwrap();
        assert_eq!(own.headers_per_refresh, Some(HeaderLimit { most: None }));
        let default: GroupRefresh =
            serde_json::from_str(r#"{"headers_per_refresh":null}"#).unwrap();
        assert_eq!(default, GroupRefresh::default());
    }

    #[test]
    fn a_group_uses_every_provider_until_some_are_chosen() {
        let mut crawls = GroupCrawls::default();
        assert!(crawls.uses(A, P) && crawls.uses(A, Q));
        let own = |providers: &[ProviderEndpointId]| GroupRefresh {
            providers: Some(providers.iter().copied().collect()),
            ..Default::default()
        };
        crawls.settings.insert(A, own(&[Q]));
        assert!(!crawls.uses(A, P) && crawls.uses(A, Q) && crawls.uses(B, P));
        assert!(own(&[Q]).validate().is_ok());
        assert!(own(&[]).validate().is_err());
    }

    #[test]
    fn a_group_has_one_crawl_at_a_time() {
        let dir = std::env::temp_dir().join(format!("bd-one-crawl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::catalog::SqliteCatalog::open(&dir).unwrap();
        let store = JobStore(&db);
        let groups = ["alt.test", "alt.test.two"].map(|name| {
            db.ensure_provider_group_epoch("p", "news.example.net", 563, name)
                .unwrap()
                .1
        });
        assert_eq!(groups, [A, B]);
        let crawl = |group: GroupId| {
            let payload = serde_json::json!({"group_id": group, "group_name": "alt.test"});
            let kind = crate::jobs::JobKind::HeaderCrawl;
            store.enqueue(kind, &payload.to_string(), None, 1).unwrap()
        };
        let [first, second, third, other] = [A, A, A, B].map(crawl);
        assert_eq!(
            store.crawls_without_a_place(5, &[]).unwrap(),
            [second, third]
        );
        // One that can't start leaves its turn to the next.
        let without = store.crawls_without_a_place(5, &[first]).unwrap();
        assert_eq!(without, [third]);
        assert_eq!(store.claim_next().unwrap().unwrap().job_id, first);
        let without = store.crawls_without_a_place(5, &[]).unwrap();
        assert_eq!(without, [second, third]);
        let without = store.crawls_without_a_place(1, &[]).unwrap();
        assert_eq!(without, [second, third, other]);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ranked_crawls_get_the_next_free_place_before_higher_priority_jobs() {
        use crate::jobs::JobKind::HeaderCrawl;
        let dir = std::env::temp_dir().join(format!("bd-ranked-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::catalog::SqliteCatalog::open(&dir).unwrap();
        let store = JobStore(&db);
        let groups = ["alt.test", "alt.test.two"].map(|name| {
            db.ensure_provider_group_epoch("p", "news.example.net", 563, name)
                .unwrap()
                .1
        });
        assert_eq!(groups, [A, B]);
        let add = |group: GroupId, priority| {
            let payload = serde_json::json!({"group_id":group,"group_name":"alt.test"});
            store
                .enqueue_with_priority(HeaderCrawl, &payload.to_string(), None, 1, priority)
                .unwrap()
        };
        let b = add(B, 10);
        let a = add(A, 0);
        assert_eq!(store.crawls_without_a_place(1, &[]).unwrap(), [a]);
        ScheduleStore(&db)
            .save_group_crawls(&GroupCrawls {
                order: vec![A, B],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(store.crawls_without_a_place(1, &[]).unwrap(), [b]);
        assert!(store.crawls_without_a_place(1, &[a]).unwrap().is_empty());
        let claim = |places, held: &[JobId]| {
            store
                .claim_with_crawl_limit(&[HeaderCrawl], held, places)
                .unwrap()
                .map(|j| j.job_id)
        };
        assert_eq!(claim(1, &[]), Some(a));
        let next = add(A, -1);
        assert_eq!(claim(1, &[]), None);
        assert!(store.complete(a).unwrap());
        assert_eq!(claim(1, &[]), Some(next));
        assert_eq!(claim(2, &[]), Some(b));
        assert!(store.complete(next).unwrap());
        assert!(store.complete(b).unwrap());
        let b = add(B, 10);
        let a = add(A, 0);
        assert_eq!(claim(1, &[a]), Some(b));
        assert_eq!(store.claim_next().unwrap().unwrap().job_id, a);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_started_crawl_ends_when_every_provider_is_done() {
        let mut crawls = GroupCrawls::default();
        crawls.start(A, [P, Q].into());
        crawls.provider_read(A, P, true);
        crawls.provider_read(A, Q, false);
        assert_eq!(crawls.started[&A].more, [P].into());
        crawls.provider_read(A, P, false);
        assert!(crawls.started.is_empty());
        crawls.start(B, [P, Q].into());
        crawls.keep_started(|_, id| id == Q);
        assert_eq!(crawls.started[&B].first, [Q].into());
        crawls.keep_started(|_, _| false);
        assert!(crawls.started.is_empty());
    }
}
